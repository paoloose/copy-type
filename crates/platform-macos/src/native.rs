#![allow(unsafe_code)]
#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char, c_void},
    mem,
    process::Command,
    ptr::null_mut,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use typing_copypaste_platform::{
    BackendError, BackendId, BackendReadiness, BackendServices, CancellationToken, InjectionBatch,
    InjectionOutcome, LogicalAction, LogicalKey, MAX_CLIPBOARD_BYTES, Modifiers, NativePlan,
    PlatformBackend, PreflightFailure, Shortcut, ShortcutKey,
};

type CFTypeRef = *mut c_void;
type CGEventSourceRef = CFTypeRef;
type CGEventRef = CFTypeRef;
type EventTargetRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHotKeyRef = *mut c_void;
type CFMachPortRef = CFTypeRef;
type CFRunLoopSourceRef = CFTypeRef;
type CFRunLoopRef = CFTypeRef;
type OSStatus = i32;

const NO_ERR: OSStatus = 0;
const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE: u32 = 1;
const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_EVENT_SOURCE_USER_DATA: u32 = 42;
const EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const EVENT_HOT_KEY_PRESSED: u32 = 5;
const EVENT_HOT_KEY_RELEASED: u32 = 6;
const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
const CG_EVENT_KEY_DOWN: u32 = 10;
const CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;
const EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const CONTROL_KEY: u32 = 0x1000;
const OPTION_KEY: u32 = 0x0800;
const SHIFT_KEY: u32 = 0x0200;
const COMMAND_KEY: u32 = 0x0100;
const CG_EVENT_FLAG_MASK_CONTROL: u64 = 1 << 18;
const CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 1 << 19;
const ESCAPE_KEY_CODE: u32 = 53;

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventHotKeyIdOutput {
    id: EventHotKeyId,
}

type EventHandlerCallRef = *mut c_void;
type EventRef = *mut c_void;
type EventHandlerProc =
    unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state_id: u32) -> CGEventSourceRef;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: u16,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        length: usize,
        unicode_string: *const u16,
    );
    fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventGetFlags(event: CGEventRef) -> u64;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGPreflightListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: CFTypeRef);
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(run_loop: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFTypeRef);
    fn CFMachPortCreateRunLoopSource(
        allocator: CFTypeRef,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    static kCFRunLoopCommonModes: CFTypeRef;
    static kCFBooleanTrue: CFTypeRef;
    static kAXTrustedCheckOptionPrompt: CFTypeRef;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandlerProc,
        num_types: u32,
        event_types: *const EventTypeSpec,
        user_data: *mut c_void,
        handler_ref: *mut EventHandlerRef,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        hot_key_id: EventHotKeyId,
        target: EventTargetRef,
        options: u32,
        hot_key_ref: *mut EventHotKeyRef,
    ) -> OSStatus;
    fn UnregisterEventHotKey(hot_key_ref: EventHotKeyRef) -> OSStatus;
    fn RemoveEventHandler(handler_ref: EventHandlerRef) -> OSStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: u32,
        actual_size: *mut u32,
        data: *mut c_void,
    ) -> OSStatus;
    fn GetEventKind(event: EventRef) -> u32;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacEvent {
    ShortcutPressed,
    ShortcutReleased,
    EscapePressed,
    ExternalKeyDown,
    TriggerKeyDown,
    ObserverLost,
    InjectionFinished {
        run_id: u64,
        outcome: InjectionOutcome,
    },
}

static HOTKEY_EVENTS: OnceLock<Mutex<Option<mpsc::Sender<MacEvent>>>> = OnceLock::new();
static ACTIVE_CANCELLATION: OnceLock<Mutex<Option<CancellationToken>>> = OnceLock::new();
static OWN_EVENT_TAG: AtomicI64 = AtomicI64::new(0);
static TRIGGER_KEYCODE: AtomicI64 = AtomicI64::new(-1);
static TRIGGER_MODIFIERS: AtomicI64 = AtomicI64::new(0);

type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: *mut c_void,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

unsafe extern "C" fn event_tap_callback(
    proxy: *mut c_void,
    event_type: u32,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    // macOS may transiently disable a tap while the system is handling secure
    // input or permission sheets. The tap proxy tells us this tap is still valid,
    // so re-enable instead of declaring the observer lost permanently.
    if event_type == CG_EVENT_TAP_DISABLED_BY_TIMEOUT
        || event_type == CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        CGEventTapEnable(proxy, true);
        return event;
    }

    if event_type == CG_EVENT_KEY_DOWN
        && CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA)
            != OWN_EVENT_TAG.load(Ordering::Acquire)
    {
        let keycode = CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE);
        let flags = CGEventGetFlags(event);
        let trigger_modifiers = TRIGGER_MODIFIERS.load(Ordering::Acquire) as u64;
        let is_trigger = keycode == TRIGGER_KEYCODE.load(Ordering::Acquire)
            && flags & (CG_EVENT_FLAG_MASK_CONTROL | CG_EVENT_FLAG_MASK_ALTERNATE)
                == trigger_modifiers;
        if is_trigger {
            if let Some(sender) = HOTKEY_EVENTS
                .get_or_init(|| Mutex::new(None))
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
            {
                let _ = sender.send(MacEvent::TriggerKeyDown);
            }
            return event;
        }
        if keycode == i64::from(ESCAPE_KEY_CODE) {
            if let Some(token) = ACTIVE_CANCELLATION
                .get_or_init(|| Mutex::new(None))
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
            {
                token.cancel();
            }
            if let Some(sender) = HOTKEY_EVENTS
                .get_or_init(|| Mutex::new(None))
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
            {
                let _ = sender.send(MacEvent::EscapePressed);
            }
        }
    }
    event
}

