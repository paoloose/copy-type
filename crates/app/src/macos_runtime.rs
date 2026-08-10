#![allow(unsafe_code)]
#![allow(unsafe_op_in_unsafe_fn)]

use std::error::Error;
use std::ffi::{CString, c_char, c_void};
use std::mem;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use log::{debug, error, info, warn};
use typing_copypaste_core::{
    ActivationFailure, CleanupResult, Effect, Event, InjectionResult, Machine, Notification,
    PreparedRun, State,
};
use typing_copypaste_platform::{CancellationToken, PlatformBackend, SourceText};
use typing_copypaste_platform_macos::{MacBackend, MacEvent};
use typing_copypaste_text_plan::{analyze_warnings, canonicalize_line_endings, compile};

use crate::macos_settings::open_settings_dialog;
use crate::macos_tray::{Tray, TrayAction};
use crate::settings::{Settings, default_path};

type Id = *mut c_void;
type CFType = *mut c_void;
type CFRunLoopTimerRef = *mut c_void;

#[repr(C)]
struct CFRunLoopTimerContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

struct RuntimeState {
    backend: MacBackend,
    machine: Machine,
    settings: Settings,
    settings_path: std::path::PathBuf,
    confirmation: Option<String>,
    shutdown: Option<Result<(), Box<dyn Error>>>,
    ticks: u64,
    last_permission_logged: Option<(bool, bool)>,
}

// Pointer to the heap-allocated RuntimeState. Touched only from the main
// thread (the run-loop timer callback), so the raw pointer is never accessed
// concurrently; it just lives in a static for the run loop to reach.
unsafe impl Send for RuntimeStatePtr {}
unsafe impl Sync for RuntimeStatePtr {}

#[derive(Debug, Clone, Copy)]
struct RuntimeStatePtr(*mut RuntimeState);

static RUNTIME: OnceLock<RuntimeStatePtr> = OnceLock::new();
static REQ_PERMISSION_OPENED: AtomicBool = AtomicBool::new(false);

type CFRunLoopTimerCallBack = extern "C" fn(CFRunLoopTimerRef, *mut c_void) -> ();

#[link(name = "AppKit", kind = "framework")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Id;
    fn objc_msgSend();

    fn CFRunLoopGetCurrent() -> CFType;
    fn CFRunLoopAddTimer(run_loop: CFType, timer: CFRunLoopTimerRef, mode: CFType);
    fn CFAbsoluteTimeGetCurrent() -> f64;
    fn CFRunLoopTimerCreate(
        allocator: CFType,
        fire_date: f64,
        interval: f64,
        flags: u32,
        order: isize,
        callback: CFRunLoopTimerCallBack,
        context: *const CFRunLoopTimerContext,
    ) -> CFRunLoopTimerRef;
    static kCFRunLoopCommonModes: CFType;
}

extern "C" fn runtime_timer(_timer: CFRunLoopTimerRef, _info: *mut c_void) {
    let ptr = match RUNTIME.get() {
        Some(ptr) => ptr.0,
        None => return,
    };
    let state = unsafe { &mut *ptr };
    // Never let a panic unwind across the extern "C" boundary (that would
    // abort the process with an unhelpful "cannot unwind" message). Catch it
    // here and log the actual payload instead.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_tick(state);
    }));
    if let Err(payload) = outcome {
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(|s| s.as_str()))
            .unwrap_or("(non-string panic)");
        error!("Panic in run tick: {message}");
    }
}

