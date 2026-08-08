#![allow(unsafe_code)]
#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    collections::BTreeMap,
    mem::size_of,
    sync::Arc,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use typing_copypaste_platform::{
    BackendError, BackendId, BackendReadiness, BackendServices, CancellationToken, InjectionBatch,
    LogicalAction, LogicalKey, MAX_CLIPBOARD_BYTES, Modifiers, NativePlan, PlatformBackend,
    PreflightFailure, Shortcut,
};
use windows::Win32::{
    Foundation::{HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
    System::{
        DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        },
        LibraryLoader::GetModuleHandleW,
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    },
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, SendInput,
            VIRTUAL_KEY,
        },
        WindowsAndMessaging::{
            CS_HREDRAW, CS_VREDRAW, CallNextHookEx, CreateWindowExW, DefWindowProcW,
            DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
            PostQuitMessage, RegisterClassW, SetWindowsHookExW, TranslateMessage,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
            WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
        },
    },
};

const CF_UNICODETEXT: u32 = 13;
const HOTKEY_ID: i32 = 1;
const EXTRA_TAG: usize = 0x5443_5650;
const TRIGGER_VIRTUAL_KEY: u32 = 0x56;

static WIN_EVENTS: OnceLock<Mutex<Option<Sender<WinEvent>>>> = OnceLock::new();
static WIN_CANCELLATION: OnceLock<Mutex<Option<CancellationToken>>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WinEvent {
    ShortcutPressed,
    TriggerKeyDown,
    ExternalKeyDown,
    ShortcutReleased,
}

#[derive(Clone, Debug)]
enum WinAtom {
    Unicode(Vec<u16>),
    Chord {
        virtual_key: VIRTUAL_KEY,
        modifiers: Modifiers,
        extended: bool,
    },
}

#[derive(Clone, Debug)]
struct WinPlan {
    atoms: Vec<WinAtom>,
}

pub struct WinBackend {
    id: BackendId,
    hwnd: HWND,
    plans: BTreeMap<u64, WinPlan>,
    next_plan: u64,
    events: Receiver<WinEvent>,
    hotkey_registered: bool,
    hook_thread: Option<JoinHandle<()>>,
    hook_stop: Option<Arc<AtomicBool>>,
    shortcut_released: bool,
    held_keys: Vec<(VIRTUAL_KEY, bool)>,
}

impl WinBackend {
    pub fn new() -> Result<Self, BackendError> {
        let instance = unsafe { GetModuleHandleW(None) }.map_err(|_| BackendError::Unavailable)?;
        let class_name = windows::core::w!("TypingCopypasteWindow");
        let class = WNDCLASSW {
            hInstance: HINSTANCE(instance.0),
            lpfnWndProc: Some(window_proc),
            lpszClassName: class_name,
            style: CS_HREDRAW | CS_VREDRAW,
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                class_name,
                windows::core::w!("Typing Copypaste"),
                Default::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        };
        let hwnd = hwnd.map_err(|_| BackendError::Unavailable)?;
        if hwnd.0.is_null() {
            return Err(BackendError::Unavailable);
        }
        let (sender, events) = mpsc::channel();
        if let Ok(mut slot) = WIN_EVENTS.get_or_init(|| Mutex::new(None)).lock() {
            if slot.is_some() {
                return Err(BackendError::Unavailable);
            }
            *slot = Some(sender.clone());
        }
        Ok(Self {
            id: BackendId::new("windows-sendinput"),
            hwnd,
            plans: BTreeMap::new(),
            next_plan: 1,
            events,
            hotkey_registered: false,
            hook_thread: None,
            hook_stop: None,
            shortcut_released: true,
            held_keys: Vec::new(),
        })
    }

    pub fn poll_event(&mut self) -> Option<WinEvent> {
        let event = self.events.try_recv().ok()?;
        match event {
            WinEvent::ShortcutPressed | WinEvent::TriggerKeyDown => {
                self.shortcut_released = false;
            }
            WinEvent::ShortcutReleased => {
                self.shortcut_released = true;
            }
            WinEvent::ExternalKeyDown => {}
        }
        Some(event)
    }

    #[must_use]
    pub fn shortcut_is_released(&self) -> bool {
        self.shortcut_released
    }

