#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
#![cfg_attr(target_os = "linux", allow(unsafe_code))]

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        env,
        ffi::CStr,
        fs::{self, Permissions},
        io::{self, Read, Write},
        mem,
        os::fd::AsRawFd,
        os::unix::net::{UnixListener, UnixStream},
        path::PathBuf,
    };

    use typing_copypaste_linux_helper_protocol::{
        KeyAction, MAX_PAYLOAD_BYTES, Message, ProtocolError, ProtocolMachine, decode_frame,
    };

    const DEFAULT_SOCKET: &str = "/run/typing-copypaste/helper.sock";
    const EV_KEY: u16 = 1;
    const EV_SYN: u16 = 0;
    const SYN_REPORT: u16 = 0;
    const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
    const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
    const UI_DEV_CREATE: libc::c_ulong = 0x5501;
    const UI_DEV_DESTROY: libc::c_ulong = 0x5502;

    #[repr(C)]
    struct InputEvent {
        time: libc::timeval,
        event_type: u16,
        code: u16,
        value: i32,
    }

    #[repr(C)]
    struct InputId {
        bustype: u16,
        vendor: u16,
        product: u16,
        version: u16,
    }

    #[repr(C)]
    struct UinputUserDev {
        name: [u8; 80],
        id: InputId,
        ff_effects_max: u32,
        absmax: [i32; 64],
        absmin: [i32; 64],
        absfuzz: [i32; 64],
        absflat: [i32; 64],
    }

    struct UinputKeyboard {
        file: fs::File,
    }

    impl UinputKeyboard {
        fn create() -> io::Result<Self> {
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/uinput")?;
            let fd = file.as_raw_fd();
            ioctl(fd, UI_SET_EVBIT, libc::c_ulong::from(EV_KEY))?;
            ioctl(fd, UI_SET_EVBIT, libc::c_ulong::from(EV_SYN))?;
            for keycode in 0..=767_u16 {
                ioctl(fd, UI_SET_KEYBIT, libc::c_ulong::from(keycode))?;
            }
            let mut device = UinputUserDev {
                name: [0; 80],
                id: InputId {
                    bustype: 0x03,
                    vendor: 0x5443,
                    product: 0x0001,
                    version: 1,
                },
                ff_effects_max: 0,
                absmax: [0; 64],
                absmin: [0; 64],
                absfuzz: [0; 64],
                absflat: [0; 64],
            };
            let name = b"Typing Copypaste Virtual Keyboard";
            device.name[..name.len()].copy_from_slice(name);
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    (&device as *const UinputUserDev).cast::<u8>(),
                    mem::size_of::<UinputUserDev>(),
                )
            };
            file.write_all(bytes)?;
            ioctl(fd, UI_DEV_CREATE, 0)?;
            Ok(Self { file })
        }

        fn submit(&mut self, actions: &[KeyAction]) -> io::Result<()> {
            for action in actions {
                let event = InputEvent {
                    time: libc::timeval {
                        tv_sec: 0,
                        tv_usec: 0,
                    },
                    event_type: EV_KEY,
                    code: action.keycode,
                    value: i32::from(action.down),
                };
                write_event(&mut self.file, &event)?;
            }
            write_event(
                &mut self.file,
                &InputEvent {
                    time: libc::timeval {
                        tv_sec: 0,
                        tv_usec: 0,
                    },
                    event_type: EV_SYN,
                    code: SYN_REPORT,
                    value: 0,
                },
            )
        }
    }

    impl Drop for UinputKeyboard {
        fn drop(&mut self) {
            unsafe {
                let _ = libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY, 0);
            }
        }
    }

    fn ioctl(
        fd: std::os::fd::RawFd,
        request: libc::c_ulong,
        argument: libc::c_ulong,
    ) -> io::Result<()> {
        let result = unsafe { libc::ioctl(fd, request, argument) };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn write_event(file: &mut fs::File, event: &InputEvent) -> io::Result<()> {
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (event as *const InputEvent).cast::<u8>(),
                mem::size_of::<InputEvent>(),
            )
        };
        file.write_all(bytes)
    }

    pub fn run() -> io::Result<()> {
        let socket = env::var_os("TYPING_COPYPASTE_HELPER_SOCKET")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET));
        if let Some(parent) = socket.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket)?;
        fs::set_permissions(&socket, Permissions::from_mode(0o660))?;
        for stream in listener.incoming() {
            let stream = stream?;
            if let Some(session) = authorized_peer(&stream)? {
                let _ = serve_client(stream, session);
            }
        }
        Ok(())
    }

    #[link(name = "systemd")]
    unsafe extern "C" {
        fn sd_pid_get_session(pid: libc::pid_t, session: *mut *mut libc::c_char) -> libc::c_int;
        fn sd_session_get_uid(session: *const libc::c_char, uid: *mut libc::uid_t) -> libc::c_int;
        fn sd_session_get_type(
            session: *const libc::c_char,
            value: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn sd_session_get_class(
            session: *const libc::c_char,
            value: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn sd_session_get_seat(
            session: *const libc::c_char,
            value: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn sd_session_is_active(
            session: *const libc::c_char,
            active: *mut libc::c_int,
        ) -> libc::c_int;
        fn sd_session_get_locked_hint(
            session: *const libc::c_char,
            locked: *mut libc::c_int,
        ) -> libc::c_int;
    }

    fn authorized_peer(
        stream: &UnixStream,
    ) -> io::Result<Option<typing_copypaste_linux_helper_protocol::SessionId>> {
        let credentials = peer_credentials(stream)?;
        let current_uid = unsafe { libc::geteuid() };
        if credentials.uid != current_uid {
            return Ok(None);
        }
        let mut session = std::ptr::null_mut();
        let result = unsafe { sd_pid_get_session(credentials.pid, &mut session) };
        if result < 0 || session.is_null() {
            return Ok(None);
        }
        let session_id = unsafe { CStr::from_ptr(session) }
            .to_string_lossy()
            .into_owned();
        let mut uid = 0;
        let mut active = 0;
        let mut locked = 1;
        let mut type_ptr = std::ptr::null_mut();
        let mut class_ptr = std::ptr::null_mut();
        let mut seat_ptr = std::ptr::null_mut();
        let valid = unsafe {
            sd_session_get_uid(session, &mut uid) >= 0
                && sd_session_is_active(session, &mut active) >= 0
                && sd_session_get_locked_hint(session, &mut locked) >= 0
                && sd_session_get_type(session, &mut type_ptr) >= 0
                && sd_session_get_class(session, &mut class_ptr) >= 0
                && sd_session_get_seat(session, &mut seat_ptr) >= 0
        };
        let session_type = if !type_ptr.is_null() {
            unsafe { CStr::from_ptr(type_ptr) }.to_bytes()
        } else {
            &[]
        };
        let session_class = if !class_ptr.is_null() {
            unsafe { CStr::from_ptr(class_ptr) }.to_bytes()
        } else {
            &[]
        };
        let has_seat = !seat_ptr.is_null();
        if !type_ptr.is_null() {
            unsafe { libc::free(type_ptr.cast()) };
        }
        if !class_ptr.is_null() {
            unsafe { libc::free(class_ptr.cast()) };
        }
        if !seat_ptr.is_null() {
            unsafe { libc::free(seat_ptr.cast()) };
        }
        unsafe { libc::free(session.cast()) };
        if !valid
            || uid != credentials.uid
            || active != 1
            || locked != 0
            || session_type != b"wayland" && session_type != b"x11"
            || session_class != b"user"
            || !has_seat
        {
            return Ok(None);
        }
        let session_id = session_id
            .bytes()
            .fold(14695981039346656037_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
            });
        Ok(Some(typing_copypaste_linux_helper_protocol::SessionId(
            session_id,
        )))
    }

    fn peer_credentials(stream: &UnixStream) -> io::Result<libc::ucred> {
        let fd = stream.as_raw_fd();
        let mut credentials = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut length,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(credentials)
    }

    fn serve_client(
        mut stream: UnixStream,
        peer_session: typing_copypaste_linux_helper_protocol::SessionId,
    ) -> io::Result<()> {
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        let mut protocol = ProtocolMachine::default();
        let mut keyboard = None;
        loop {
            let Some(frame) = read_frame(&mut stream)? else {
                protocol.disconnect();
                return Ok(());
            };
            let message = match decode_frame(&frame) {
                Ok(message) => message,
                Err(_) => return Ok(()),
            };
            let actions = match &message {
                Message::Chunk { actions, .. } => Some(actions.as_slice()),
                _ => None,
            };
            let is_hello = matches!(message, Message::Hello { .. });
            let result = protocol.apply(message.clone());
            if result.is_err() {
                return Ok(());
            }
            if is_hello {
                protocol.bind_peer_session(peer_session).map_err(|_| {
                    io::Error::new(io::ErrorKind::PermissionDenied, "session binding failed")
                })?;
            }
            if let Some(actions) = actions {
                if keyboard.is_none() {
                    keyboard = Some(UinputKeyboard::create()?);
                }
                if let Some(device) = keyboard.as_mut() {
                    device.submit(actions)?;
                }
                let _ = stream.flush();
            }
        }
    }

    fn read_frame(stream: &mut UnixStream) -> io::Result<Option<Vec<u8>>> {
        let mut header = [0u8; 4];
        match stream.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        let payload_length = u32::from_be_bytes(header) as usize;
        if payload_length == 0 || payload_length > MAX_PAYLOAD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                ProtocolError::PayloadTooLarge,
            ));
        }
        let mut frame = Vec::with_capacity(4 + payload_length);
        frame.extend_from_slice(&header);
        frame.resize(4 + payload_length, 0);
        stream.read_exact(&mut frame[4..])?;
        Ok(Some(frame))
    }

    trait PermissionsExt {
        fn from_mode(mode: u32) -> Permissions;
    }

    impl PermissionsExt for Permissions {
        fn from_mode(mode: u32) -> Permissions {
            use std::os::unix::fs::PermissionsExt as StdPermissionsExt;
            StdPermissionsExt::from_mode(mode)
        }
    }
}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    linux::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The Linux helper can only run on Linux.");
}