/// Runs one iteration of the machine loop from the main run-loop timer. The
/// AppKit event loop owns all window/status-bar event delivery; this tick only
/// drains the hotkey/tray channels and advances the state machine.
fn run_tick(state: &mut RuntimeState) {
    state.ticks += 1;
    if state.ticks % 100 == 0 {
        let (listen, post) = MacBackend::permission_status();
        let trusted = MacBackend::ax_trusted();
        if state.last_permission_logged != Some((listen, post)) {
            state.last_permission_logged = Some((listen, post));
            info!(
                "Accessibility recheck: trusted={}, listen={}, post={}",
                trusted, listen, post
            );
        }
        if listen && !state.backend.cancellation_observer_ready() {
            match state.backend.install_cancellation_observer() {
                Ok(()) => info!("Cancellation observer installed; ESC cancellation ready"),
                Err(error) => warn!("Cancellation observer retry failed: {error:?}"),
            }
        }
    }

    if let Some(msg) = state.confirmation.take() {
        show_confirm_window(&msg);
    }

    match Tray::poll_tray_action() {
        Some(TrayAction::Settings) => {
            info!("Settings selected from tray");
            // Modal dialog; AppKit runs its own nested loop, then we resume.
            open_settings_dialog();
        }
        Some(TrayAction::Quit) => {
            info!("Quit selected from tray");
            request_shutdown(state, Ok(()));
            return;
        }
        None => {}
    }

    if let Ok(new_settings) = Settings::load(&state.settings_path)
        && new_settings != state.settings
    {
        if new_settings.shortcut != state.settings.shortcut {
            let _ = state.backend.register_shortcut(new_settings.shortcut);
            info!("Shortcut changed, re-registered");
        }
        debug!("Settings reloaded from disk");
        state.settings = new_settings;
    }

    while let Some(event) = state.backend.poll_event() {
        debug!("Event: {:?}", event);
        let effects = handle_backend_event(&mut state.machine, event);
        if let Err(error) = execute_effects(
            &mut state.machine,
            &mut state.backend,
            &state.settings,
            effects,
            &mut state.confirmation,
        ) {
            request_shutdown(state, Err(error));
            return;
        }
        if matches!(state.machine.state(), State::Terminated) {
            info!("Machine terminated, exiting");
            request_shutdown(state, Ok(()));
            return;
        }
    }
}