    pub fn pump_messages(&self) -> Result<(), BackendError> {
        let mut message = MSG::default();
        loop {
            let result = unsafe { GetMessageW(&mut message, Some(self.hwnd), 0, 0) };
            if result.0 == 0 {
                return Ok(());
            }
            if result.0 == -1 {
                return Err(BackendError::Unavailable);
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if message.message == WM_QUIT {
                return Ok(());
            }
        }
    }

    pub fn poll_messages(&self) -> Result<(), BackendError> {
        let mut message = MSG::default();
        loop {
            let has_message = unsafe {
                windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut message,
                    Some(self.hwnd),
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
            };
            if !has_message.as_bool() {
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    pub fn install_cancellation_observer(&mut self) -> Result<(), BackendError> {
        if self.hook_thread.is_some() {
            return Ok(());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let thread = thread::spawn(move || {
            let hook =
                unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard), None, 0) };
            let Ok(hook) = hook else {
                let _ = ready_sender.send(false);
                return;
            };
            let _ = ready_sender.send(true);
            while !thread_stop.load(Ordering::Acquire) {
                let mut message = MSG::default();
                while unsafe {
                    windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                        &mut message,
                        None,
                        0,
                        0,
                        windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                    )
                }
                .as_bool()
                {
                    unsafe {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                thread::sleep(Duration::from_millis(1));
            }
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        });
        if !ready_receiver
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| BackendError::ObserverLost)?
        {
            stop.store(true, Ordering::Release);
            let _ = thread.join();
            return Err(BackendError::ObserverLost);
        }
        self.hook_stop = Some(stop);
        self.hook_thread = Some(thread);
        Ok(())
    }

    pub fn set_cancellation_token(&mut self, token: Option<CancellationToken>) {
        if let Ok(mut guard) = WIN_CANCELLATION.get_or_init(|| Mutex::new(None)).lock() {
            *guard = token;
        }
    }
}

impl Drop for WinBackend {
    fn drop(&mut self) {
        if self.hotkey_registered {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(
                    Some(self.hwnd),
                    HOTKEY_ID,
                );
            }
        }
        if let Some(stop) = self.hook_stop.take() {
            stop.store(true, Ordering::Release);
        }
        if let Some(thread) = self.hook_thread.take() {
            let _ = thread.join();
        }
        if let Some(slot) = WIN_EVENTS.get()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
        if let Some(slot) = WIN_CANCELLATION.get()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
        let _ = self.release_held_keys();
        unsafe { PostQuitMessage(0) };
    }
}

unsafe extern "system" fn window_proc(
    _hwnd: HWND,
    message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_HOTKEY => {
            send_event(WinEvent::ShortcutPressed);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_KEYUP => LRESULT(0),
        _ => DefWindowProcW(HWND(std::ptr::null_mut()), message, WPARAM(0), LPARAM(0)),
    }
}

impl PlatformBackend for WinBackend {
    fn id(&self) -> &BackendId {
        &self.id
    }