unsafe extern "C" fn hotkey_handler(
    _call_ref: EventHandlerCallRef,
    event: EventRef,
    _user_data: *mut c_void,
) -> OSStatus {
    let mut actual_type = 0;
    let mut actual_size = 0;
    let mut output = EventHotKeyIdOutput {
        id: EventHotKeyId {
            signature: 0,
            id: 0,
        },
    };
    let status = GetEventParameter(
        event,
        EVENT_PARAM_DIRECT_OBJECT,
        TYPE_EVENT_HOT_KEY_ID,
        &mut actual_type,
        mem::size_of::<EventHotKeyIdOutput>() as u32,
        &mut actual_size,
        (&mut output as *mut EventHotKeyIdOutput).cast(),
    );
    if status != NO_ERR {
        return status;
    }
    if output.id.signature != u32::from_be_bytes(*b"TCVP") {
        return NO_ERR;
    }
    let event = match GetEventKind(event) {
        EVENT_HOT_KEY_PRESSED => MacEvent::ShortcutPressed,
        EVENT_HOT_KEY_RELEASED => MacEvent::ShortcutReleased,
        _ => return NO_ERR,
    };
    if let Some(sender) = HOTKEY_EVENTS
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
    {
        let _ = sender.send(event);
    }
    NO_ERR
}

#[derive(Clone, Debug)]
enum MacAtom {
    Unicode(Vec<u16>),
    Chord { key_code: u16, modifiers: Modifiers },
}

#[derive(Clone, Debug)]
struct MacPlan {
    atoms: Vec<MacAtom>,
}

pub struct MacBackend {
    id: BackendId,
    source: CGEventSourceRef,
    plans: BTreeMap<u64, MacPlan>,
    next_plan: u64,
    hot_key: Option<EventHotKeyRef>,
    handler: Option<EventHandlerRef>,
    events: mpsc::Receiver<MacEvent>,
    shortcut_released: bool,
    accessibility_ready: bool,
    tap: Option<CFMachPortRef>,
    tap_source: Option<CFRunLoopSourceRef>,
    user_tag: i64,
    observer_lost: bool,
    held_keys: Vec<u16>,
    script_mode: bool,
}