fn request_shutdown(state: &mut RuntimeState, result: Result<(), Box<dyn Error>>) {
    state.shutdown = Some(result);
    unsafe {
        let app = send0(
            objc_getClass(c"NSApplication".as_ptr()),
            sel("sharedApplication"),
        );
        // `terminate:` forces the app to exit (default quit path used by
        // Cmd+Q). Passing `stop:` does not unwind `[NSApp run]` reliably
        // under the accessory activation policy and leaves the process
        // hanging in the menu-bar mode.
        let sender: *mut c_void = std::ptr::null_mut();
        let function: unsafe extern "C" fn(Id, Id, Id) -> Id =
            mem::transmute(objc_msgSend as *const ());
        function(app, sel("terminate:"), sender);
    }
}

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
    unsafe {
        let app = send0(
            objc_getClass(c"NSApplication".as_ptr()),
            sel("sharedApplication"),
        );
        // Start as a regular app: on macOS 26 (Tahoe), setting the
        // accessory policy before the status item exists prevents the
        // NSStatusItem from ever rendering in the menu bar. We switch to
        // accessory after the tray is created (see below) to hide the Dock
        // icon.
        send1_i64(app, sel("setActivationPolicy:"), 0);
        send0(app, sel("finishLaunching"));
        // Ensure the app is registered with the WindowServer before creating
        // the status item.
        let bool_byval: unsafe extern "C" fn(Id, Id, bool) -> Id =
            mem::transmute(objc_msgSend as *const ());
        bool_byval(app, sel("activateIgnoringOtherApps:"), true);
    }

    let tray = Tray::install()?;
    info!("Tray installed");

    // The status item is now created; switch to accessory policy so the app
    // stays hidden from the Dock. Setting this after creation avoids the
    // macOS 26 status-item rendering bug triggered when the accessory policy
    // is set before the item exists, while still keeping the app out of the
    // Dock.
    unsafe {
        let app = send0(
            objc_getClass(c"NSApplication".as_ptr()),
            sel("sharedApplication"),
        );
        send1_i64(app, sel("setActivationPolicy:"), 1);
    }

    let (listen_access, post_access) = MacBackend::permission_status();
    error!(
        "Accessibility status: AX trusted={}, listen={}, post={}",
        MacBackend::ax_trusted(),
        listen_access,
        post_access
    );
    if let Some(path) = std::env::var_os("TCP_PERMS_DUMP") {
        let _ = std::fs::write(
            path,
            format!(
                "ax={} listen={} post={} pid={}\n",
                MacBackend::ax_trusted(),
                listen_access,
                post_access,
                std::process::id()
            ),
        );
    }
    if !listen_access {
        error!("Input Monitoring permission is missing; requesting it so physical ESC can cancel.");
        let granted = MacBackend::request_listen_event_access();
        info!("Input Monitoring access requested (granted now: {granted})");
    }
    if !post_access {
        if !MacBackend::ax_trusted() {
            error!("Accessibility permission is missing; requesting the Accessibility prompt.");
            let trusted = MacBackend::request_accessibility_access();
            info!("Accessibility access requested (trusted now: {trusted})");
        }
        error!(
            "Accessibility post permission is missing; CGEventPost injection will be \
             unavailable until it is granted. Requesting it now."
        );
        let granted = MacBackend::request_post_event_access();
        info!("Post-event access requested (granted now: {granted})");
    }

    let mut backend = match MacBackend::new() {
        Ok(backend) => backend,
        Err(error) => {
            warn!("Backend unavailable: {error:?}; stopping startup");
            return Err(error.into());
        }
    };
    backend.set_accessibility_ready(true);
    if let Err(error) = backend.register_shortcut(settings.shortcut) {
        warn!("Shortcut could not be registered (permission missing?): {error:?}");
    }
    if let Err(error) = backend.install_cancellation_observer() {
        warn!("Cancellation observer unavailable: {error:?}");
    }
    info!("Background ready ({:?})", backend.id());

    let state = Box::new(RuntimeState {
        backend,
        machine: Machine::new(),
        settings_path,
        settings,
        confirmation: None,
        shutdown: None,
        ticks: 0,
        last_permission_logged: None,
    });
    let ptr = Box::into_raw(state);
    RUNTIME
        .set(RuntimeStatePtr(ptr))
        .expect("runtime state already initialized");

    // Keep the tray alive for the whole run (dropping it removes the status item).
    std::mem::forget(tray);

    // Install a repeating timer on the main run loop that advances the machine.
    install_runtime_timer();

    // Run the application; AppKit owns the run loop and drives the status bar.
    // run() returns once `stop:` is sent (see request_shutdown).
    unsafe {
        let app = send0(
            objc_getClass(c"NSApplication".as_ptr()),
            sel("sharedApplication"),
        );
        send0(app, sel("run"));
    }

    let mut state = unsafe { Box::from_raw(ptr) };
    state.shutdown.take().unwrap_or(Ok(()))
}

fn install_runtime_timer() {
    unsafe {
        let run_loop = CFRunLoopGetCurrent();
        let context = CFRunLoopTimerContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        let interval = 0.005;
        let timer = CFRunLoopTimerCreate(
            std::ptr::null_mut(),
            CFAbsoluteTimeGetCurrent() + interval,
            interval,
            0,
            0,
            runtime_timer,
            &context,
        );
        CFRunLoopAddTimer(run_loop, timer, kCFRunLoopCommonModes);
    }
}

fn show_confirm_window(message: &str) {
    let script = format!(
        "display dialog \"{}\" with title \"Confirmation Required\" buttons {{\"OK, press shortcut again\"}} default button 1",
        message.replace('"', "\\\"").replace('\n', " "),
    );
    let _ = std::process::Command::new("osascript")
        .arg("-e")
        .arg(&script)
        .output();
}

