#![allow(unsafe_code)]

use std::{
    collections::BTreeMap,
    env,
    sync::mpsc::{self, Receiver, Sender},
};

use typing_copypaste_platform::{
    BackendError, BackendId, BackendReadiness, BackendServices, CancellationToken, InjectionBatch,
    KeyChord, LogicalAction, LogicalKey, MAX_CLIPBOARD_BYTES, Modifiers, NativePlan,
    PlatformBackend, PreflightFailure, Shortcut, ShortcutKey,
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xinput::ConnectionExt as XInputConnectionExt,
        xproto::{
            Atom, AtomEnum, ConnectionExt, CreateWindowAux, EventMask, GrabMode, ModMask, Window,
            WindowClass,
        },
        xtest::ConnectionExt as XTestConnectionExt,
    },
    rust_connection::RustConnection,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinuxEvent {
    ActivationObserved,
    ExternalKeyDown,
    TriggerReleased,
    BackendLost,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaylandCapabilities {
    pub global_shortcuts: BackendReadiness,
    pub clipboard: BackendReadiness,
    pub remote_desktop_input: BackendReadiness,
    pub direct_data_control: BackendReadiness,
    pub helper_observer: BackendReadiness,
}

impl WaylandCapabilities {
    #[must_use]
    pub fn probe() -> Self {
        let wayland = env::var_os("WAYLAND_DISPLAY").is_some();
        if !wayland {
            return Self {
                global_shortcuts: BackendReadiness::Unavailable {
                    reason: "WAYLAND_DISPLAY is not set".to_owned(),
                },
                clipboard: BackendReadiness::Unavailable {
                    reason: "not a Wayland session".to_owned(),
                },
                remote_desktop_input: BackendReadiness::Unavailable {
                    reason: "not a Wayland session".to_owned(),
                },
                direct_data_control: BackendReadiness::Unavailable {
                    reason: "not a Wayland session".to_owned(),
                },
                helper_observer: BackendReadiness::Unavailable {
                    reason: "not a Wayland session".to_owned(),
                },
            };
        }

        Self {
            global_shortcuts: BackendReadiness::Unavailable {
                reason: "Global Shortcuts portal probe is not yet connected".to_owned(),
            },
            clipboard: BackendReadiness::Unavailable {
                reason: "Clipboard portal/data-control probe is not yet connected".to_owned(),
            },
            remote_desktop_input: BackendReadiness::Unavailable {
                reason: "Remote Desktop/libei probe is not yet connected".to_owned(),
            },
            direct_data_control: BackendReadiness::Unavailable {
                reason: "compositor protocol probe is not yet connected".to_owned(),
            },
            helper_observer: BackendReadiness::Unavailable {
                reason: "restricted helper is not installed or authorized".to_owned(),
            },
        }
    }
}

#[derive(Debug)]
pub struct LinuxSession {
    connection: RustConnection,
    root: Window,
    requestor: Window,
    clipboard: Atom,
    utf8_string: Atom,
    property: Atom,
    incr: Atom,
    min_keycode: u8,
    max_keycode: u8,
    shortcut_keycode: Option<u8>,
    raw_observer_ready: bool,
    xtest_ready: bool,
}

impl LinuxSession {
    pub fn connect_x11() -> Result<Self, BackendError> {
        if env::var_os("WAYLAND_DISPLAY").is_some() && env::var_os("DISPLAY").is_none() {
            return Err(BackendError::Unavailable);
        }
        let (connection, screen) = x11rb::connect(None).map_err(|_| BackendError::Unavailable)?;
        let setup = connection.setup();
        let root = setup
            .roots
            .get(screen)
            .ok_or(BackendError::Unavailable)?
            .root;
        let requestor = connection
            .generate_id()
            .map_err(|_| BackendError::Unavailable)?;
        connection
            .create_window(
                0,
                requestor,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .map_err(|_| BackendError::Unavailable)?;
        let intern = |name: &[u8]| -> Result<Atom, BackendError> {
            Ok(connection
                .intern_atom(false, name)
                .map_err(|_| BackendError::Unavailable)?
                .reply()
                .map_err(|_| BackendError::Unavailable)?
                .atom)
        };
        let clipboard = intern(b"CLIPBOARD")?;
        let utf8_string = intern(b"UTF8_STRING")?;
        let property = intern(b"TYPING_COPYPASTE_SELECTION")?;
        let incr = intern(b"INCR")?;
        let min_keycode = setup.min_keycode;
        let max_keycode = setup.max_keycode;
        let xtest_ready = connection
            .xtest_get_version(2, 2)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.major_version >= 2);
        Ok(Self {
            connection,
            root,
            requestor,
            clipboard,
            utf8_string,
            property,
            incr,
            min_keycode,
            max_keycode,
            shortcut_keycode: None,
            raw_observer_ready: false,
            xtest_ready,
        })
    }

    fn keycode_for_keysym(&self, keysym: u32) -> Result<u8, PreflightFailure> {
        let count = self
            .max_keycode
            .saturating_sub(self.min_keycode)
            .saturating_add(1);
        let reply = self
            .connection
            .get_keyboard_mapping(self.min_keycode, count)
            .map_err(|_| PreflightFailure::KeymapUnavailable)
            .and_then(|cookie| {
                cookie
                    .reply()
                    .map_err(|_| PreflightFailure::KeymapUnavailable)
            })?;
        let per_keycode = usize::from(reply.keysyms_per_keycode);
        for (index, keysyms) in reply.keysyms.chunks(per_keycode).enumerate() {
            if keysyms.contains(&keysym) {
                return Ok(self.min_keycode.saturating_add(index as u8));
            }
        }
        Err(PreflightFailure::UnsupportedText)
    }

    fn grab_shortcut(&mut self, shortcut: Shortcut) -> Result<(), BackendError> {
        let (key, modifiers) = shortcut_parts(shortcut).ok_or(BackendError::Unavailable)?;
        let keycode = self
            .keycode_for_keysym(key)
            .map_err(|_| BackendError::Unavailable)?;
        self.shortcut_keycode = Some(keycode);
        self.connection
            .grab_key(
                false,
                self.root,
                modifiers,
                keycode,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .map_err(|_| BackendError::Unavailable)?
            .check()
            .map_err(|_| BackendError::Unavailable)?;
        self.connection
            .flush()
            .map_err(|_| BackendError::Unavailable)
    }

    fn install_raw_observer(&mut self) -> Result<(), BackendError> {
        let version = self
            .connection
            .xinput_xi_query_version(2, 1)
            .map_err(|_| BackendError::Unavailable)?
            .reply()
            .map_err(|_| BackendError::Unavailable)?;
        if version.major_version < 2 || version.minor_version < 1 {
            return Err(BackendError::Unavailable);
        }
        self.connection
            .xinput_xi_select_events(
                self.root,
                &[x11rb::protocol::xinput::EventMask {
                    deviceid: x11rb::protocol::xinput::Device::ALL.into(),
                    mask: vec![
                        x11rb::protocol::xinput::XIEventMask::RAW_KEY_PRESS,
                        x11rb::protocol::xinput::XIEventMask::RAW_KEY_RELEASE,
                    ],
                }],
            )
            .map_err(|_| BackendError::Unavailable)?
            .check()
            .map_err(|_| BackendError::Unavailable)?;
        self.connection
            .flush()
            .map_err(|_| BackendError::Unavailable)?;
        self.raw_observer_ready = true;
        Ok(())
    }

    fn read_clipboard(&self) -> Result<String, BackendError> {
        self.connection
            .convert_selection(
                self.requestor,
                self.clipboard,
                self.utf8_string,
                self.property,
                0_u32,
            )
            .map_err(|_| BackendError::Unavailable)?
            .check()
            .map_err(|_| BackendError::Unavailable)?;
        self.connection
            .flush()
            .map_err(|_| BackendError::Unavailable)?;
        loop {
            let event = self
                .connection
                .wait_for_event()
                .map_err(|_| BackendError::Unavailable)?;
            let Event::SelectionNotify(event) = event else {
                continue;
            };
            if event.requestor != self.requestor || event.property != self.property {
                continue;
            }
            let reply = self
                .connection
                .get_property(
                    false,
                    self.requestor,
                    self.property,
                    AtomEnum::ANY,
                    0,
                    (MAX_CLIPBOARD_BYTES / 4) as u32,
                )
                .map_err(|_| BackendError::Unavailable)?
                .reply()
                .map_err(|_| BackendError::Unavailable)?;
            if reply.type_ == self.incr {
                self.connection
                    .delete_property(self.requestor, self.property)
                    .map_err(|_| BackendError::Unavailable)?
                    .check()
                    .map_err(|_| BackendError::Unavailable)?;
                self.connection
                    .flush()
                    .map_err(|_| BackendError::Unavailable)?;
                let mut value = Vec::new();
                loop {
                    let event = self
                        .connection
                        .wait_for_event()
                        .map_err(|_| BackendError::Unavailable)?;
                    let Event::PropertyNotify(event) = event else {
                        continue;
                    };
                    if event.window != self.requestor
                        || event.atom != self.property
                        || event.state != x11rb::protocol::xproto::Property::NEW_VALUE
                    {
                        continue;
                    }
                    let chunk = self
                        .connection
                        .get_property(
                            true,
                            self.requestor,
                            self.property,
                            AtomEnum::ANY,
                            0,
                            (MAX_CLIPBOARD_BYTES / 4) as u32,
                        )
                        .map_err(|_| BackendError::Unavailable)?
                        .reply()
                        .map_err(|_| BackendError::Unavailable)?;
                    if chunk.value.is_empty() {
                        return String::from_utf8(value).map_err(|_| BackendError::Unavailable);
                    }
                    if chunk.type_ != self.utf8_string
                        || chunk.format != 8
                        || value.len().saturating_add(chunk.value.len()) > MAX_CLIPBOARD_BYTES
                    {
                        return Err(BackendError::Unavailable);
                    }
                    value.extend_from_slice(&chunk.value);
                }
            }
            if reply.format != 8 || reply.bytes_after != 0 || reply.type_ != self.utf8_string {
                return Err(BackendError::Unavailable);
            }
            if reply.value.len() > MAX_CLIPBOARD_BYTES {
                return Err(BackendError::Unavailable);
            }
            return String::from_utf8(reply.value).map_err(|_| BackendError::Unavailable);
        }
    }
}

fn shortcut_parts(shortcut: Shortcut) -> Option<(u32, ModMask)> {
    let key = match shortcut.key {
        ShortcutKey::Character('v') | ShortcutKey::Character('V') => u32::from(b'v'),
        ShortcutKey::Logical(LogicalKey::Enter) => 0xff0d,
        _ => return None,
    };
    let mut modifiers = ModMask::from(0_u8);
    if shortcut.modifiers.control {
        modifiers |= ModMask::CONTROL;
    }
    if shortcut.modifiers.alt {
        modifiers |= ModMask::M1;
    }
    if shortcut.modifiers.shift {
        modifiers |= ModMask::SHIFT;
    }
    if shortcut.modifiers.meta {
        modifiers |= ModMask::M4;
    }
    Some((key, modifiers))
}

fn action_keysym(scalar: char) -> Option<u32> {
    if scalar.is_ascii() && !scalar.is_ascii_control() {
        Some(u32::from(scalar.to_ascii_lowercase() as u8))
    } else if scalar == '\n' {
        Some(0xff0d)
    } else if scalar as u32 >= 0xa0 {
        Some(0x0100_0000 | u32::from(scalar))
    } else {
        None
    }
}

fn logical_keysym(key: LogicalKey) -> Option<u32> {
    Some(match key {
        LogicalKey::Enter => 0xff0d,
        LogicalKey::Tab => 0xff09,
        LogicalKey::Space => 0x20,
        LogicalKey::Backspace => 0xff08,
        LogicalKey::Delete => 0xffff,
        LogicalKey::Escape => 0xff1b,
        LogicalKey::Home => 0xff50,
        LogicalKey::End => 0xff57,
        LogicalKey::PageUp => 0xff55,
        LogicalKey::PageDown => 0xff56,
        LogicalKey::ArrowUp => 0xff52,
        LogicalKey::ArrowDown => 0xff54,
        LogicalKey::ArrowLeft => 0xff51,
        LogicalKey::ArrowRight => 0xff53,
        LogicalKey::Function(number) => 0xffbe + u32::from(number.get()) - 1,
    })
}

#[derive(Clone, Debug)]
struct LinuxAtom {
    keycode: u8,
    modifiers: Vec<u8>,
}

#[derive(Clone, Debug)]
struct LinuxPlan {
    atoms: Vec<LinuxAtom>,
}

pub struct LinuxBackend {
    id: BackendId,
    x11: Option<LinuxSession>,
    plans: BTreeMap<u64, LinuxPlan>,
    next_plan: u64,
    events: Receiver<LinuxEvent>,
    sender: Sender<LinuxEvent>,
    shortcut_ready: bool,
    cancellation: Option<CancellationToken>,
    shortcut_released: bool,
}

impl LinuxBackend {
    pub fn new() -> Result<Self, BackendError> {
        let (sender, events) = mpsc::channel();
        Ok(Self {
            id: BackendId::new("linux-capability-router"),
            x11: LinuxSession::connect_x11().ok(),
            plans: BTreeMap::new(),
            next_plan: 1,
            events,
            sender,
            shortcut_ready: false,
            cancellation: None,
            shortcut_released: true,
        })
    }

    pub fn wayland_capabilities(&self) -> WaylandCapabilities {
        WaylandCapabilities::probe()
    }

    pub fn poll_event(&self) -> Option<LinuxEvent> {
        self.events.try_recv().ok()
    }

    pub fn set_cancellation_token(&mut self, token: Option<CancellationToken>) {
        self.cancellation = token;
    }

    #[must_use]
    pub fn shortcut_is_released(&self) -> bool {
        self.shortcut_released
    }

    pub fn poll_x11_events(&mut self) -> Result<(), BackendError> {
        let Some(session) = &self.x11 else {
            return Err(BackendError::Unavailable);
        };
        while let Some(event) = session
            .connection
            .poll_for_event()
            .map_err(|_| BackendError::Unavailable)?
        {
            match event {
                Event::KeyPress(event) if event.detail != 0 => {
                    if session.shortcut_keycode == Some(event.detail) {
                        self.shortcut_released = false;
                        let _ = self.sender.send(LinuxEvent::ActivationObserved);
                    } else {
                        if let Some(token) = &self.cancellation {
                            token.cancel();
                        }
                        let _ = self.sender.send(LinuxEvent::ExternalKeyDown);
                    }
                }
                Event::KeyRelease(event) if session.shortcut_keycode == Some(event.detail) => {
                    self.shortcut_released = true;
                    let _ = self.sender.send(LinuxEvent::TriggerReleased);
                }
                Event::XinputRawKeyPress(event) => {
                    if session.shortcut_keycode != Some(event.detail as u8) {
                        if let Some(token) = &self.cancellation {
                            token.cancel();
                        }
                        let _ = self.sender.send(LinuxEvent::ExternalKeyDown);
                    }
                }
                Event::XinputRawKeyRelease(_) => {}
                _ => {}
            }
        }
        Ok(())
    }
}

impl PlatformBackend for LinuxBackend {
    fn id(&self) -> &BackendId {
        &self.id
    }

    fn services(&self) -> BackendServices {
        BackendServices {
            activation: if self.shortcut_ready {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "X11 shortcut is not registered".to_owned(),
                }
            },
            clipboard: if self.x11.is_some() {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "no X11 session and no authorized Wayland clipboard source".to_owned(),
                }
            },
            literal_injection: if self.x11.as_ref().is_some_and(|session| session.xtest_ready) {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "no authorized exact text injection source".to_owned(),
                }
            },
            chord_injection: if self.x11.as_ref().is_some_and(|session| session.xtest_ready) {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "no authorized chord injection source".to_owned(),
                }
            },
            cancellation_observer: if self
                .x11
                .as_ref()
                .is_some_and(|session| session.raw_observer_ready)
            {
                BackendReadiness::Ready
            } else {
                BackendReadiness::Unavailable {
                    reason: "XInput2 raw observer is not installed".to_owned(),
                }
            },
        }
    }

    fn register_shortcut(&mut self, shortcut: Shortcut) -> Result<(), BackendError> {
        let Some(session) = &mut self.x11 else {
            return Err(BackendError::Unavailable);
        };
        session.grab_shortcut(shortcut)?;
        session.install_raw_observer()?;
        self.shortcut_ready = true;
        Ok(())
    }

    fn read_clipboard(&mut self) -> Result<String, BackendError> {
        self.x11
            .as_ref()
            .ok_or(BackendError::Unavailable)?
            .read_clipboard()
    }

    fn preflight(&mut self, actions: &[LogicalAction]) -> Result<NativePlan, PreflightFailure> {
        let session = self
            .x11
            .as_ref()
            .ok_or(PreflightFailure::PermissionDenied)?;
        let mut atoms = Vec::with_capacity(actions.len());
        for action in actions {
            let (keysym, modifiers) = match action {
                LogicalAction::TextScalar(scalar) => (
                    action_keysym(*scalar).ok_or(PreflightFailure::UnsupportedText)?,
                    Modifiers {
                        shift: scalar.is_ascii_uppercase(),
                        ..Modifiers::default()
                    },
                ),
                LogicalAction::Chord(KeyChord { modifiers, key }) => (
                    logical_keysym(*key).ok_or(PreflightFailure::UnsupportedChord)?,
                    *modifiers,
                ),
            };
            let keycode = session.keycode_for_keysym(keysym)?;
            let mut modifier_codes = Vec::new();
            for (enabled, keysym) in [
                (modifiers.shift, 0xffe1),
                (modifiers.control, 0xffe3),
                (modifiers.alt, 0xffe9),
                (modifiers.meta, 0xffeb),
            ] {
                if enabled {
                    modifier_codes.push(session.keycode_for_keysym(keysym)?);
                }
            }
            atoms.push(LinuxAtom {
                keycode,
                modifiers: modifier_codes,
            });
        }
        let id = self.next_plan;
        self.next_plan = self.next_plan.saturating_add(1);
        self.plans.insert(id, LinuxPlan { atoms });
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
        if cancellation.is_cancelled() {
            return Ok(InjectionBatch {
                submitted_actions: 0,
                finished: false,
            });
        }
        let session = self.x11.as_ref().ok_or(BackendError::Unavailable)?;
        let end = (start + max_actions).min(atoms.len());
        for atom in atoms.iter().take(end).skip(start) {
            for modifier in &atom.modifiers {
                session
                    .connection
                    .xtest_fake_input(2, *modifier, 0, session.root, 0, 0, 0)
                    .map_err(|_| BackendError::SubmissionFailed)?;
            }
            session
                .connection
                .xtest_fake_input(2, atom.keycode, 0, session.root, 0, 0, 0)
                .map_err(|_| BackendError::SubmissionFailed)?;
            session
                .connection
                .xtest_fake_input(3, atom.keycode, 0, session.root, 0, 0, 0)
                .map_err(|_| BackendError::SubmissionFailed)?;
            for modifier in atom.modifiers.iter().rev() {
                session
                    .connection
                    .xtest_fake_input(3, *modifier, 0, session.root, 0, 0, 0)
                    .map_err(|_| BackendError::SubmissionFailed)?;
            }
        }
        session
            .connection
            .flush()
            .map_err(|_| BackendError::SubmissionFailed)?;
        Ok(InjectionBatch {
            submitted_actions: end - start,
            finished: end == atoms.len(),
        })
    }

    fn cancel_injection(&mut self, _plan: NativePlan) {}

    fn release_synthetic_state(&mut self, plan: NativePlan) -> Result<(), BackendError> {
        self.plans.remove(&plan.0);
        Ok(())
    }
}