    fn services(&self) -> BackendServices {
        BackendServices {
            activation: if self.hotkey_registered {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "global hotkey is not registered".to_owned(),
                }
            },
            clipboard: BackendReadiness::Ready,
            literal_injection: BackendReadiness::Ready,
            chord_injection: BackendReadiness::Ready,
            cancellation_observer: if self.hook_thread.is_some() {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "low-level keyboard observer is not installed".to_owned(),
                }
            },
        }
    }

    fn register_shortcut(&mut self, shortcut: Shortcut) -> Result<(), BackendError> {
        if shortcut != Shortcut::default_activation() {
            return Err(BackendError::Unavailable);
        }
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(
                Some(self.hwnd),
                HOTKEY_ID,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                0x56,
            )
        }
        .map_err(|_| BackendError::Unavailable)?;
        self.hotkey_registered = true;
        Ok(())
    }

    fn read_clipboard(&mut self) -> Result<String, BackendError> {
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err()
                || OpenClipboard(Some(self.hwnd)).is_err()
            {
                return Err(BackendError::Unavailable);
            }
            let handle = GetClipboardData(CF_UNICODETEXT).map_err(|_| BackendError::Unavailable)?;
            if handle.0.is_null() {
                let _ = CloseClipboard();
                return Err(BackendError::Unavailable);
            }
            let global = HGLOBAL(handle.0);
            let size = GlobalSize(global);
            if size == 0 || !size.is_multiple_of(2) || size > MAX_CLIPBOARD_BYTES {
                let _ = CloseClipboard();
                return Err(BackendError::Unavailable);
            }
            let pointer = GlobalLock(global) as *const u16;
            if pointer.is_null() {
                let _ = CloseClipboard();
                return Err(BackendError::Unavailable);
            }
            let units = size / size_of::<u16>();
            let slice = std::slice::from_raw_parts(pointer, units);
            let terminator = slice
                .iter()
                .position(|unit| *unit == 0)
                .ok_or(BackendError::Unavailable);
            let result = terminator.and_then(|end| {
                if slice[end + 1..].iter().any(|unit| *unit != 0) {
                    return Err(BackendError::Unavailable);
                }
                String::from_utf16(&slice[..end]).map_err(|_| BackendError::Unavailable)
            });
            let _ = GlobalUnlock(global);
            let _ = CloseClipboard();
            result
        }
    }

    fn preflight(&mut self, actions: &[LogicalAction]) -> Result<NativePlan, PreflightFailure> {
        let mut atoms = Vec::with_capacity(actions.len());
        for action in actions {
            match action {
                LogicalAction::TextScalar(scalar) => {
                    let mut buffer = [0u16; 2];
                    atoms.push(WinAtom::Unicode(scalar.encode_utf16(&mut buffer).to_vec()));
                }
                LogicalAction::Chord(chord) => {
                    let (virtual_key, extended) =
                        virtual_key(chord.key).ok_or(PreflightFailure::UnsupportedChord)?;
                    atoms.push(WinAtom::Chord {
                        virtual_key,
                        modifiers: chord.modifiers,
                        extended,
                    });
                }
            }
        }
        let id = self.next_plan;
        self.next_plan = self.next_plan.saturating_add(1);
        self.plans.insert(id, WinPlan { atoms });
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
        for atom in atoms.iter().take(end).skip(start) {
            if cancellation.is_cancelled() {
                return Ok(InjectionBatch {
                    submitted_actions: end - start,
                    finished: false,
                });
            }
            let atom = atom.clone();
            self.send_atom(&atom)?;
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

impl WinBackend {
    fn send_atom(&mut self, atom: &WinAtom) -> Result<(), BackendError> {
        let mut inputs = Vec::new();
        let mut tracked = Vec::new();
        match atom {
            WinAtom::Unicode(units) => {
                for unit in units {
                    inputs.push(key_input(*unit, false, true, false));
                    tracked.push(None);
                    inputs.push(key_input(*unit, true, true, false));
                    tracked.push(None);
                }
            }
            WinAtom::Chord {
                virtual_key,
                modifiers,
                extended,
            } => {
                for (modifier, key) in modifier_inputs(*modifiers, false)
                    .into_iter()
                    .zip(modifier_keys(*modifiers))
                {
                    inputs.push(modifier);
                    tracked.push(Some((key, true)));
                }
                inputs.push(virtual_key_input(*virtual_key, false, *extended));
                tracked.push(Some((*virtual_key, true)));
                inputs.push(virtual_key_input(*virtual_key, true, *extended));
                tracked.push(Some((*virtual_key, false)));
                for (modifier, key) in modifier_inputs(*modifiers, true)
                    .into_iter()
                    .zip(modifier_keys(*modifiers).into_iter().rev())
                {
                    inputs.push(modifier);
                    tracked.push(Some((key, false)));
                }
            }
        }
        let inserted = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) } as usize;
        for entry in tracked.into_iter().take(inserted).flatten() {
            if entry.1 {
                if !self.held_keys.contains(&entry) {
                    self.held_keys.push(entry);
                }
            } else {
                self.held_keys.retain(|held| held != &entry);
            }
        }
        if inserted != inputs.len() {
            return Err(BackendError::SubmissionFailed);
        }
        Ok(())
    }

    fn release_held_keys(&mut self) -> Result<(), BackendError> {
        let held = std::mem::take(&mut self.held_keys);
        for (key, _) in held.into_iter().rev() {
            let input = virtual_key_input(key, true, false);
            let inserted = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
            if inserted != 1 {
                return Err(BackendError::CleanupFailed);
            }
        }
        Ok(())
    }
}