fn handle_backend_event(machine: &mut Machine, event: MacEvent) -> Vec<Effect> {
    let mut effects = Vec::new();
    match event {
        MacEvent::ShortcutPressed => {
            info!("Shortcut pressed, activation observed");
            effects.extend(machine.reduce(Event::ActivationObserved));
        }
        MacEvent::TriggerKeyDown => {
            debug!("Trigger key held");
        }
        MacEvent::ShortcutReleased => {
            debug!("Shortcut released");
            let run_id = waiting_run_id(machine);
            if let Some(run_id) = run_id {
                effects.extend(machine.reduce(Event::TriggerReleased { run_id }));
            }
            if let Some(run_id) = rearm_run_id(machine) {
                effects.extend(machine.reduce(Event::ShortcutRearmed { run_id }));
            }
        }
        MacEvent::EscapePressed => {
            info!("Escape pressed, cancelling active run");
            if let Some(run_id) = active_run_id(machine) {
                effects.extend(machine.reduce(Event::ExternalKeyDown { run_id }));
            }
        }
        MacEvent::ExternalKeyDown => {
            debug!("External key press detected");
            if let Some(run_id) = active_run_id(machine) {
                effects.extend(machine.reduce(Event::ExternalKeyDown { run_id }));
            }
        }
        MacEvent::ObserverLost => {
            warn!("Event tap observer lost");
            effects.extend(machine.reduce(Event::BackendLost));
        }
        MacEvent::InjectionFinished { run_id, outcome } => {
            let result = match outcome {
                typing_copypaste_platform::InjectionOutcome::Completed { submitted_actions } => {
                    info!("Injection completed: {} actions", submitted_actions);
                    InjectionResult::Completed
                }
                typing_copypaste_platform::InjectionOutcome::Cancelled { submitted_actions } => {
                    info!("Injection cancelled after {} actions", submitted_actions);
                    InjectionResult::Cancelled
                }
                typing_copypaste_platform::InjectionOutcome::Failed {
                    submitted_actions,
                    error,
                } => {
                    if error == typing_copypaste_platform::BackendError::PermissionRequired {
                        if !REQ_PERMISSION_OPENED.swap(true, Ordering::SeqCst) {
                            error!(
                                "Injection denied: the Accessibility (post events) \
                                 permission is missing ({} actions submitted); requesting it.",
                                submitted_actions
                            );
                            let granted = MacBackend::request_post_event_access();
                            info!(
                                "Requested the post events permission (granted now: {granted}). \
                                 Grant it to Typing Copypaste, then press Ctrl+Alt+V again."
                            );
                        } else {
                            warn!(
                                "Injection still denied ({} actions): permission prompt \
                                 already shown. Grant it and press Ctrl+Alt+V again.",
                                submitted_actions
                            );
                        }
                    } else {
                        error!(
                            "Injection failed after {} actions: {:?}",
                            submitted_actions, error
                        );
                    }
                    InjectionResult::Failed(typing_copypaste_core::InjectionFailure::BackendError)
                }
            };
            effects.extend(machine.reduce(Event::InjectionFinished {
                run_id: typing_copypaste_core::RunId(run_id),
                result,
            }));
        }
    }
    effects
}

fn execute_effects(
    machine: &mut Machine,
    backend: &mut MacBackend,
    settings: &Settings,
    effects: Vec<Effect>,
    confirmation: &mut Option<String>,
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
                execute_effects(machine, backend, settings, follow_up, confirmation)?;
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
                execute_effects(machine, backend, settings, follow_up, confirmation)?;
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
                    execute_effects(machine, backend, settings, follow_up, confirmation)?;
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
                let speed = run_speed(machine, run_id)
                    .unwrap_or(typing_copypaste_platform::TypingSpeed::Unthrottled);
                debug!("Injecting {} actions at {:?}", action_count, speed);
                // Off-load the typed sequence to a worker thread so the run-loop
                // keeps processing hotkey/tap events while typing is in flight.
                // The chord-cancel path (a second shortcut press) remains
                // permission-light: it cancels this token, and the worker reports
                // the outcome back as MacEvent::InjectionFinished.
                if let Err(error) = backend.inject_prepared_async(
                    run_id.0,
                    native_plan,
                    action_count,
                    speed.batch_size(),
                    &token,
                    speed.action_interval(),
                ) {
                    error!("Failed to start async injection: {:?}", error);
                    let result = InjectionResult::Failed(
                        typing_copypaste_core::InjectionFailure::BackendError,
                    );
                    let follow_up = machine.reduce(Event::InjectionFinished { run_id, result });
                    execute_effects(machine, backend, settings, follow_up, confirmation)?;
                }
            }
            Effect::CancelInjection { run_id } => {
                info!("Cancelling injection (run {})", run_id.0);
                backend.cancel_active_injection();
            }
            Effect::ReleaseSyntheticState { run_id } => {
                debug!("Releasing synthetic state (run {})", run_id.0);
                let result = committed_native_plan(machine, run_id)
                    .map(|native_plan| backend.release_synthetic_state(native_plan))
                    .unwrap_or(Err(typing_copypaste_platform::BackendError::Unavailable));
                let follow_up = machine.reduce(Event::CleanupFinished {
                    run_id,
                    result: if result.is_ok() {
                        CleanupResult::Complete
                    } else {
                        CleanupResult::Failed
                    },
                });
                execute_effects(machine, backend, settings, follow_up, confirmation)?;
            }
            Effect::ReleasePreparedPlan { native_plan } => {
                debug!("Releasing prepared plan {:?}", native_plan);
                backend.release_synthetic_state(native_plan)?;
            }
            Effect::Notify(notification) => notify(notification, confirmation),
            Effect::Exit => {
                info!("Exit requested");
                return Ok(());
            }
        }
    }
    Ok(())
}