impl MacBackend {
    pub fn new() -> Result<Self, BackendError> {
        let source = unsafe { CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE) };
        if source.is_null() {
            return Err(BackendError::Unavailable);
        }
        let (sender, receiver) = mpsc::channel();
        let slot = HOTKEY_EVENTS.get_or_init(|| Mutex::new(None));
        let mut guard = slot.lock().map_err(|_| BackendError::Unavailable)?;
        if guard.is_some() {
            return Err(BackendError::Unavailable);
        }
        *guard = Some(sender);
        drop(guard);

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| BackendError::Unavailable)?
            .as_nanos() as i64;
        let user_tag = ((std::process::id() as i64) << 32) ^ timestamp;
        OWN_EVENT_TAG.store(user_tag, Ordering::Release);

        Ok(Self {
            id: BackendId::new("macos-coregraphics"),
            source,
            plans: BTreeMap::new(),
            next_plan: 1,
            hot_key: None,
            handler: None,
            events: receiver,
            shortcut_released: true,
            accessibility_ready: false,
            tap: None,
            tap_source: None,
            user_tag,
            observer_lost: false,
            held_keys: Vec::new(),
            script_mode: false,
        })
    }

    #[must_use]
    pub fn poll_event(&mut self) -> Option<MacEvent> {
        let event = self.events.try_recv().ok()?;
        match event {
            MacEvent::ShortcutPressed | MacEvent::TriggerKeyDown => {
                self.shortcut_released = false;
            }
            MacEvent::ShortcutReleased => {
                self.shortcut_released = true;
            }
            MacEvent::EscapePressed | MacEvent::ExternalKeyDown => {}
            MacEvent::ObserverLost => {
                self.observer_lost = true;
            }
            MacEvent::InjectionFinished { .. } => {
                // The run is over; stop intercepting Escape so it behaves
                // normally system-wide until the next injection.
            }
        }
        Some(event)
    }

    #[must_use]
    pub fn shortcut_is_released(&self) -> bool {
        self.shortcut_released
    }

    /// Accessibility permission is intentionally supplied by the app after its native probe.
    pub fn set_accessibility_ready(&mut self, ready: bool) {
        self.accessibility_ready = ready;
    }

    #[must_use]
    pub fn permission_status() -> (bool, bool) {
        unsafe { (CGPreflightListenEventAccess(), CGPreflightPostEventAccess()) }
    }

    pub fn request_listen_event_access() -> bool {
        unsafe { CGRequestListenEventAccess() }
    }

    #[must_use]
    pub fn cancellation_observer_ready(&self) -> bool {
        self.tap.is_some() && !self.observer_lost
    }

    /// Whether CGEventPost can deliver keystrokes. This requires the macOS
    /// "post" accessibility sub-permission (queried by CGPreflightPostEventAccess),
    /// which the modern API can request on demand. CGEventPost is preferred
    /// over the System Events/osascript path because it involves no AppleEvents
    /// Automation permission at all.
    #[must_use]
    pub fn can_post_events() -> bool {
        unsafe { CGPreflightPostEventAccess() }
    }

    /// Prompts for the macOS "post events" (input) permission via the modern
    /// TCC dialog. Returns true once posting is permitted.
    #[must_use]
    pub fn request_post_event_access() -> bool {
        unsafe { CGRequestPostEventAccess() }
    }

    /// Whether the app is trusted by macOS Accessibility (the umbrella check
    /// behind both the listen and post preflight queries).
    #[must_use]
    pub fn ax_trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    pub fn request_accessibility_access() -> bool {
        unsafe {
            if AXIsProcessTrusted() {
                return true;
            }
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let options = CFDictionaryCreate(
                std::ptr::null_mut(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                std::ptr::null(),
                std::ptr::null(),
            );
            if options.is_null() {
                return false;
            }
            let trusted = AXIsProcessTrustedWithOptions(options);
            CFRelease(options);
            trusted
        }
    }

    pub fn install_cancellation_observer(&mut self) -> Result<(), BackendError> {
        let event_mask = 1_u64 << CG_EVENT_KEY_DOWN;
        let tap = unsafe {
            CGEventTapCreate(
                K_CG_HID_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                event_mask,
                event_tap_callback,
                null_mut(),
            )
        };
        if tap.is_null() {
            return Err(BackendError::ObserverLost);
        }
        let source = unsafe { CFMachPortCreateRunLoopSource(null_mut(), tap, 0) };
        if source.is_null() {
            unsafe { CFRelease(tap) };
            return Err(BackendError::ObserverLost);
        }
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        unsafe { CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes) };
        unsafe { CGEventTapEnable(tap, true) };
        self.tap = Some(tap);
        self.tap_source = Some(source);
        self.observer_lost = false;
        Ok(())
    }

    pub fn set_cancellation_token(&mut self, token: Option<CancellationToken>) {
        if let Ok(mut guard) = ACTIVE_CANCELLATION.get_or_init(|| Mutex::new(None)).lock() {
            *guard = token;
        }
    }

    fn ensure_hotkey_handler(&mut self) -> Result<(), BackendError> {
        if self.handler.is_some() {
            return Ok(());
        }
        let target = unsafe { GetApplicationEventTarget() };
        let event_types = [
            EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOT_KEY_PRESSED,
            },
            EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOT_KEY_RELEASED,
            },
        ];
        let mut handler = null_mut();
        let status = unsafe {
            InstallEventHandler(
                target,
                hotkey_handler,
                event_types.len() as u32,
                event_types.as_ptr(),
                null_mut(),
                &mut handler,
            )
        };
        if status != NO_ERR {
            return Err(BackendError::Unavailable);
        }
        self.handler = Some(handler);
        Ok(())
    }

    /// Cancels the token armed for the current run. Called from the run loop
    /// when the machine reduces the chord-cancel path (a second shortcut press
    /// during typing). The Carbon hotkey callback always fires, so this remains
    /// permission-light even when the any-key event observer is unavailable.
    pub fn cancel_active_injection(&mut self) {
        if let Ok(mut guard) = ACTIVE_CANCELLATION.get_or_init(|| Mutex::new(None)).lock()
            && let Some(token) = guard.take()
        {
            token.cancel();
        }
    }

    pub fn inject_prepared(
        &mut self,
        plan: NativePlan,
        action_count: usize,
        max_batch: usize,
        cancellation: &CancellationToken,
        action_interval: Option<std::time::Duration>,
    ) -> typing_copypaste_platform::InjectionOutcome {
        // CGEventPost is the preferred injector: it types into the focused app
        // and needs only the macOS Accessibility "post events" permission (no
        // AppleEvents Automation grant at all). System Events is the fallback
        // when that permission is not available.
        self.script_mode = !Self::can_post_events();
        if max_batch == 0 {
            return typing_copypaste_platform::InjectionOutcome::Failed {
                submitted_actions: 0,
                error: BackendError::InvalidBatchSize,
            };
        }
        if self.script_mode
            && let Some(interval) = action_interval
        {
            return self.inject_script_paced(plan, action_count, interval, cancellation);
        }
        let mut submitted_actions = 0;
        while submitted_actions < action_count {
            if cancellation.is_cancelled() {
                self.cancel_injection(plan);
                return typing_copypaste_platform::InjectionOutcome::Cancelled {
                    submitted_actions,
                };
            }
            let requested = (action_count - submitted_actions).min(max_batch);
            let batch = match self.inject_batch(plan, submitted_actions, requested, cancellation) {
                Ok(batch) => batch,
                Err(error) => {
                    return typing_copypaste_platform::InjectionOutcome::Failed {
                        submitted_actions,
                        error,
                    };
                }
            };
            if batch.submitted_actions == 0 || batch.submitted_actions > requested {
                return typing_copypaste_platform::InjectionOutcome::Failed {
                    submitted_actions,
                    error: BackendError::InvalidBatch,
                };
            }
            submitted_actions += batch.submitted_actions;
            if batch.finished != (submitted_actions == action_count) {
                return typing_copypaste_platform::InjectionOutcome::Failed {
                    submitted_actions,
                    error: BackendError::InvalidBatch,
                };
            }
            if let Some(interval) = action_interval
                && submitted_actions < action_count
            {
                let deadline = std::time::Instant::now()
                    + interval.saturating_mul(batch.submitted_actions as u32);
                while std::time::Instant::now() < deadline {
                    if cancellation.is_cancelled() {
                        self.cancel_injection(plan);
                        return typing_copypaste_platform::InjectionOutcome::Cancelled {
                            submitted_actions,
                        };
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
        typing_copypaste_platform::InjectionOutcome::Completed { submitted_actions }
    }

    /// Like `inject_prepared`, but off-loaded to a detached worker thread so the
    /// main run-loop (Carbon hotkey handler, event tap) keeps processing events
    /// mid-injection. The outcome is re-delivered to the run loop as
    /// `MacEvent::InjectionFinished`. The caller must have armed the cancellation
    /// observer token beforehand; `CancelInjection` cancels that same token.
    pub fn inject_prepared_async(
        &mut self,
        run_id: u64,
        plan: NativePlan,
        action_count: usize,
        max_batch: usize,
        cancellation: &CancellationToken,
        action_interval: Option<std::time::Duration>,
    ) -> Result<(), BackendError> {
        let Some(atoms) = self
            .plans
            .get(&plan.0)
            .map(|mac_plan| mac_plan.atoms.clone())
        else {
            return Err(BackendError::Unavailable);
        };
        let user_tag = self.user_tag;
        let sender = match HOTKEY_EVENTS
            .get_or_init(|| Mutex::new(None))
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
        {
            Some(sender) => sender,
            _ => return Err(BackendError::Unavailable),
        };
        let token = cancellation.clone();
        std::thread::spawn(move || {
            let mut worker = InjectionWorker::new(atoms, user_tag);
            let outcome = worker.run(action_count, max_batch, &token, action_interval);
            let _ = sender.send(MacEvent::InjectionFinished { run_id, outcome });
        });
        Ok(())
    }
}

/// Self-contained injection state owned by a detached worker. It holds its own
/// CoreGraphics event source (CGEventSourceRef is not shared across threads)
/// so the main run loop is never blocked while typing is in flight.
struct InjectionWorker {
    source: CGEventSourceRef,
    atoms: Vec<MacAtom>,
    user_tag: i64,
    held_keys: Vec<u16>,
}

impl InjectionWorker {
    fn new(atoms: Vec<MacAtom>, user_tag: i64) -> Self {
        let source = unsafe { CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE) };
        Self {
            source,
            atoms,
            user_tag,
            held_keys: Vec::new(),
        }
    }

    fn run(
        &mut self,
        action_count: usize,
        max_batch: usize,
        cancellation: &CancellationToken,
        action_interval: Option<std::time::Duration>,
    ) -> InjectionOutcome {
        if max_batch == 0 {
            return InjectionOutcome::Failed {
                submitted_actions: 0,
                error: BackendError::InvalidBatchSize,
            };
        }
        // Mirror inject_prepared: when post-event access is unavailable, fall
        // back to System Events via one osascript invocation so a missing
        // permission never silently types nothing.
        if !MacBackend::can_post_events() {
            if let Some(interval) = action_interval {
                return self.inject_script_paced(action_count, interval, cancellation);
            }
            return self.inject_script_unthrottled(action_count, cancellation);
        }
        let mut submitted_actions = 0;
        let atoms = self.atoms.clone();
        while submitted_actions < action_count {
            if cancellation.is_cancelled() {
                self.cancel_injection();
                return InjectionOutcome::Cancelled { submitted_actions };
            }
            let start = submitted_actions;
            let end = (start + max_batch).min(action_count);
            for atom in atoms.iter().take(end).skip(start) {
                if cancellation.is_cancelled() {
                    self.cancel_injection();
                    return InjectionOutcome::Cancelled { submitted_actions };
                }
                let result = unsafe { self.emit_atom(atom) };
                if let Err(error) = result {
                    let _ = self.release_held_keys();
                    return InjectionOutcome::Failed {
                        submitted_actions,
                        error,
                    };
                }
                submitted_actions += 1;
            }
            let batch_len = end - start;
            if let Some(interval) = action_interval
                && submitted_actions < action_count
            {
                let deadline =
                    std::time::Instant::now() + interval.saturating_mul(batch_len as u32);
                while std::time::Instant::now() < deadline {
                    if cancellation.is_cancelled() {
                        self.cancel_injection();
                        return InjectionOutcome::Cancelled { submitted_actions };
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
        InjectionOutcome::Completed { submitted_actions }
    }

    unsafe fn emit_atom(&mut self, atom: &MacAtom) -> Result<(), BackendError> {
        match atom {
            MacAtom::Unicode(unicode) => {
                let down = CGEventCreateKeyboardEvent(self.source, 0, true);
                if down.is_null() {
                    return Err(BackendError::SubmissionFailed);
                }
                CGEventKeyboardSetUnicodeString(down, unicode.len(), unicode.as_ptr());
                CGEventSetIntegerValueField(down, K_CG_EVENT_SOURCE_USER_DATA, self.user_tag);
                CGEventPost(K_CG_HID_EVENT_TAP, down);
                CFRelease(down);

                let up = CGEventCreateKeyboardEvent(self.source, 0, false);
                if !up.is_null() {
                    CGEventKeyboardSetUnicodeString(up, unicode.len(), unicode.as_ptr());
                    CGEventSetIntegerValueField(up, K_CG_EVENT_SOURCE_USER_DATA, self.user_tag);
                    CGEventPost(K_CG_HID_EVENT_TAP, up);
                    CFRelease(up);
                }
                Ok(())
            }
            MacAtom::Chord {
                key_code,
                modifiers,
            } => {
                let modifier_codes = modifier_codes(*modifiers);
                for code in modifier_codes.iter().copied() {
                    self.held_keys.push(code);
                    post_key(self.source, code, true, self.user_tag)?;
                }
                self.held_keys.push(*key_code);
                post_key(self.source, *key_code, true, self.user_tag)?;
                post_key(self.source, *key_code, false, self.user_tag)?;
                self.held_keys.retain(|held| held != key_code);
                for code in modifier_codes.iter().rev().copied() {
                    post_key(self.source, code, false, self.user_tag)?;
                    self.held_keys.retain(|held| held != &code);
                }
                Ok(())
            }
        }
    }

    fn cancel_injection(&mut self) {
        let _ = self.release_held_keys();
    }

    fn inject_script_paced(
        &mut self,
        action_count: usize,
        interval: std::time::Duration,
        cancellation: &CancellationToken,
    ) -> InjectionOutcome {
        let atoms = self.atoms.clone();
        let delay = interval.as_secs_f64();
        let mut lines = Vec::with_capacity(2 * atoms.len());
        for (index, atom) in atoms.iter().enumerate() {
            if cancellation.is_cancelled() {
                return InjectionOutcome::Cancelled {
                    submitted_actions: 0,
                };
            }
            if index > 0 {
                lines.push(format!("delay {}", delay));
            }
            match atom {
                MacAtom::Unicode(units) => {
                    let text = String::from_utf16_lossy(units);
                    lines.push(format!("keystroke {}", script_string(&text)));
                }
                MacAtom::Chord {
                    key_code,
                    modifiers,
                } => {
                    let flags = script_flags(*modifiers);
                    if flags.is_empty() {
                        lines.push(format!("key code {}", key_code));
                    } else {
                        lines.push(format!(
                            "key code {} using {{{}}}",
                            key_code,
                            flags.join(", ")
                        ));
                    }
                }
            }
        }
        match run_osascript("tell application \"System Events\"", &lines, "end tell") {
            Ok(()) => InjectionOutcome::Completed {
                submitted_actions: action_count,
            },
            Err(error) => InjectionOutcome::Failed {
                submitted_actions: 0,
                error,
            },
        }
    }

    fn inject_script_unthrottled(
        &mut self,
        action_count: usize,
        cancellation: &CancellationToken,
    ) -> InjectionOutcome {
        let mut lines = Vec::new();
        for atom in self.atoms.iter() {
            if cancellation.is_cancelled() {
                return InjectionOutcome::Cancelled {
                    submitted_actions: 0,
                };
            }
            match atom {
                MacAtom::Unicode(units) => {
                    let text = String::from_utf16_lossy(units);
                    lines.push(format!("keystroke {}", script_string(&text)));
                }
                MacAtom::Chord {
                    key_code,
                    modifiers,
                } => {
                    let flags = script_flags(*modifiers);
                    if flags.is_empty() {
                        lines.push(format!("key code {}", key_code));
                    } else {
                        lines.push(format!(
                            "key code {} using {{{}}}",
                            key_code,
                            flags.join(", ")
                        ));
                    }
                }
            }
        }
        match run_osascript("tell application \"System Events\"", &lines, "end tell") {
            Ok(()) => InjectionOutcome::Completed {
                submitted_actions: action_count,
            },
            Err(error) => InjectionOutcome::Failed {
                submitted_actions: 0,
                error,
            },
        }
    }

    fn release_held_keys(&mut self) -> Result<(), BackendError> {
        let held = std::mem::take(&mut self.held_keys);
        let mut failure = None;
        for key_code in held.into_iter().rev() {
            let result = unsafe { post_key(self.source, key_code, false, self.user_tag) };
            if result.is_err() {
                failure = Some(BackendError::CleanupFailed);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(())
    }
}

impl Drop for InjectionWorker {
    fn drop(&mut self) {
        let _ = self.release_held_keys();
        if !self.source.is_null() {
            unsafe { CFRelease(self.source) };
        }
    }
}

impl Drop for MacBackend {
    fn drop(&mut self) {
        if let Some(hot_key) = self.hot_key.take() {
            unsafe {
                let _ = UnregisterEventHotKey(hot_key);
            }
        }
        if let Some(handler) = self.handler.take() {
            unsafe {
                let _ = RemoveEventHandler(handler);
            }
        }
        let _ = self.release_held_keys();
        if !self.source.is_null() {
            unsafe { CFRelease(self.source) };
        }
        if let Some(source) = self.tap_source.take() {
            unsafe { CFRelease(source) };
        }
        if let Some(tap) = self.tap.take() {
            unsafe { CFRelease(tap) };
        }
        if let Some(slot) = ACTIVE_CANCELLATION.get()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
        if let Some(slot) = HOTKEY_EVENTS.get()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
    }
}

impl PlatformBackend for MacBackend {
    fn id(&self) -> &BackendId {
        &self.id
    }

    fn services(&self) -> BackendServices {
        BackendServices {
            activation: if self.hot_key.is_some() {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "global shortcut is not registered".to_owned(),
                }
            },
            clipboard: BackendReadiness::Ready,
            literal_injection: if self.accessibility_ready {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "Accessibility permission is not granted".to_owned(),
                }
            },
            chord_injection: if self.accessibility_ready {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "Accessibility permission is not granted".to_owned(),
                }
            },
            cancellation_observer: if self.tap.is_some() && !self.observer_lost {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "event-tap observer is not installed".to_owned(),
                }
            },
        }
    }

    fn register_shortcut(&mut self, shortcut: Shortcut) -> Result<(), BackendError> {
        let (key_code, modifiers) = shortcut_parts(shortcut).ok_or(BackendError::Unavailable)?;
        let target = unsafe { GetApplicationEventTarget() };
        self.ensure_hotkey_handler()?;
        let mut hot_key = null_mut();
        let status = unsafe {
            RegisterEventHotKey(
                key_code,
                modifiers,
                EventHotKeyId {
                    signature: u32::from_be_bytes(*b"TCVP"),
                    id: 1,
                },
                target,
                0,
                &mut hot_key,
            )
        };
        if status != NO_ERR {
            return Err(BackendError::Unavailable);
        }
        if let Some(previous) = self.hot_key.replace(hot_key) {
            unsafe {
                let _ = UnregisterEventHotKey(previous);
            }
        }
        TRIGGER_KEYCODE.store(i64::from(key_code), Ordering::Release);
        let mut normalized_modifiers = 0_u64;
        if shortcut.modifiers.shift {
            normalized_modifiers |= 1 << 17;
        }
        if shortcut.modifiers.control {
            normalized_modifiers |= CG_EVENT_FLAG_MASK_CONTROL;
        }
        if shortcut.modifiers.alt {
            normalized_modifiers |= CG_EVENT_FLAG_MASK_ALTERNATE;
        }
        if shortcut.modifiers.meta {
            normalized_modifiers |= 1 << 20;
        }
        TRIGGER_MODIFIERS.store(normalized_modifiers as i64, Ordering::Release);
        Ok(())
    }

    fn read_clipboard(&mut self) -> Result<String, BackendError> {
        unsafe { read_general_pasteboard() }
    }

    fn preflight(&mut self, actions: &[LogicalAction]) -> Result<NativePlan, PreflightFailure> {
        if !self.accessibility_ready {
            return Err(PreflightFailure::PermissionDenied);
        }
        let mut atoms = Vec::with_capacity(actions.len());
        for action in actions {
            match action {
                LogicalAction::TextScalar(scalar) => {
                    let mut units = [0u16; 2];
                    let encoded = scalar.encode_utf16(&mut units);
                    atoms.push(MacAtom::Unicode(encoded.to_vec()));
                }
                LogicalAction::Chord(chord) => {
                    let key_code = key_code(chord.key).ok_or(PreflightFailure::UnsupportedChord)?;
                    atoms.push(MacAtom::Chord {
                        key_code,
                        modifiers: chord.modifiers,
                    });
                }
            }
        }
        let id = self.next_plan;
        self.next_plan = self.next_plan.saturating_add(1);
        self.plans.insert(id, MacPlan { atoms });
        Ok(NativePlan(id))
    }

    fn inject_batch(
        &mut self,
        plan: NativePlan,
        start: usize,
        max_actions: usize,
        cancellation: &CancellationToken,
    ) -> Result<InjectionBatch, BackendError> {
        let atoms = self
            .plans
            .get(&plan.0)
            .ok_or(BackendError::Unavailable)?
            .atoms
            .clone();
        let end = (start + max_actions).min(atoms.len());
        if self.script_mode {
            return self.inject_batch_script(&atoms[start..end], end, atoms.len(), cancellation);
        }
        for atom in atoms.iter().take(end).skip(start) {
            if cancellation.is_cancelled() {
                return Ok(InjectionBatch {
                    submitted_actions: end - start,
                    finished: false,
                });
            }
            let atom = atom.clone();
            unsafe {
                self.emit_atom(&atom)?;
            }
        }
        Ok(InjectionBatch {
            submitted_actions: end - start,
            finished: end == atoms.len(),
        })
    }

    fn cancel_injection(&mut self, _plan: NativePlan) {
        let _ = self.release_held_keys();
    }

    fn release_synthetic_state(&mut self, plan: NativePlan) -> Result<(), BackendError> {
        self.release_held_keys()?;
        self.plans.remove(&plan.0);
        Ok(())
    }
}

impl MacBackend {
    fn inject_script_paced(
        &mut self,
        plan: NativePlan,
        action_count: usize,
        interval: std::time::Duration,
        cancellation: &CancellationToken,
    ) -> typing_copypaste_platform::InjectionOutcome {
        let Some(mac_plan) = self.plans.get(&plan.0) else {
            return typing_copypaste_platform::InjectionOutcome::Failed {
                submitted_actions: 0,
                error: BackendError::Unavailable,
            };
        };
        let atoms = mac_plan.atoms.clone();
        let delay = interval.as_secs_f64();
        let mut lines = Vec::with_capacity(2 * atoms.len());
        for (index, atom) in atoms.iter().enumerate() {
            if index > 0 {
                lines.push(format!("delay {}", delay));
            }
            match atom {
                MacAtom::Unicode(units) => {
                    let text = String::from_utf16_lossy(units);
                    lines.push(format!("keystroke {}", script_string(&text)));
                }
                MacAtom::Chord {
                    key_code,
                    modifiers,
                } => {
                    let flags = script_flags(*modifiers);
                    if flags.is_empty() {
                        lines.push(format!("key code {}", key_code));
                    } else {
                        lines.push(format!(
                            "key code {} using {{{}}}",
                            key_code,
                            flags.join(", ")
                        ));
                    }
                }
            }
        }
        if cancellation.is_cancelled() {
            return typing_copypaste_platform::InjectionOutcome::Cancelled {
                submitted_actions: 0,
            };
        }
        match run_osascript("tell application \"System Events\"", &lines, "end tell") {
            Ok(()) => typing_copypaste_platform::InjectionOutcome::Completed {
                submitted_actions: action_count,
            },
            Err(error) => typing_copypaste_platform::InjectionOutcome::Failed {
                submitted_actions: 0,
                error,
            },
        }
    }

    fn inject_batch_script(
        &mut self,
        atoms: &[MacAtom],
        end: usize,
        total_atoms: usize,
        cancellation: &CancellationToken,
    ) -> Result<InjectionBatch, BackendError> {
        let mut lines = Vec::new();
        for atom in atoms {
            if cancellation.is_cancelled() {
                return Ok(InjectionBatch {
                    submitted_actions: atoms.len(),
                    finished: false,
                });
            }
            match atom {
                MacAtom::Unicode(units) => {
                    let text = String::from_utf16_lossy(units);
                    lines.push(format!("keystroke {}", script_string(&text)));
                }
                MacAtom::Chord {
                    key_code,
                    modifiers,
                } => {
                    let flags = script_flags(*modifiers);
                    if flags.is_empty() {
                        lines.push(format!("key code {}", key_code));
                    } else {
                        lines.push(format!(
                            "key code {} using {{{}}}",
                            key_code,
                            flags.join(", ")
                        ));
                    }
                }
            }
        }
        run_osascript("tell application \"System Events\"", &lines, "end tell")?;
        Ok(InjectionBatch {
            submitted_actions: atoms.len(),
            finished: end == total_atoms,
        })
    }

    unsafe fn emit_atom(&mut self, atom: &MacAtom) -> Result<(), BackendError> {
        match atom {
            MacAtom::Unicode(unicode) => {
                let down = CGEventCreateKeyboardEvent(self.source, 0, true);
                if down.is_null() {
                    return Err(BackendError::SubmissionFailed);
                }
                CGEventKeyboardSetUnicodeString(down, unicode.len(), unicode.as_ptr());
                CGEventSetIntegerValueField(down, K_CG_EVENT_SOURCE_USER_DATA, self.user_tag);
                CGEventPost(K_CG_HID_EVENT_TAP, down);
                CFRelease(down);

                let up = CGEventCreateKeyboardEvent(self.source, 0, false);
                if !up.is_null() {
                    CGEventKeyboardSetUnicodeString(up, unicode.len(), unicode.as_ptr());
                    CGEventSetIntegerValueField(up, K_CG_EVENT_SOURCE_USER_DATA, self.user_tag);
                    CGEventPost(K_CG_HID_EVENT_TAP, up);
                    CFRelease(up);
                }
                Ok(())
            }
            MacAtom::Chord {
                key_code,
                modifiers,
            } => {
                let modifier_codes = modifier_codes(*modifiers);
                for code in modifier_codes.iter().copied() {
                    self.held_keys.push(code);
                    post_key(self.source, code, true, self.user_tag)?;
                }
                self.held_keys.push(*key_code);
                post_key(self.source, *key_code, true, self.user_tag)?;
                post_key(self.source, *key_code, false, self.user_tag)?;
                self.held_keys.retain(|held| held != key_code);
                for code in modifier_codes.iter().rev().copied() {
                    post_key(self.source, code, false, self.user_tag)?;
                    self.held_keys.retain(|held| held != &code);
                }
                Ok(())
            }
        }
    }
}

impl MacBackend {
    fn release_held_keys(&mut self) -> Result<(), BackendError> {
        let held = std::mem::take(&mut self.held_keys);
        let mut failure = None;
        for key_code in held.into_iter().rev() {
            let result = unsafe { post_key(self.source, key_code, false, self.user_tag) };
            if result.is_err() {
                failure = Some(BackendError::CleanupFailed);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(())
    }
}

unsafe fn post_key(
    source: CGEventSourceRef,
    key_code: u16,
    down: bool,
    user_tag: i64,
) -> Result<(), BackendError> {
    let event = CGEventCreateKeyboardEvent(source, key_code, down);
    if event.is_null() {
        return Err(BackendError::SubmissionFailed);
    }
    CGEventSetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA, user_tag);
    CGEventPost(K_CG_HID_EVENT_TAP, event);
    CFRelease(event);
    Ok(())
}

fn modifier_codes(modifiers: Modifiers) -> Vec<u16> {
    let mut result = Vec::with_capacity(4);
    if modifiers.shift {
        result.push(56);
    }
    if modifiers.control {
        result.push(59);
    }
    if modifiers.alt {
        result.push(58);
    }
    if modifiers.meta {
        result.push(55);
    }
    result
}

fn shortcut_parts(shortcut: Shortcut) -> Option<(u32, u32)> {
    let key_code = match shortcut.key {
        ShortcutKey::Character('v') | ShortcutKey::Character('V') => 9,
        ShortcutKey::Logical(key) => u32::from(key_code(key)?),
        ShortcutKey::Character(_) => return None,
    };
    let mut modifiers = 0;
    if shortcut.modifiers.shift {
        modifiers |= SHIFT_KEY;
    }
    if shortcut.modifiers.control {
        modifiers |= CONTROL_KEY;
    }
    if shortcut.modifiers.alt {
        modifiers |= OPTION_KEY;
    }
    if shortcut.modifiers.meta {
        modifiers |= COMMAND_KEY;
    }
    Some((key_code, modifiers))
}

fn key_code(key: LogicalKey) -> Option<u16> {
    Some(match key {
        LogicalKey::Enter => 36,
        LogicalKey::Tab => 48,
        LogicalKey::Space => 49,
        LogicalKey::Backspace => 51,
        LogicalKey::Delete => 117,
        LogicalKey::Escape => 53,
        LogicalKey::Home => 115,
        LogicalKey::End => 119,
        LogicalKey::PageUp => 116,
        LogicalKey::PageDown => 121,
        LogicalKey::ArrowUp => 126,
        LogicalKey::ArrowDown => 125,
        LogicalKey::ArrowLeft => 123,
        LogicalKey::ArrowRight => 124,
        LogicalKey::Function(number) => match number.get() {
            1 => 122,
            2 => 120,
            3 => 99,
            4 => 118,
            5 => 96,
            6 => 97,
            7 => 98,
            8 => 100,
            9 => 101,
            10 => 109,
            11 => 103,
            12 => 111,
            13 => 105,
            14 => 107,
            15 => 113,
            16 => 106,
            17 => 64,
            18 => 79,
            19 => 80,
            20 => 90,
            21 => 88,
            22 => 85,
            23 => 86,
            24 => 110,
            _ => return None,
        },
    })
}

fn script_flags(modifiers: Modifiers) -> Vec<&'static str> {
    let mut flags = Vec::new();
    if modifiers.shift {
        flags.push("shift down");
    }
    if modifiers.control {
        flags.push("control down");
    }
    if modifiers.alt {
        flags.push("option down");
    }
    if modifiers.meta {
        flags.push("command down");
    }
    flags
}

fn script_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn run_osascript(head: &str, lines: &[String], tail: &str) -> Result<(), BackendError> {
    let script = std::iter::once(head)
        .chain(lines.iter().map(String::as_str))
        .chain(std::iter::once(tail))
        .collect::<Vec<_>>()
        .join("\n");
    let output = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(&script)
        .output()
        .map_err(|_| BackendError::SubmissionFailed)?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!("osascript failed: {stderr}");
        // macOS revokes the System Events keystroke grant silently (error
        // 1002). That is a permission problem, not a submission problem, so
        // the runtime can re-prompt instead of treating it as fatal.
        if stderr.contains("1002") || stderr.contains("not allowed to send keystrokes") {
            return Err(BackendError::PermissionRequired);
        }
        Err(BackendError::SubmissionFailed)
    }
}

unsafe fn read_general_pasteboard() -> Result<String, BackendError> {
    type Send0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type Send1 = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
    let send0: Send0 = mem::transmute(objc_msgSend as *const ());
    let send1: Send1 = mem::transmute(objc_msgSend as *const ());
    let pasteboard_class = objc_getClass(CString::new("NSPasteboard").unwrap().as_ptr());
    let general_selector = sel_registerName(CString::new("generalPasteboard").unwrap().as_ptr());
    let pasteboard = send0(pasteboard_class, general_selector);
    if pasteboard.is_null() {
        return Err(BackendError::Unavailable);
    }
    let string_class = objc_getClass(CString::new("NSString").unwrap().as_ptr());
    let make_selector = sel_registerName(CString::new("stringWithUTF8String:").unwrap().as_ptr());
    let type_name = CString::new("public.utf8-plain-text").unwrap();
    let type_object = send1(
        string_class,
        make_selector,
        type_name.as_ptr().cast_mut().cast(),
    );
    let read_selector = sel_registerName(CString::new("stringForType:").unwrap().as_ptr());
    let value = send1(pasteboard, read_selector, type_object);
    if value.is_null() {
        return Err(BackendError::Unavailable);
    }
    let utf8_selector = sel_registerName(CString::new("UTF8String").unwrap().as_ptr());
    let bytes: *const c_char = mem::transmute(send0(value, utf8_selector));
    if bytes.is_null() {
        return Err(BackendError::Unavailable);
    }
    let text = CStr::from_ptr(bytes)
        .to_str()
        .map_err(|_| BackendError::Unavailable)?;
    if text.contains('\0') {
        return Err(BackendError::Unavailable);
    }
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err(BackendError::Unavailable);
    }
    Ok(text.to_owned())
}