fn modifier_keys(modifiers: Modifiers) -> Vec<VIRTUAL_KEY> {
    let mut keys = Vec::new();
    if modifiers.shift {
        keys.push(VIRTUAL_KEY(0x10));
    }
    if modifiers.control {
        keys.push(VIRTUAL_KEY(0x11));
    }
    if modifiers.alt {
        keys.push(VIRTUAL_KEY(0x12));
    }
    if modifiers.meta {
        keys.push(VIRTUAL_KEY(0x5B));
    }
    keys
}

fn send_event(event: WinEvent) {
    if let Some(sender) = WIN_EVENTS
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
    {
        let _ = sender.send(event);
    }
}

unsafe extern "system" fn low_level_keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let event = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if event.flags.0 & LLKHF_INJECTED.0 == 0 {
            match wparam.0 as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    if let Some(token) = WIN_CANCELLATION
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .ok()
                        .and_then(|guard| guard.clone())
                    {
                        token.cancel();
                    }
                    if event.vkCode == TRIGGER_VIRTUAL_KEY {
                        send_event(WinEvent::TriggerKeyDown);
                    } else {
                        send_event(WinEvent::ExternalKeyDown);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP if event.vkCode == TRIGGER_VIRTUAL_KEY => {
                    send_event(WinEvent::ShortcutReleased);
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn key_input(value: u16, key_up: bool, unicode: bool, extended: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags.0 |= KEYEVENTF_KEYUP.0;
    }
    if unicode {
        flags.0 |= KEYEVENTF_UNICODE.0;
    }
    if extended {
        flags.0 |= KEYEVENTF_EXTENDEDKEY.0;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: value,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: EXTRA_TAG,
            },
        },
    }
}

fn virtual_key_input(key: VIRTUAL_KEY, key_up: bool, extended: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags.0 |= KEYEVENTF_KEYUP.0;
    }
    if extended {
        flags.0 |= KEYEVENTF_EXTENDEDKEY.0;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: EXTRA_TAG,
            },
        },
    }
}

fn modifier_inputs(modifiers: Modifiers, key_up: bool) -> Vec<INPUT> {
    let mut inputs = Vec::new();
    for (key, extended, enabled) in [
        (0x10, false, modifiers.shift),
        (0x11, false, modifiers.control),
        (0x12, false, modifiers.alt),
        (0x5B, true, modifiers.meta),
    ] {
        if enabled {
            inputs.push(key_input(key, key_up, false, extended));
        }
    }
    if key_up {
        inputs.reverse();
    }
    inputs
}

fn virtual_key(key: LogicalKey) -> Option<(VIRTUAL_KEY, bool)> {
    Some(match key {
        LogicalKey::Enter => (VIRTUAL_KEY(0x0D), false),
        LogicalKey::Tab => (VIRTUAL_KEY(0x09), false),
        LogicalKey::Space => (VIRTUAL_KEY(0x20), false),
        LogicalKey::Backspace => (VIRTUAL_KEY(0x08), false),
        LogicalKey::Delete => (VIRTUAL_KEY(0x2E), true),
        LogicalKey::Escape => (VIRTUAL_KEY(0x1B), false),
        LogicalKey::Home => (VIRTUAL_KEY(0x24), true),
        LogicalKey::End => (VIRTUAL_KEY(0x23), true),
        LogicalKey::PageUp => (VIRTUAL_KEY(0x21), true),
        LogicalKey::PageDown => (VIRTUAL_KEY(0x22), true),
        LogicalKey::ArrowUp => (VIRTUAL_KEY(0x26), true),
        LogicalKey::ArrowDown => (VIRTUAL_KEY(0x28), true),
        LogicalKey::ArrowLeft => (VIRTUAL_KEY(0x25), true),
        LogicalKey::ArrowRight => (VIRTUAL_KEY(0x27), true),
        LogicalKey::Function(number) => (VIRTUAL_KEY(0x70 + number.get() - 1), false),
    })
}