fn notify(notification: Notification, confirmation: &mut Option<String>) {
    match &notification {
        Notification::ClipboardUnavailable => warn!("Clipboard unavailable"),
        Notification::ClipboardEmpty => warn!("Clipboard is empty"),
        Notification::PreparationFailed(failure) => warn!("Preparation failed: {:?}", failure),
        Notification::ConfirmationRequired(analysis) => {
            info!(
                "Confirmation required: {} actions, {} warning(s)",
                analysis.action_count,
                analysis.reasons.len()
            );
            *confirmation = Some(format!(
                "{} actions require confirmation.\n\n{}\n\nPress Ctrl+Alt+V again to confirm.",
                analysis.action_count,
                warning_summary(analysis)
            ));
        }
        Notification::RuntimeFailure => error!("Runtime failure"),
        Notification::BackendUnavailable => error!("Backend unavailable"),
    }
}

fn prepare_run(
    backend: &mut MacBackend,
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

fn warning_summary(analysis: &typing_copypaste_text_plan::WarningAnalysis) -> String {
    analysis
        .reasons
        .iter()
        .map(|reason| match reason {
            typing_copypaste_platform::WarningReason::SourceContainsNewlines { count } => {
                format!("- {count} newline(s)")
            }
            typing_copypaste_platform::WarningReason::SourceContainsSpecialCharacters { count } => {
                format!("- {count} special character(s)")
            }
            typing_copypaste_platform::WarningReason::LongUnthrottledRun { action_count } => {
                format!("- long unthrottled run ({action_count} actions)")
            }
            typing_copypaste_platform::WarningReason::LongPacedRun {
                action_count,
                actions_per_second,
            } => {
                format!("- long paced run ({action_count} actions at {actions_per_second}/second)")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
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

fn run_speed(
    machine: &Machine,
    run_id: typing_copypaste_core::RunId,
) -> Option<typing_copypaste_platform::TypingSpeed> {
    match machine.state() {
        State::WaitingForTriggerRelease(run) | State::Typing(run) if run.id == run_id => {
            Some(run.snapshot.speed)
        }
        _ => None,
    }
}

unsafe fn c_str(s: &str) -> CString {
    CString::new(s).expect("no NUL")
}

unsafe fn sel(s: &str) -> Id {
    sel_registerName(c_str(s).as_ptr())
}

unsafe fn send0(receiver: Id, selector: Id) -> Id {
    let fn0: unsafe extern "C" fn(Id, Id) -> Id = mem::transmute(objc_msgSend as *const ());
    fn0(receiver, selector)
}

unsafe fn send1_i64(receiver: Id, selector: Id, arg: i64) -> Id {
    let fn1i: unsafe extern "C" fn(Id, Id, i64) -> Id = mem::transmute(objc_msgSend as *const ());
    fn1i(receiver, selector, arg)
}
