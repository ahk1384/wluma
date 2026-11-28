use crate::{als, brightness, config, frame, gamma, idle, predictor, rules};
use anyhow::Result;
use chrono::Timelike;
use futures_util::future::join_all;
use smol::channel::{self, Receiver, Sender};
use smol::Task;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOPOLOGY_POLL_INTERVAL: Duration = Duration::from_secs(1);
const TOPOLOGY_SETTLE_INTERVAL: Duration = Duration::from_secs(2);
const DISCOVERY_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const START_RETRY_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct PolicyConfig {
    pub limits: config::Limits,
    pub power: config::Power,
    pub transition: config::Transition,
    pub gamma_schedule: config::GammaSchedule,
    pub active_profile: Option<String>,
    pub profiles: Vec<config::CustomProfile>,
}

pub struct Runtime {
    configured: Vec<config::Output>,
    als_scale: als::Scale,
    legacy_thresholds: HashMap<u64, String>,
    registrations: Sender<Sender<als::Reading>>,
    topology: Vec<String>,
    desired: HashMap<String, config::Output>,
    sessions: HashMap<String, Session>,
    failures: HashMap<String, Instant>,
    started: HashSet<String>,
    pauses: HashMap<String, brightness::PauseState>,
    last_discovery: Option<Instant>,
    settling_until: Option<Instant>,
    commands: Receiver<crate::control::Command>,
    status: crate::control::Hub,
    idle: Option<config::Idle>,
    idle_events: Option<Receiver<idle::Event>>,
    idle_brightness: Option<u8>,
    power_source: idle::PowerSource,
    policy_config: PolicyConfig,
    shared_rules: Option<Arc<Mutex<Vec<config::Rule>>>>,
    rule_events: Option<Receiver<Option<rules::ActiveMatch>>>,
    active_rule: Option<rules::ActiveMatch>,
    last_scheduled_temp: Option<u32>,
    fatal_errors: Receiver<String>,
    fatal_error_tx: Sender<String>,
}

struct Session {
    output: config::Output,
    lifetime: brightness::Lifetime,
    active: Arc<AtomicBool>,
    brightness: Task<()>,
    capturer: Task<()>,
    gamma: Option<Task<()>>,
    commands: Sender<brightness::Command>,
    gamma_commands: Option<Sender<gamma::Command>>,
}

impl Runtime {
    pub fn new(
        configured: Vec<config::Output>,
        als_scale: als::Scale,
        legacy_thresholds: HashMap<u64, String>,
        registrations: Sender<Sender<als::Reading>>,
        commands: Receiver<crate::control::Command>,
        status: crate::control::Hub,
        idle_events: Option<Receiver<idle::Event>>,
        idle: Option<config::Idle>,
    ) -> Self {
        let (fatal_error_tx, fatal_errors) = channel::unbounded();
        Self {
            configured,
            als_scale,
            legacy_thresholds,
            registrations,
            topology: Vec::new(),
            desired: HashMap::new(),
            sessions: HashMap::new(),
            failures: HashMap::new(),
            started: HashSet::new(),
            pauses: HashMap::new(),
            last_discovery: None,
            settling_until: None,
            commands,
            status,
            idle,
            idle_events,
            idle_brightness: None,
            power_source: idle::PowerSource::Ac,
            policy_config: PolicyConfig::default(),
            shared_rules: None,
            rule_events: None,
            active_rule: None,
            last_scheduled_temp: None,
            fatal_errors,
            fatal_error_tx,
        }
    }

    pub fn with_policy_config(mut self, policy_config: PolicyConfig) -> Self {
        self.policy_config = policy_config;
        self.sync_profile_status();
        self
    }

    pub fn with_rules(
        mut self,
        shared_rules: Arc<Mutex<Vec<config::Rule>>>,
        rule_events: Receiver<Option<rules::ActiveMatch>>,
    ) -> Self {
        self.shared_rules = Some(shared_rules);
        self.rule_events = Some(rule_events);
        self
    }

    fn sync_profile_status(&self) {
        let profiles = self
            .policy_config
            .profiles
            .iter()
            .map(|p| p.name.clone())
            .collect();
        self.status.set_profile_info(
            self.policy_config.active_profile.clone(),
            profiles,
            self.active_rule.as_ref().map(|r| r.rule_name.clone()),
        );
    }

    pub async fn run(&mut self) -> Result<()> {
        enum Event {
            Command(Result<crate::control::Command, smol::channel::RecvError>),
            Idle(Result<idle::Event, smol::channel::RecvError>),
            Rule(Result<Option<rules::ActiveMatch>, smol::channel::RecvError>),
            Fatal(String),
            Tick,
        }

        self.step().await;
        loop {
            let event = smol::future::race(
                async { Event::Command(self.commands.recv().await) },
                smol::future::race(
                    async {
                        smol::Timer::after(TOPOLOGY_POLL_INTERVAL).await;
                        Event::Tick
                    },
                    smol::future::race(
                        async {
                            match &self.idle_events {
                                Some(events) => Event::Idle(events.recv().await),
                                None => std::future::pending().await,
                            }
                        },
                        smol::future::race(
                            async {
                                match &self.rule_events {
                                    Some(events) => Event::Rule(events.recv().await),
                                    None => std::future::pending().await,
                                }
                            },
                            async {
                                Event::Fatal(
                                    self.fatal_errors
                                        .recv()
                                        .await
                                        .expect("runtime retains the fatal error sender"),
                                )
                            },
                        ),
                    ),
                ),
            )
            .await;
            match event {
                Event::Command(Ok(command)) => self.command(command).await,
                Event::Command(Err(_)) => return Ok(()),
                Event::Idle(Ok(event)) => self.idle_event(event).await,
                Event::Idle(Err(_)) => self.idle_events = None,
                Event::Rule(Ok(matched)) => {
                    self.active_rule = matched;
                    self.sync_profile_status();
                    self.apply_policies_to_all_sessions().await;
                }
                Event::Rule(Err(_)) => self.rule_events = None,
                Event::Fatal(error) => anyhow::bail!(error),
                Event::Tick => self.step().await,
            }
        }
    }

