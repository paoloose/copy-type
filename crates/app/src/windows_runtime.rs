use std::{error::Error, thread, time::Duration};

use log::{debug, error, info, warn};
use typing_copypaste_core::{
    ActivationFailure, CleanupResult, Effect, Event, InjectionResult, Machine, Notification,
    PreparedRun, State,
};
use typing_copypaste_platform::{CancellationToken, PlatformBackend, SourceText, TypingSpeed};
use typing_copypaste_platform_windows::{WinBackend, WinEvent};
use typing_copypaste_text_plan::{analyze_warnings, canonicalize_line_endings, compile};

use crate::settings::{Settings, default_path};

pub fn run() -> Result<(), Box<dyn Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_millis()
        .init();

    let settings_path = default_path();
    let settings = Settings::load(&settings_path)?;
    if !settings_path.exists() {
        settings.save(&settings_path)?;
        info!("Wrote default settings to {}", settings_path.display());
    }

    let mut backend = WinBackend::new()?;
    backend.register_shortcut(settings.shortcut)?;
    backend.install_cancellation_observer()?;
    info!("Backend ready ({:?}), shortcut registered", backend.id());
    info!("Ready for input");

    let mut machine = Machine::new();

    loop {
        backend.poll_messages()?;
        while let Some(event) = backend.poll_event() {
            debug!("Event: {:?}", event);
            let effects = handle_event(&mut machine, event);
            execute_effects(&mut machine, &mut backend, &settings, effects)?;
        }
        if matches!(machine.state(), State::Terminated) {
            info!("Machine terminated, exiting");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn handle_event(machine: &mut Machine, event: WinEvent) -> Vec<Effect> {
    match event {
        WinEvent::ShortcutPressed => {
            info!("Shortcut pressed, activation observed");
            machine.reduce(Event::ActivationObserved)
        }
        WinEvent::TriggerKeyDown => {
            debug!("Trigger key held");
            Vec::new()
        }
        WinEvent::ShortcutReleased => {
            debug!("Shortcut released");
            if let Some(run_id) = waiting_run_id(machine) {
                machine.reduce(Event::TriggerReleased { run_id })
            } else if let Some(run_id) = rearm_run_id(machine) {
                machine.reduce(Event::ShortcutRearmed { run_id })
            } else {
                Vec::new()
            }
        }
        WinEvent::ExternalKeyDown => {
            debug!("External key press detected");
            active_run_id(machine)
                .map(|run_id| machine.reduce(Event::ExternalKeyDown { run_id }))
                .unwrap_or_default()
        }
    }
}

fn execute_effects(
    machine: &mut Machine,
    backend: &mut WinBackend,
    settings: &Settings,
    effects: Vec<Effect>,
) -> Result<(), Box<dyn Error>> {
    for effect in effects {
        match effect {
            Effect::ReadClipboard { activation_id } => {
                debug!("Reading clipboard (activation {})", activation_id.0);
                let result = match backend.read_clipboard() {
                    Ok(value) if value.is_empty() => Err(ActivationFailure::ClipboardEmpty),
                    Ok(value) => SourceText::from_canonical(canonicalize_line_endings(&value))
                        .map_err(|_| ActivationFailure::InvalidClipboard),
                    Err(_) => Err(ActivationFailure::ClipboardUnavailable),
                };
                let follow_up = machine.reduce(Event::ClipboardRead {
                    activation_id,
                    result,
                });
                execute_effects(machine, backend, settings, follow_up)?;
            }
            Effect::CompileAndPreflight {
                activation_id,
                source,
            } => {
                debug!("Compiling plan (activation {})", activation_id.0);
                let result = prepare_run(backend, settings, source.as_str());
                let follow_up = machine.reduce(Event::PlanPrepared {
                    activation_id,
                    result,
                });
                execute_effects(machine, backend, settings, follow_up)?;
            }
            Effect::ArmCancellationObserver { .. } => {
                debug!("Arming cancellation observer");
            }
            Effect::DisarmCancellationObserver { .. } => {
                debug!("Disarming cancellation observer");
                backend.set_cancellation_token(None);
            }
            Effect::ArmRearmObserver { run_id } => {
                debug!("Arming rearm observer (run {})", run_id.0);
                if backend.shortcut_is_released() {
                    let follow_up = machine.reduce(Event::ShortcutRearmed { run_id });
                    execute_effects(machine, backend, settings, follow_up)?;
                }
            }
            Effect::BeginInjection { run_id } => {
                info!("Beginning injection (run {})", run_id.0);
                let Some((native_plan, action_count)) = committed_run(machine, run_id) else {
                    machine.reduce(Event::BackendLost);
                    continue;
                };
                let token = CancellationToken::new();
                backend.set_cancellation_token(Some(token.clone()));
                let speed = run_speed(machine, run_id).unwrap_or(TypingSpeed::Unthrottled);
                debug!("Injecting {} actions at {:?}", action_count, speed);
                let outcome = typing_copypaste_platform::inject_plan_paced(
                    backend,
                    native_plan,
                    action_count,
                    speed.batch_size(),
                    &token,
                    speed.action_interval(),
                );
                let result = match outcome {
                    typing_copypaste_platform::InjectionOutcome::Completed {
                        submitted_actions,
                    } => {
                        info!("Injection completed: {} actions", submitted_actions);
                        InjectionResult::Completed
                    }
                    typing_copypaste_platform::InjectionOutcome::Cancelled {
                        submitted_actions,
                    } => {
                        info!("Injection cancelled after {} actions", submitted_actions);
                        InjectionResult::Cancelled
                    }
                    typing_copypaste_platform::InjectionOutcome::Failed {
                        submitted_actions,
                        error,
                    } => {
                        error!(
                            "Injection failed after {} actions: {:?}",
                            submitted_actions, error
                        );
                        InjectionResult::Failed(
                            typing_copypaste_core::InjectionFailure::BackendError,
                        )
                    }
                };
                let follow_up = machine.reduce(Event::InjectionFinished { run_id, result });
                execute_effects(machine, backend, settings, follow_up)?;
            }
            Effect::CancelInjection { run_id } => {
                info!("Cancelling injection (run {})", run_id.0);
            }
            Effect::ReleaseSyntheticState { run_id } => {
                debug!("Releasing synthetic state (run {})", run_id.0);
                let result = committed_native_plan(machine, run_id)
                    .map(|plan| backend.release_synthetic_state(plan))
                    .unwrap_or(Err(typing_copypaste_platform::BackendError::Unavailable));
                let follow_up = machine.reduce(Event::CleanupFinished {
                    run_id,
                    result: if result.is_ok() {
                        CleanupResult::Complete
                    } else {
                        CleanupResult::Failed
                    },
                });
                execute_effects(machine, backend, settings, follow_up)?;
            }
            Effect::ReleasePreparedPlan { native_plan } => {
                debug!("Releasing prepared plan {:?}", native_plan);
                backend.release_synthetic_state(native_plan)?;
            }
            Effect::Notify(notification) => notify(notification),
            Effect::Exit => {
                info!("Exit requested");
                return Ok(());
            }
        }
    }
    Ok(())
}

fn notify(notification: Notification) {
    match &notification {
        Notification::ClipboardUnavailable => warn!("Clipboard unavailable"),
        Notification::ClipboardEmpty => warn!("Clipboard is empty"),
        Notification::PreparationFailed(failure) => warn!("Preparation failed: {:?}", failure),
        Notification::ConfirmationRequired(_) => info!("Confirmation required"),
        Notification::RuntimeFailure => error!("Runtime failure"),
        Notification::BackendUnavailable => error!("Backend unavailable"),
    }
}

fn prepare_run(
    backend: &mut WinBackend,
    settings: &Settings,
    source: &str,
) -> Result<PreparedRun, ActivationFailure> {
    let plan =
        compile(source, &settings.overrides).map_err(|_| ActivationFailure::UnsupportedPlan)?;
    let warnings =
        analyze_warnings(&plan, settings.speed).map_err(|_| ActivationFailure::UnsupportedPlan)?;
    let native_plan = backend
        .preflight(plan.actions())
        .map_err(|_| ActivationFailure::UnsupportedPlan)?;
    Ok(PreparedRun {
        plan,
        warnings,
        native_plan,
        snapshot: typing_copypaste_core::RunSnapshot {
            shortcut: settings.shortcut,
            speed: settings.speed,
            backend: backend.id().clone(),
        },
    })
}

fn active_run_id(machine: &Machine) -> Option<typing_copypaste_core::RunId> {
    match machine.state() {
        State::WaitingForTriggerRelease(run) | State::Typing(run) | State::Stopping { run, .. } => {
            Some(run.id)
        }
        _ => None,
    }
}

fn waiting_run_id(machine: &Machine) -> Option<typing_copypaste_core::RunId> {
    match machine.state() {
        State::WaitingForTriggerRelease(run) => Some(run.id),
        _ => None,
    }
}

fn rearm_run_id(machine: &Machine) -> Option<typing_copypaste_core::RunId> {
    match machine.state() {
        State::WaitingForRearm { run_id } => Some(*run_id),
        _ => None,
    }
}

fn committed_run(
    machine: &Machine,
    run_id: typing_copypaste_core::RunId,
) -> Option<(typing_copypaste_platform::NativePlan, usize)> {
    match machine.state() {
        State::WaitingForTriggerRelease(run) | State::Typing(run) if run.id == run_id => {
            Some((run.native_plan, run.plan.actions().len()))
        }
        _ => None,
    }
}

fn committed_native_plan(
    machine: &Machine,
    run_id: typing_copypaste_core::RunId,
) -> Option<typing_copypaste_platform::NativePlan> {
    match machine.state() {
        State::WaitingForTriggerRelease(run) | State::Typing(run) | State::Stopping { run, .. }
            if run.id == run_id =>
        {
            Some(run.native_plan)
        }
        _ => None,
    }
}

fn run_speed(machine: &Machine, run_id: typing_copypaste_core::RunId) -> Option<TypingSpeed> {
    match machine.state() {
        State::WaitingForTriggerRelease(run) | State::Typing(run) if run.id == run_id => {
            Some(run.snapshot.speed)
        }
        _ => None,
    }
}