    pub async fn stop(&mut self) {
        let idle = self.idle_brightness.is_some();
        let sessions = self
            .sessions
            .drain()
            .map(|(_, session)| async move {
                if idle && session.lifetime.is_valid() {
                    session.leave_idle().await;
                }
                session.stop().await;
            })
            .collect::<Vec<_>>();
        join_all(sessions).await;
    }

    async fn idle_event(&mut self, event: idle::Event) {
        let result = match event {
            idle::Event::PowerSourceChanged(source) => {
                self.power_source = source;
                let source_name = match source {
                    idle::PowerSource::Ac => "ac",
                    idle::PowerSource::Battery => "battery",
                };
                self.status.set_power_source(source_name);
                if let Some(idle) = self.idle {
                    let profile = match source {
                        idle::PowerSource::Ac => idle.ac,
                        idle::PowerSource::Battery => idle.battery,
                    };
                    self.status.set_idle_profile(
                        source_name,
                        profile.enabled,
                        profile.timeout,
                        profile.brightness,
                    );
                }
                self.apply_policies_to_all_sessions().await;
                return;
            }
            idle::Event::Idled(source) => {
                if self.idle_brightness.is_some() {
                    return;
                }
                let idle = self
                    .idle
                    .expect("Idle event received without configuration");
                let percent = match source {
                    idle::PowerSource::Ac => idle.ac.brightness,
                    idle::PowerSource::Battery => idle.battery.brightness,
                };
                self.idle_brightness = Some(percent);
                self.status.set_idled(true);
                log::debug!("User became idle on {source:?}");
                self.all_output_commands(|session| {
                    brightness::CommandAction::IdleEnter(if is_keyboard(&session.output) {
                        0
                    } else {
                        percent
                    })
                })
                .await
            }
            idle::Event::Resumed => {
                if self.idle_brightness.is_none() {
                    return;
                }
                self.status.set_idled(false);
                log::debug!("User became active");
                let result = self
                    .output_commands(None, || brightness::CommandAction::IdleLeave)
                    .await;
                self.idle_brightness = None;
                result
            }
        };
        if let Err(error) = result {
            log::warn!("Unable to update idle brightness: {error}");
        }
    }

    async fn command(&mut self, command: crate::control::Command) {
        let result = self.execute(command.action).await;
        let _ = command.response.send(result).await;
    }

    async fn execute(
        &mut self,
        action: crate::control::Action,
    ) -> std::result::Result<String, String> {
        use crate::control::Action;
        match action {
            Action::Get(property, name) => match property {
                crate::control::Property::Brightness => Ok(format!(
                    "{}%",
                    self.output_command(&name, brightness::CommandAction::Get)
                        .await?
                )),
                crate::control::Property::Dim => Ok(format!(
                    "{}%",
                    self.gamma_output_command(&name, gamma::CommandAction::Get(property))
                        .await?
                )),
                crate::control::Property::Temperature => Ok(format!(
                    "{}K",
                    self.gamma_output_command(&name, gamma::CommandAction::Get(property))
                        .await?
                )),
            },
            Action::Set(property, name, adjustment) => match property {
                crate::control::Property::Brightness => Ok(format!(
                    "{}%",
                    self.output_command(
                        &name,
                        brightness::CommandAction::Set(
                            adjustment
                                .try_into()
                                .map_err(|error: anyhow::Error| error.to_string())?
                        ),
                    )
                    .await?
                )),
                crate::control::Property::Dim => Ok(format!(
                    "{}%",
                    self.gamma_output_command(
                        &name,
                        gamma::CommandAction::Set(property, adjustment),
                    )
                    .await?
                )),
                crate::control::Property::Temperature => Ok(format!(
                    "{}K",
                    self.gamma_output_command(
                        &name,
                        gamma::CommandAction::Set(property, adjustment),
                    )
                    .await?
                )),
            },
            Action::Pause(name, duration) => {
                self.output_commands(name.as_deref(), || {
                    brightness::CommandAction::Pause(duration)
                })
                .await?;
                Ok("ok".to_string())
            }
            Action::Resume(name) => {
                self.output_commands(name.as_deref(), || brightness::CommandAction::Resume)
                    .await?;
                Ok("ok".to_string())
            }
            Action::Toggle(name) => {
                self.output_commands(name.as_deref(), || brightness::CommandAction::Toggle)
                    .await?;
                Ok("ok".to_string())
            }
            Action::Reload => {
                self.reload_config().await.map_err(|e| format!("{e:#}"))?;
                Ok("ok".to_string())
            }
            Action::ProfileList => {
                serde_json::to_string(&self.policy_config.profiles.iter().map(|p| &p.name).collect::<Vec<_>>())
                    .map_err(|e| e.to_string())
            }
            Action::ProfileSet(name) => {
                if let Some(ref profile_name) = name {
                    if !self
                        .policy_config
                        .profiles
                        .iter()
                        .any(|p| &p.name == profile_name)
                    {
                        return Err(format!("unknown profile '{profile_name}'"));
                    }
                }
                self.policy_config.active_profile = name.clone();
                if let Err(err) = persist_active_profile(name.as_deref()) {
                    log::warn!("Unable to persist active profile: {err:#}");
                }
                self.sync_profile_status();
                self.apply_policies_to_all_sessions().await;
                Ok(name.unwrap_or_else(|| "auto".to_string()))
            }
            Action::ProfileNext => {
                let next = next_profile_name(
                    &self.policy_config.profiles,
                    self.policy_config.active_profile.as_deref(),
                );
                self.policy_config.active_profile = next.clone();
                if let Err(err) = persist_active_profile(next.as_deref()) {
                    log::warn!("Unable to persist active profile: {err:#}");
                }
                self.sync_profile_status();
                self.apply_policies_to_all_sessions().await;
                Ok(next.unwrap_or_else(|| "auto".to_string()))
            }
            Action::SetLimits(target, min, max) => {
                if let Err(err) = persist_limits(target.as_deref(), min, max) {
                    return Err(format!("unable to persist limits: {err:#}"));
                }
                self.reload_config().await.map_err(|e| format!("{e:#}"))?;
                Ok("ok".to_string())
            }
            Action::LearnGet(output) => {
                let summary = predictor::data::get_learned_summary(&output)
                    .map_err(|e| format!("{e:#}"))?;
                serde_json::to_string(&summary).map_err(|e| e.to_string())
            }
            Action::LearnDelete(output, kind, index) => {
                predictor::data::delete_learned_entry(&output, &kind, index)
                    .map_err(|e| format!("{e:#}"))?;
                if let Some(session) = self.sessions.get(&output) {
                    session.lifetime.invalidate();
                }
                self.reconcile().await;
                Ok("ok".to_string())
            }
            Action::LearnClear(output, kind) => {
                predictor::data::clear_learned_entries(&output, &kind)
                    .map_err(|e| format!("{e:#}"))?;
                if let Some(session) = self.sessions.get(&output) {
                    session.lifetime.invalidate();
                }
                self.reconcile().await;
                Ok("ok".to_string())
            }
            Action::LearnTeach(output) => {
                self.output_command(&output, brightness::CommandAction::Teach)
                    .await?;
                Ok("ok".to_string())
            }
        }
    }

    async fn output_commands(
        &self,
        name: Option<&str>,
        action: impl Fn() -> brightness::CommandAction,
    ) -> std::result::Result<(), String> {
        if let Some(name) = name {
            self.output_command(name, action()).await?;
            return Ok(());
        }
        self.all_output_commands(|_| action()).await
    }

    async fn all_output_commands(
        &self,
        action: impl Fn(&Session) -> brightness::CommandAction,
    ) -> std::result::Result<(), String> {
        let mut failures = Vec::new();
        for (name, session) in &self.sessions {
            if let Err(error) = send_command(&session.commands, action(session)).await {
                failures.push(format!("{name}: {error}"));
            }
        }
        failures.sort();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!("failed for {}", failures.join("; ")))
        }
    }

    async fn output_command(
        &self,
        name: &str,
        action: brightness::CommandAction,
    ) -> std::result::Result<u8, String> {
        let session = self
            .sessions
            .get(name)
            .ok_or_else(|| format!("unknown or disconnected output '{name}'"))?;
        send_command(&session.commands, action).await
    }

    async fn gamma_output_command(
        &self,
        name: &str,
        action: gamma::CommandAction,
    ) -> std::result::Result<u64, String> {
        let session = self
            .sessions
            .get(name)
            .ok_or_else(|| format!("unknown or disconnected output '{name}'"))?;
        let commands = session
            .gamma_commands
            .as_ref()
            .ok_or_else(|| format!("gamma control is unavailable for '{name}'"))?;
        let (response_tx, response_rx) = channel::bounded(1);
        commands
            .send(gamma::Command {
                action,
                response: response_tx,
            })
            .await
            .map_err(|_| "gamma controller stopped responding".to_string())?;
        response_rx
            .recv()
            .await
            .map_err(|_| "gamma controller stopped responding".to_string())?
    }

    async fn step(&mut self) {
        let topology = config::topology();
        let topology_changed = topology != self.topology;
        let initial = self.last_discovery.is_none();
        let settled = self
            .settling_until
            .is_some_and(|deadline| Instant::now() >= deadline);
        let refresh = self
            .last_discovery
            .is_none_or(|last| last.elapsed() >= DISCOVERY_REFRESH_INTERVAL);

        if topology_changed {
            self.topology = topology;
            if !initial {
                self.settling_until = Some(Instant::now() + TOPOLOGY_SETTLE_INTERVAL);
            }
            self.discover().await;
        } else if self
            .sessions
            .values()
            .any(|session| !session.lifetime.is_valid())
        {
            self.discover().await;
        } else if settled {
            self.settling_until = None;
            self.discover().await;
        } else if self.settling_until.is_none() && refresh {
            self.discover().await;
        }
        self.reconcile().await;
        let current_sched_temp = scheduled_temperature(&self.policy_config.gamma_schedule);
        if current_sched_temp != self.last_scheduled_temp {
            self.last_scheduled_temp = current_sched_temp;
            self.apply_gamma_policies().await;
        }
    }

    async fn discover(&mut self) {
        let configured = self.configured.clone();
        let outputs = smol::unblock(move || config::detected_outputs(configured)).await;
        self.last_discovery = Some(Instant::now());
        let mut desired = HashMap::new();
        for output in outputs {
            let name = output_name(&output).to_string();
            if desired.contains_key(&name) {
                log::warn!("Skipping duplicate discovered output '{name}'");
                continue;
            }
            desired.insert(name, output);
        }
        for (name, output) in &desired {
            if self.desired.get(name) != Some(output) {
                log_discovered(output);
            }
        }
        self.desired = desired;
    }

    async fn reconcile(&mut self) {
        let stopped = self
            .sessions
            .iter()
            .filter(|(_, session)| {
                session.lifetime.is_valid()
                    && (session.brightness.is_finished()
                        || session.capturer.is_finished()
                        || session.gamma.as_ref().is_some_and(Task::is_finished))
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        for name in stopped {
            if self.idle_brightness.is_some() {
                if let Some(session) = self.sessions.get(&name) {
                    if session.lifetime.is_valid() {
                        session.leave_idle().await;
                    }
                }
            }
            if let Some(session) = self.sessions.remove(&name) {
                session.stop().await;
                self.status.remove_output(&name);
                log::warn!("Output '{name}' stopped unexpectedly; it will be retried");
                self.failures.insert(name, Instant::now());
            }
        }

        let removed = self
            .sessions
            .iter()
            .filter(|(name, session)| {
                !session.lifetime.is_valid() || self.desired.get(*name) != Some(&session.output)
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        for name in removed {
            if self.desired.contains_key(&name) {
                if let Some(session) = self.sessions.get(&name) {
                    session.lifetime.invalidate();
                }
            }
            if self.idle_brightness.is_some() {
                if let Some(session) = self.sessions.get(&name) {
                    if session.lifetime.is_valid() {
                        session.leave_idle().await;
                    }
                }
            }
            if let Some(session) = self.sessions.remove(&name) {
                session.stop().await;
                self.status.remove_output(&name);
                log::info!("Stopped using output '{name}'");
            }
            self.failures.remove(&name);
        }

        let pending = self
            .desired
            .iter()
            .filter(|(name, _)| !self.sessions.contains_key(*name))
            .filter(|_| self.settling_until.is_none())
            // Starting a powered-down or just-waking output can trigger an
            // interactive portal fallback and can mistake wake-up brightness
            // for a user preference. Wait for the idle monitor to resume.
            .filter(|_| self.idle_brightness.is_none())
            .filter(|(name, _)| {
                self.failures
                    .get(*name)
                    .is_none_or(|failed| failed.elapsed() >= START_RETRY_INTERVAL)
            })
            .map(|(name, output)| (name.clone(), output.clone()))
            .collect::<Vec<_>>();
        for (name, output) in pending {
            let learn_initial = !self.started.contains(&name);
            let pause = self.pauses.entry(name.clone()).or_default().clone();
            match Session::start(
                output,
                (learn_initial, pause),
                self.als_scale,
                &self.legacy_thresholds,
                &self.registrations,
                self.status.clone(),
                self.fatal_error_tx.clone(),
            )
            .await
            {
                Ok(session) => {
                    log::info!("Started using output '{name}'");
                    let b_policy = self.compute_brightness_policy(&session.output);
                    let _ = send_command(
                        &session.commands,
                        brightness::CommandAction::SetPolicy(b_policy),
                    )
                    .await;
                    if session.gamma_commands.is_some() {
                        let g_policy = self.compute_gamma_policy();
                        let _ = self
                            .gamma_output_command(&name, gamma::CommandAction::SetPolicy(g_policy))
                            .await;
                    }
                    self.sessions.insert(name.clone(), session);
                    self.failures.remove(&name);
                    self.started.insert(name);
                }
                Err(error) => {
                    self.status.remove_output(&name);
                    log::warn!("Unable to initialize output '{name}': {error:#}");
                    self.failures.insert(name, Instant::now());
                }
            }
        }
    }
}

impl Session {
    async fn start(
        output: config::Output,
        startup: (bool, brightness::PauseState),
        als_scale: als::Scale,
        legacy_thresholds: &HashMap<u64, String>,
        registrations: &Sender<Sender<als::Reading>>,
        status: crate::control::Hub,
        fatal_errors: Sender<String>,
    ) -> Result<Self> {
        let (learn_initial, pause_state) = startup;
        let (als_tx, als_rx) = channel::bounded(1);
        let (user_tx, user_rx) = channel::bounded(128);
        let (prediction_tx, prediction_rx) = channel::bounded(128);
        let (command_tx, command_rx) = channel::bounded(32);
        let paused = Arc::new(AtomicBool::new(pause_state.is_paused()));
        let lifetime = brightness::Lifetime::default();

        let (name, capturer, vulkan_device, output_predictor, als_direction, gamma_enabled) =
            match &output {
                config::Output::Backlight(output) => (
                    output.name.clone(),
                    output.capturer.clone(),
                    output.vulkan_device.clone(),
                    output.predictor.clone(),
                    output.als_direction,
                    output.gamma,
                ),
                config::Output::DdcUtil(output) => (
                    output.name.clone(),
                    output.capturer.clone(),
                    output.vulkan_device.clone(),
                    output.predictor.clone(),
                    predictor::AlsDirection::Increasing,
                    output.gamma,
                ),
            };

        let backend = match &output {
            config::Output::Backlight(output) => {
                brightness::Backlight::new(&output.path, output.min_brightness)
                    .await
                    .map(brightness::Brightness::Backlight)?
            }
            config::Output::DdcUtil(output) => {
                let identifier = output.identifier.clone();
                let min_brightness = output.min_brightness;
                brightness::Brightness::DdcUtil(
                    smol::unblock(move || brightness::DdcUtil::new(&identifier, min_brightness))
                        .await?,
                )
            }
        };

        let maximum = backend.max();
        let keyboard = is_keyboard(&output);
        let kind = match &output {
            config::Output::Backlight(_) if keyboard => "keyboard",
            config::Output::Backlight(_) => "backlight",
            config::Output::DdcUtil(_) => "ddc",
        };
        let capturer_name = match &capturer {
            config::Capturer::None => "none",
            _ => "initializing",
        };
        status.add_output(&name, kind, (!keyboard).then_some(capturer_name));

        registrations.send(als_tx).await?;
        let mut brightness_controller =
            brightness::Controller::new(backend, user_tx, prediction_rx)
                .with_control(command_rx, status.clone(), name.clone(), paused.clone())
                .with_lifetime(lifetime.clone(), pause_state);
        let brightness_ready = brightness_controller.ready();
        let brightness = smol::spawn(async move {
            brightness_controller.run().await;
        });

        let mut additional = Vec::new();
        let (gamma, gamma_commands) = if gamma_enabled && !keyboard {
            let gamma_available = Arc::new(AtomicBool::new(false));
            let (dim_als_tx, dim_als_rx) = channel::bounded(1);
            let (temperature_als_tx, temperature_als_rx) = channel::bounded(1);
            registrations.send(dim_als_tx).await?;
            registrations.send(temperature_als_tx).await?;
            let (dim_user_tx, dim_user_rx) = channel::bounded(128);
            let (temperature_user_tx, temperature_user_rx) = channel::bounded(128);
            let (dim_prediction_tx, dim_prediction_rx) = channel::bounded(128);
            let (temperature_prediction_tx, temperature_prediction_rx) = channel::bounded(128);
            let (gamma_command_tx, gamma_command_rx) = channel::bounded(32);
            additional.push(
                predictor::Controller::adaptive(
                    predictor::controller::adaptive::Controller::new_kind(
                        (dim_prediction_tx, dim_user_rx, dim_als_rx),
                        true,
                        &name,
                        als_scale,
                        legacy_thresholds,
                        predictor::Kind::Dim,
                    )?
                    .without_initial_value()
                    .with_als_direction(predictor::AlsDirection::Decreasing)
                    .with_luma_direction(
                        predictor::controller::adaptive::LumaDirection::Increasing,
                    ),
                )
                .with_enabled(gamma_available.clone()),
            );
            additional.push(
                predictor::Controller::adaptive(
                    predictor::controller::adaptive::Controller::new_kind(
                        (
                            temperature_prediction_tx,
                            temperature_user_rx,
                            temperature_als_rx,
                        ),
                        true,
                        &name,
                        als_scale,
                        legacy_thresholds,
                        predictor::Kind::Temperature,
                    )?
                    .without_initial_value()
                    .without_luma(),
                )
                .with_enabled(gamma_available.clone()),
            );
            let gamma_controller = gamma::Controller::new(
                gamma::Inputs {
                    dim_user: dim_user_tx,
                    temperature_user: temperature_user_tx,
                    dim_predictions: dim_prediction_rx,
                    temperature_predictions: temperature_prediction_rx,
                    commands: gamma_command_rx,
                },
                paused.clone(),
                gamma_available,
                status.clone(),
                name.clone(),
            );
            (
                Some(smol::spawn(gamma_controller.run())),
                Some(gamma_command_tx),
            )
        } else {
            (None, None)
        };

        let controller = match output_predictor {
            config::Predictor::Manual { points } => {
                predictor::Controller::manual(predictor::controller::manual::Controller::new(
                    prediction_tx,
                    user_rx,
                    als_rx,
                    points
                        .into_iter()
                        .map(|point| predictor::Entry::new(point.als, point.luma, point.reduction))
                        .collect(),
                    &name,
                    als_scale,
                ))
            }
            config::Predictor::Adaptive => {
                let controller = predictor::controller::adaptive::Controller::new(
                    (prediction_tx, user_rx, als_rx),
                    true,
                    &name,
                    als_scale,
                    legacy_thresholds,
                    maximum,
                )?
                .with_als_direction(als_direction);
                predictor::Controller::adaptive(if learn_initial {
                    controller
                } else {
                    controller.without_initial_value()
                })
            }
        }
        .with_additional(additional)
        .with_enabled(brightness_ready)
        .with_lifetime(lifetime.clone())
        .with_status(status.clone(), name.clone(), paused);
        let frame_capturer = match capturer {
            config::Capturer::Auto => frame::capturer::Capturer::Auto,
            config::Capturer::Wayland(protocol) => frame::capturer::Capturer::Wayland(
                frame::capturer::wayland::Capturer::new(protocol),
            ),
            config::Capturer::Pipewire(protocol) => frame::capturer::Capturer::Pipewire(protocol),
            config::Capturer::None => frame::capturer::Capturer::None(Default::default()),
        };
        let active = Arc::new(AtomicBool::new(true));
        let capture_active = active.clone();
        let fatal_active = active.clone();
        let capture_status = status.clone();
        let capturer = smol::spawn(async move {
            if let Err(error) = frame_capturer
                .run(
                    &name,
                    controller,
                    vulkan_device.as_deref(),
                    capture_active,
                    capture_status,
                )
                .await
            {
                let _ = fatal_errors.send(format!("{error:#}")).await;
                while fatal_active.load(Ordering::Relaxed) {
                    smol::Timer::after(Duration::from_millis(100)).await;
                }
            }
        });

        Ok(Self {
            output,
            lifetime,
            active,
            brightness,
            capturer,
            gamma,
            commands: command_tx,
            gamma_commands,
        })
    }

    async fn leave_idle(&self) {
        if let Err(error) = send_command(&self.commands, brightness::CommandAction::IdleLeave).await
        {
            log::debug!(
                "Unable to restore idle brightness for '{}': {error}",
                output_name(&self.output)
            );
        }
    }

    async fn stop(self) {
        self.lifetime.invalidate();
        // Stop prediction producers before their receivers. Otherwise a final
        // frame can race with controller cancellation and send into a closed
        // channel during graceful shutdown.
        self.active.store(false, Ordering::Relaxed);
        self.capturer.await;

        if let Some(commands) = &self.gamma_commands {
            let (response_tx, response_rx) = channel::bounded(1);
            let result: Result<Result<u64, String>, String> = async {
                commands
                    .send(gamma::Command {
                        action: gamma::CommandAction::Restore,
                        response: response_tx,
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                response_rx.recv().await.map_err(|error| error.to_string())
            }
            .await;
            match result {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => log::debug!(
                    "Unable to restore neutral gamma for '{}': {error}",
                    output_name(&self.output)
                ),
                Err(error) => log::debug!(
                    "Gamma controller for '{}' stopped before restoration: {error}",
                    output_name(&self.output)
                ),
            }
        }
        self.brightness.await;
        if let Some(gamma) = self.gamma {
            gamma.cancel().await;
        }
    }
}

async fn send_command(
    commands: &Sender<brightness::Command>,
    action: brightness::CommandAction,
) -> std::result::Result<u8, String> {
    let (response_tx, response_rx) = channel::bounded(1);
    commands
        .send(brightness::Command {
            action,
            response: response_tx,
        })
        .await
        .map_err(|_| "output stopped responding".to_string())?;
    response_rx
        .recv()
        .await
        .map_err(|_| "output stopped responding".to_string())?
}

fn output_name(output: &config::Output) -> &str {
    match output {
        config::Output::Backlight(output) => &output.name,
        config::Output::DdcUtil(output) => &output.name,
    }
}

fn output_percent_limits(output: &config::Output) -> (Option<u8>, Option<u8>) {
    match output {
        config::Output::Backlight(output) => {
            (output.min_brightness_percent, output.max_brightness_percent)
        }
        config::Output::DdcUtil(output) => {
            (output.min_brightness_percent, output.max_brightness_percent)
        }
    }
}

impl Runtime {
    fn active_custom_profile(&self) -> Option<&config::CustomProfile> {
        let name = match self.active_rule.as_ref().map(|r| &r.action) {
            Some(config::RuleAction::Profile(profile_name)) => Some(profile_name.as_str()),
            _ => self.policy_config.active_profile.as_deref(),
        }?;
        self.policy_config
            .profiles
            .iter()
            .find(|p| p.name == name)
    }

    fn rule_forces_pause(&self) -> bool {
        matches!(
            self.active_rule.as_ref().map(|r| &r.action),
            Some(config::RuleAction::Pause)
        ) || self
            .active_custom_profile()
            .is_some_and(|p| p.pause_auto)
    }

    fn compute_brightness_policy(&self, output: &config::Output) -> brightness::Policy {
        let rule_pause = self.rule_forces_pause();
        if is_keyboard(output) {
            return brightness::Policy {
                min_percent: 0,
                max_percent: 100,
                reduction_percent: 0,
                offset_percent: 0,
                transition_duration_ms: self.policy_config.transition.duration_ms,
                hysteresis_percent: self.policy_config.transition.hysteresis_percent,
                manual_grace: Duration::from_secs(self.policy_config.transition.manual_grace_secs),
                rule_pause,
            };
        }

        let (out_min, out_max) = output_percent_limits(output);
        let power_profile = match self.power_source {
            idle::PowerSource::Ac => self.policy_config.power.ac,
            idle::PowerSource::Battery => self.policy_config.power.battery,
        };

        let mut min_percent = out_min.unwrap_or(self.policy_config.limits.min_brightness);
        let mut max_percent = out_max.unwrap_or(self.policy_config.limits.max_brightness);
        if let Some(p_min) = power_profile.min_brightness {
            min_percent = min_percent.max(p_min);
        }
        if let Some(p_max) = power_profile.max_brightness {
            max_percent = max_percent.min(p_max);
        }
        let mut reduction_percent = power_profile.reduction;
        let mut offset_percent = power_profile.offset;

        if let Some(profile) = self.active_custom_profile() {
            if let Some(p_min) = profile.min_brightness {
                min_percent = p_min;
            }
            if let Some(p_max) = profile.max_brightness {
                max_percent = p_max;
            }
            reduction_percent = profile.brightness_reduction;
            offset_percent = 0;
        }
        if min_percent > max_percent {
            max_percent = min_percent;
        }

        brightness::Policy {
            min_percent,
            max_percent,
            reduction_percent,
            offset_percent,
            transition_duration_ms: self.policy_config.transition.duration_ms,
            hysteresis_percent: self.policy_config.transition.hysteresis_percent,
            manual_grace: Duration::from_secs(self.policy_config.transition.manual_grace_secs),
            rule_pause,
        }
    }

    fn compute_gamma_policy(&self) -> gamma::GammaPolicy {
        let profile = self.active_custom_profile();
        gamma::GammaPolicy {
            forced_dim: profile.and_then(|p| p.dim),
            forced_temperature: profile.and_then(|p| p.temperature),
            scheduled_temperature: scheduled_temperature(&self.policy_config.gamma_schedule),
            rule_pause: self.rule_forces_pause(),
            transition_duration_ms: self.policy_config.transition.duration_ms,
        }
    }

    async fn apply_policies_to_all_sessions(&self) {
        let gamma_policy = self.compute_gamma_policy();
        for (name, session) in &self.sessions {
            let b_policy = self.compute_brightness_policy(&session.output);
            let _ = send_command(
                &session.commands,
                brightness::CommandAction::SetPolicy(b_policy),
            )
            .await;
            if session.gamma_commands.is_some() {
                let _ = self
                    .gamma_output_command(name, gamma::CommandAction::SetPolicy(gamma_policy))
                    .await;
            }
        }
    }

    async fn apply_gamma_policies(&self) {
        let gamma_policy = self.compute_gamma_policy();
        for (name, session) in &self.sessions {
            if session.gamma_commands.is_some() {
                let _ = self
                    .gamma_output_command(name, gamma::CommandAction::SetPolicy(gamma_policy))
                    .await;
            }
        }
    }

    async fn reload_config(&mut self) -> Result<()> {
        let new_config = config::load()?;
        self.configured = new_config.output;
        self.idle = new_config.idle;
        match self.idle {
            Some(idle) => {
                let (name, profile) = match self.power_source {
                    idle::PowerSource::Ac => ("ac", idle.ac),
                    idle::PowerSource::Battery => ("battery", idle.battery),
                };
                self.status.set_idle_profile(
                    name,
                    profile.enabled,
                    profile.timeout,
                    profile.brightness,
                );
            }
            None => self.status.clear_idle_profile(),
        }
        self.policy_config = PolicyConfig {
            limits: new_config.limits,
            power: new_config.power,
            transition: new_config.transition,
            gamma_schedule: new_config.gamma_schedule,
            active_profile: new_config.active_profile,
            profiles: new_config.profiles,
        };
        if let Some(shared_rules) = &self.shared_rules {
            *shared_rules.lock().unwrap() = new_config.rules;
        }
        self.sync_profile_status();
        self.discover().await;
        self.reconcile().await;
        self.apply_policies_to_all_sessions().await;
        Ok(())
    }
}

fn scheduled_temperature(schedule: &config::GammaSchedule) -> Option<u32> {
    if !schedule.enabled {
        return None;
    }
    let now = chrono::Local::now().time();
    let minutes = (now.hour() * 60 + now.minute()) as u16;
    let start = schedule.night_start_minutes;
    let end = schedule.night_end_minutes;
    let is_night = if start <= end {
        minutes >= start && minutes < end
    } else {
        minutes >= start || minutes < end
    };
    Some(if is_night {
        schedule.night_temperature
    } else {
        schedule.day_temperature
    })
}

fn next_profile_name(
    profiles: &[config::CustomProfile],
    current: Option<&str>,
) -> Option<String> {
    if profiles.is_empty() {
        return None;
    }
    match current {
        None => Some(profiles[0].name.clone()),
        Some(name) => {
            let idx = profiles.iter().position(|p| p.name == name);
            match idx {
                Some(i) if i + 1 < profiles.len() => Some(profiles[i + 1].name.clone()),
                _ => None,
            }
        }
    }
}

fn persist_active_profile(name: Option<&str>) -> Result<()> {
    let mut cfg = config::load_file_config()?;
    cfg.active_profile = name.map(str::to_string);
    config::save_file_config(&cfg)
}

fn persist_limits(target: Option<&str>, min: u8, max: u8) -> Result<()> {
    let mut cfg = config::load_file_config()?;
    match target {
        None => {
            let limits = cfg.limits.get_or_insert_with(Default::default);
            limits.min_brightness = Some(min);
            limits.max_brightness = Some(max);
        }
        Some(name) => {
            let mut updated = false;
            for b in &mut cfg.output.backlight {
                if b.name == name {
                    b.min_brightness = Some(min);
                    b.max_brightness = Some(max);
                    updated = true;
                }
            }
            for d in &mut cfg.output.ddcutil {
                if d.name == name {
                    d.min_brightness = Some(min);
                    d.max_brightness = Some(max);
                    updated = true;
                }
            }
            if !updated {
                let detected = config::detected_outputs(Vec::new());
                match detected.into_iter().find(|o| output_name(o) == name) {
                    Some(config::Output::Backlight(_)) => {
                        cfg.output.backlight.push(config::file::BacklightOutput {
                            name: name.to_string(),
                            path: None,
                            capturer: None,
                            vulkan_device: None,
                            predictor: None,
                            gamma: None,
                            enabled: None,
                            min_brightness: Some(min),
                            max_brightness: Some(max),
                        });
                    }
                    Some(config::Output::DdcUtil(_)) => {
                        cfg.output.ddcutil.push(config::file::DdcUtilOutput {
                            name: name.to_string(),
                            identifier: None,
                            capturer: None,
                            vulkan_device: None,
                            predictor: None,
                            gamma: None,
                            enabled: None,
                            min_brightness: Some(min),
                            max_brightness: Some(max),
                        });
                    }
                    None => anyhow::bail!("unknown output '{name}'"),
                }
            }
        }
    }
    config::save_file_config(&cfg)
}

fn is_keyboard(output: &config::Output) -> bool {
    matches!(output, config::Output::Backlight(output) if output.kind == config::BacklightKind::Keyboard)
}

fn log_discovered(output: &config::Output) {
    match output {
        config::Output::Backlight(output) if output.kind == config::BacklightKind::Keyboard => {
            log::debug!(
                "Discovered keyboard '{}' using backlight {}",
                output.name,
                output.path
            )
        }
        config::Output::Backlight(output) => log::debug!(
            "Discovered output '{}' using backlight {}",
            output.name,
            output.path
        ),
        config::Output::DdcUtil(output) => log::debug!(
            "Discovered output '{}' using DDC identifier '{}'",
            output.name,
            output.identifier
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use macro_rules_attribute::apply;
    use smol_macros::test;

    fn runtime(idle: bool) -> Runtime {
        let (registrations, _) = channel::unbounded();
        let (_, commands) = channel::unbounded();
        let mut runtime = Runtime::new(
            Vec::new(),
            als::Scale::Lux,
            HashMap::new(),
            registrations,
            commands,
            crate::control::Hub::new("none"),
            None,
            None,
        );
        runtime.idle_brightness = idle.then_some(30);
        runtime
    }

    fn add_session(runtime: &mut Runtime, name: &str, ddc: bool) -> Receiver<brightness::Command> {
        let output = if ddc {
            config::Output::DdcUtil(config::DdcUtilOutput {
                name: name.to_string(),
                identifier: name.to_string(),
                identifier_overridden: false,
                capturer: config::Capturer::None,
                vulkan_device: config::VulkanDevice::Auto,
                min_brightness: 1,
                min_brightness_percent: None,
                max_brightness_percent: None,
                predictor: config::Predictor::Adaptive,
                gamma: false,
                enabled: true,
            })
        } else {
            config::Output::Backlight(config::BacklightOutput {
                name: name.to_string(),
                path: String::new(),
                capturer: config::Capturer::None,
                vulkan_device: config::VulkanDevice::Auto,
                min_brightness: 1,
                min_brightness_percent: None,
                max_brightness_percent: None,
                kind: config::BacklightKind::Display,
                predictor: config::Predictor::Adaptive,
                als_direction: predictor::AlsDirection::Increasing,
                gamma: false,
                enabled: true,
            })
        };
        let (commands, receiver) = channel::unbounded();
        let active = Arc::new(AtomicBool::new(true));
        let capture_active = active.clone();
        let lifetime = brightness::Lifetime::default();
        let brightness_lifetime = lifetime.clone();
        runtime.sessions.insert(
            name.to_string(),
            Session {
                output,
                lifetime,
                active,
                brightness: smol::spawn(async move { brightness_lifetime.changed().await }),
                capturer: smol::spawn(async move {
                    while capture_active.load(Ordering::Relaxed) {
                        smol::Timer::after(Duration::from_millis(1)).await;
                    }
                }),
                gamma: None,
                commands,
                gamma_commands: None,
            },
        );
        receiver
    }

    async fn acknowledge_restore(commands: &Receiver<brightness::Command>) {
        let command = commands.recv().await.unwrap();
        assert!(matches!(
            command.action,
            brightness::CommandAction::IdleLeave
        ));
        command.response.send(Ok(80)).await.unwrap();
    }

    #[apply(test!)]
    async fn same_path_replacement_restarts_session_and_retains_pause() {
        let exercise = async {
            let fixture = crate::brightness::test_support::BacklightFixture::new(255);
            let mut runtime = runtime(false);
            let (registrations, receivers) = channel::unbounded::<Sender<als::Reading>>();
            runtime.registrations = registrations;
            let als = smol::spawn(async move {
                while let Ok(sender) = receivers.recv().await {
                    let _ = sender
                        .send(als::Reading {
                            value: 20,
                            stable: true,
                        })
                        .await;
                }
            });
            runtime.desired.insert(
                "panel".to_string(),
                config::Output::Backlight(config::BacklightOutput {
                    name: "panel".to_string(),
                    path: fixture.path.to_str().unwrap().to_string(),
                    capturer: config::Capturer::None,
                    vulkan_device: config::VulkanDevice::Auto,
                    min_brightness: 1,
                    min_brightness_percent: None,
                    max_brightness_percent: None,
                    kind: config::BacklightKind::Display,
                    predictor: config::Predictor::Manual { points: Vec::new() },
                    als_direction: predictor::AlsDirection::Increasing,
                    gamma: false,
                    enabled: true,
                }),
            );
            runtime.reconcile().await;
            assert!(runtime.sessions.contains_key("panel"));
            runtime
                .execute(crate::control::Action::Pause(
                    Some("panel".to_string()),
                    Some(Duration::from_secs(60)),
                ))
                .await
                .unwrap();
            let old_lifetime = runtime.sessions["panel"].lifetime.clone();
            fixture.replace(100);
            smol::future::race(old_lifetime.changed(), async {
                smol::Timer::after(Duration::from_secs(2)).await;
                panic!("Replacement was not detected");
            })
            .await;
            runtime.reconcile().await;
            assert!(runtime.sessions["panel"].lifetime.is_valid());
            assert!(runtime.pauses["panel"].is_paused());
            assert!(!runtime.failures.contains_key("panel"));
            assert_eq!(
                50,
                runtime
                    .output_command("panel", brightness::CommandAction::Get)
                    .await
                    .unwrap()
            );
            runtime
                .execute(crate::control::Action::Resume(Some("panel".to_string())))
                .await
                .unwrap();
            runtime.stop().await;
            als.cancel().await;
        };
        smol::future::race(exercise, async {
            smol::Timer::after(Duration::from_secs(10)).await;
            panic!("Session replacement did not finish");
        })
        .await;
    }

    #[apply(test!)]
    async fn invalidated_idle_session_is_removed_without_stale_restoration() {
        let mut runtime = runtime(true);
        let commands = add_session(&mut runtime, "panel", false);
        let session = runtime.sessions.get("panel").unwrap();
        runtime
            .desired
            .insert("panel".to_string(), session.output.clone());
        session.lifetime.invalidate();
        runtime.started.insert("panel".to_string());
        runtime.reconcile().await;
        assert!(runtime.sessions.is_empty());
        assert!(commands.is_empty());
        assert!(runtime.started.contains("panel"));
        assert!(runtime.desired.contains_key("panel"));
        assert!(!runtime.failures.contains_key("panel"));
    }

    #[apply(test!)]
    async fn shutdown_restores_all_idle_backlights() {
        let mut runtime = runtime(true);
        let first = add_session(&mut runtime, "first", false);
        let second = add_session(&mut runtime, "second", false);
        futures_util::join!(
            runtime.stop(),
            acknowledge_restore(&first),
            acknowledge_restore(&second)
        );
        assert!(runtime.sessions.is_empty());
    }

    #[apply(test!)]
    async fn active_shutdown_does_not_restore_brightness() {
        let mut runtime = runtime(false);
        let commands = add_session(&mut runtime, "panel", false);
        runtime.stop().await;
        assert!(commands.is_empty());
    }

    #[apply(test!)]
    async fn idle_shutdown_restores_ddc_brightness() {
        let mut runtime = runtime(true);
        let commands = add_session(&mut runtime, "monitor", true);
        futures_util::join!(runtime.stop(), acknowledge_restore(&commands));
        assert!(runtime.sessions.is_empty());
    }

    #[apply(test!)]
    async fn removal_restores_idle_outputs() {
        for ddc in [false, true] {
            let mut runtime = runtime(true);
            let commands = add_session(&mut runtime, "output", ddc);
            futures_util::join!(runtime.reconcile(), acknowledge_restore(&commands));
            assert!(runtime.sessions.is_empty());
        }
    }

    #[apply(test!)]
    async fn unexpected_capture_stop_restores_idle_brightness() {
        let mut runtime = runtime(true);
        let commands = add_session(&mut runtime, "panel", false);
        let session = runtime.sessions.get_mut("panel").unwrap();
        session.active.store(false, Ordering::Relaxed);
        while !session.capturer.is_finished() {
            smol::Timer::after(Duration::from_millis(1)).await;
        }
        futures_util::join!(runtime.reconcile(), acknowledge_restore(&commands));
        assert!(runtime.sessions.is_empty());
        assert!(runtime.failures.contains_key("panel"));
    }

    #[apply(test!)]
    async fn removal_does_not_restore_active_outputs() {
        for ddc in [false, true] {
            let mut runtime = runtime(false);
            let commands = add_session(&mut runtime, "output", ddc);
            runtime.reconcile().await;
            assert!(runtime.sessions.is_empty());
            assert!(commands.is_empty());
        }
    }

    #[apply(test!)]
    async fn shutdown_continues_after_restoration_errors() {
        let mut runtime = runtime(true);
        let failed = add_session(&mut runtime, "failed", false);
        let stopped = add_session(&mut runtime, "stopped", false);
        drop(stopped);
        futures_util::join!(runtime.stop(), async {
            let command = failed.recv().await.unwrap();
            assert!(matches!(
                command.action,
                brightness::CommandAction::IdleLeave
            ));
            command
                .response
                .send(Err("write failed".to_string()))
                .await
                .unwrap();
        });
        assert!(runtime.sessions.is_empty());
    }

    #[apply(test!)]
    async fn cancelled_removal_keeps_session_for_shutdown_restoration() {
        let mut runtime = runtime(true);
        let commands = add_session(&mut runtime, "panel", false);
        smol::future::race(runtime.reconcile(), async {
            let command = commands.recv().await.unwrap();
            assert!(matches!(
                command.action,
                brightness::CommandAction::IdleLeave
            ));
        })
        .await;
        assert!(runtime.sessions.contains_key("panel"));
        futures_util::join!(runtime.stop(), acknowledge_restore(&commands));
        assert!(runtime.sessions.is_empty());
    }

    #[apply(test!)]
    async fn cancelled_resume_keeps_idle_state_for_shutdown_restoration() {
        let mut runtime = runtime(true);
        let first = add_session(&mut runtime, "first", false);
        let second = add_session(&mut runtime, "second", false);
        smol::future::race(runtime.idle_event(idle::Event::Resumed), async {
            let command = smol::future::race(first.recv(), second.recv())
                .await
                .unwrap();
            assert!(matches!(
                command.action,
                brightness::CommandAction::IdleLeave
            ));
            command.response.send(Ok(80)).await.unwrap();
            let command = smol::future::race(first.recv(), second.recv())
                .await
                .unwrap();
            assert!(matches!(
                command.action,
                brightness::CommandAction::IdleLeave
            ));
        })
        .await;
        assert!(runtime.idle_brightness.is_some());
        futures_util::join!(
            runtime.stop(),
            acknowledge_restore(&first),
            acknowledge_restore(&second)
        );
    }

    #[apply(test!)]
    async fn completed_resume_clears_idle_state() {
        let mut runtime = runtime(true);
        let commands = add_session(&mut runtime, "panel", false);
        futures_util::join!(
            runtime.idle_event(idle::Event::Resumed),
            acknowledge_restore(&commands)
        );
        assert!(runtime.idle_brightness.is_none());
        runtime.stop().await;
        assert!(commands.is_empty());
    }
}
