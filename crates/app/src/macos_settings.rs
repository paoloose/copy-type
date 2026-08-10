#![allow(unsafe_code)]
#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    ffi::{CString, c_char},
    mem,
    sync::Mutex,
};

use log::{error, info};
use typing_copypaste_platform::{Modifiers, Shortcut, ShortcutKey, TypingSpeed};
use typing_copypaste_text_plan::OverrideRule;

use crate::settings::{Settings, default_path};

type Id = *mut std::ffi::c_void;
type Sel = *mut std::ffi::c_void;

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
}

struct KeptObjects(Mutex<Vec<Id>>);
unsafe impl Sync for KeptObjects {}
static KEPT: KeptObjects = KeptObjects(Mutex::new(Vec::new()));

fn keep(id: Id) {
    if let Ok(mut guard) = KEPT.0.lock() {
        guard.push(id);
    }
}

fn c_string(value: &str) -> CString {
    CString::new(value).expect("static Objective-C name has no NUL")
}

unsafe fn selector(value: &str) -> Sel {
    sel_registerName(c_string(value).as_ptr())
}

unsafe fn ns_string(value: &str) -> Id {
    send1(
        objc_getClass(c_string("NSString").as_ptr()),
        selector("stringWithUTF8String:"),
        c_string(value).as_ptr().cast_mut().cast(),
    )
}

/// Decodes the `UTF8String` of an NSString/responder returned by a message.
unsafe fn utf8_from_id(obj: Id) -> String {
    let function: unsafe extern "C" fn(Id, Sel) -> *const c_char =
        mem::transmute(objc_msgSend as *const ());
    let ptr = function(obj, selector("UTF8String"));
    if ptr.is_null() {
        String::new()
    } else {
        std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

/// Reads the text of a control (NSTextField) by first asking for its
/// `stringValue` and then decoding the UTF8 of the returned NSString.
/// Sending `UTF8String` directly to the control itself is an
/// unrecognized-selector exception.
unsafe fn control_text(control: Id) -> String {
    let string_value = send0(control, selector("stringValue"));
    utf8_from_id(string_value)
}

unsafe fn send0(receiver: Id, selector: Sel) -> Id {
    let function: unsafe extern "C" fn(Id, Sel) -> Id = mem::transmute(objc_msgSend as *const ());
    function(receiver, selector)
}

unsafe fn send1(receiver: Id, selector: Sel, argument: Id) -> Id {
    let function: unsafe extern "C" fn(Id, Sel, Id) -> Id =
        mem::transmute(objc_msgSend as *const ());
    function(receiver, selector, argument)
}

unsafe fn send1_i64(receiver: Id, selector: Sel, argument: i64) -> Id {
    let function: unsafe extern "C" fn(Id, Sel, i64) -> Id =
        mem::transmute(objc_msgSend as *const ());
    function(receiver, selector, argument)
}

unsafe fn send1_bool(receiver: Id, selector: Sel, argument: i8) -> Id {
    let function: unsafe extern "C" fn(Id, Sel, i8) -> Id =
        mem::transmute(objc_msgSend as *const ());
    function(receiver, selector, argument)
}

unsafe fn send_rect(receiver: Id, selector: Sel, x: f64, y: f64, w: f64, h: f64) -> Id {
    let function: unsafe extern "C" fn(Id, Sel, f64, f64, f64, f64) -> Id =
        mem::transmute(objc_msgSend as *const ());
    function(receiver, selector, x, y, w, h)
}

unsafe fn send_state(receiver: Id, selector: Sel) -> i64 {
    let function: unsafe extern "C" fn(Id, Sel) -> i64 = mem::transmute(objc_msgSend as *const ());
    function(receiver, selector)
}

/// Sends `initWithFrame:` to a freshly-`alloc`'d instance. Sending an
/// instance init to the *class* object (as the previous code did) raises an
/// unrecognized-selector ObjC exception, which aborts the process.
unsafe fn alloc_frame(class_name: &str, x: f64, y: f64, w: f64, h: f64) -> Id {
    let class = objc_getClass(c_string(class_name).as_ptr());
    let instance = send0(class, selector("alloc"));
    send_rect(instance, selector("initWithFrame:"), x, y, w, h)
}

unsafe fn send_msg_str(receiver: Id, selector: Sel, text: &str) -> Id {
    send1(receiver, selector, ns_string(text))
}

pub fn open_settings_dialog() {
    unsafe {
        let settings = Settings::load(&default_path()).unwrap_or_default();
        let alert_class = objc_getClass(c_string("NSAlert").as_ptr());
        let alert = send0(alert_class, selector("new"));
        keep(alert);
        send_msg_str(
            alert,
            selector("setMessageText:"),
            "Typing Copypaste Settings",
        );
        send_msg_str(
            alert,
            selector("setInformativeText:"),
            "Configure shortcut, speed, and override rules.",
        );
        send_msg_str(alert, selector("addButtonWithTitle:"), "Save");
        send_msg_str(alert, selector("addButtonWithTitle:"), "Cancel");

        let accessory = alloc_frame("NSView", 0.0, 0.0, 340.0, 420.0);
        keep(accessory);

        let y_shortcut = 388.0;
        let label_cls = objc_getClass(c_string("NSTextField").as_ptr());
        let shortcut_header = send_msg_str(label_cls, selector("labelWithString:"), "Shortcut");
        send_rect(
            shortcut_header,
            selector("setFrame:"),
            14.0,
            y_shortcut,
            100.0,
            17.0,
        );
        send1(accessory, selector("addSubview:"), shortcut_header);

        let ctrl_label = send_msg_str(label_cls, selector("labelWithString:"), "Ctrl");
        send_rect(
            ctrl_label,
            selector("setFrame:"),
            14.0,
            y_shortcut - 24.0,
            30.0,
            16.0,
        );
        send1(accessory, selector("addSubview:"), ctrl_label);
        let ctrl_btn = checkbox(
            "Ctrl",
            44.0,
            y_shortcut - 24.0,
            34.0,
            20.0,
            settings.shortcut.modifiers.control,
        );
        send1(accessory, selector("addSubview:"), ctrl_btn);

        let opt_label = send_msg_str(label_cls, selector("labelWithString:"), "Opt");
        send_rect(
            opt_label,
            selector("setFrame:"),
            90.0,
            y_shortcut - 24.0,
            28.0,
            16.0,
        );
        send1(accessory, selector("addSubview:"), opt_label);
        let opt_btn = checkbox(
            "Opt",
            118.0,
            y_shortcut - 24.0,
            40.0,
            20.0,
            settings.shortcut.modifiers.alt,
        );
        send1(accessory, selector("addSubview:"), opt_btn);

        let cmd_label = send_msg_str(label_cls, selector("labelWithString:"), "Cmd");
        send_rect(
            cmd_label,
            selector("setFrame:"),
            170.0,
            y_shortcut - 24.0,
            34.0,
            16.0,
        );
        send1(accessory, selector("addSubview:"), cmd_label);
        let cmd_btn = checkbox(
            "Cmd",
            202.0,
            y_shortcut - 24.0,
            42.0,
            20.0,
            settings.shortcut.modifiers.meta,
        );
        send1(accessory, selector("addSubview:"), cmd_btn);

        let shift_label = send_msg_str(label_cls, selector("labelWithString:"), "Shift");
        send_rect(
            shift_label,
            selector("setFrame:"),
            258.0,
            y_shortcut - 24.0,
            34.0,
            16.0,
        );
        send1(accessory, selector("addSubview:"), shift_label);
        let shift_btn = checkbox(
            "Shift",
            290.0,
            y_shortcut - 24.0,
            42.0,
            20.0,
            settings.shortcut.modifiers.shift,
        );
        send1(accessory, selector("addSubview:"), shift_btn);

        let key_label = send_msg_str(label_cls, selector("labelWithString:"), "Key");
        send_rect(
            key_label,
            selector("setFrame:"),
            14.0,
            y_shortcut - 52.0,
            30.0,
            16.0,
        );
        send1(accessory, selector("addSubview:"), key_label);

        let key_field = alloc_frame("NSTextField", 48.0, y_shortcut - 58.0, 40.0, 24.0);
        send1_bool(key_field, selector("setEditable:"), 1);
        send1_bool(key_field, selector("setSelectable:"), 1);
        send1_bool(key_field, selector("setBordered:"), 1);
        let key_char = shortcut_key_char(&settings.shortcut);
        send_msg_str(key_field, selector("setStringValue:"), &key_char);
        send1(accessory, selector("addSubview:"), key_field);
        keep(key_field);

        let y_speed = y_shortcut - 86.0;
        let speed_header = send_msg_str(label_cls, selector("labelWithString:"), "Speed");
        send_rect(
            speed_header,
            selector("setFrame:"),
            14.0,
            y_speed,
            100.0,
            17.0,
        );
        send1(accessory, selector("addSubview:"), speed_header);

        let is_paced = matches!(settings.speed, TypingSpeed::Paced(_));
        let pace_check = checkbox("Restrict to", 14.0, y_speed - 24.0, 100.0, 20.0, is_paced);
        send1(accessory, selector("addSubview:"), pace_check);
        keep(pace_check);

        let rate_str = match settings.speed {
            TypingSpeed::Paced(rate) => rate.to_string(),
            TypingSpeed::Unthrottled => "20".to_owned(),
        };
        let rate_field = alloc_frame("NSTextField", 120.0, y_speed - 28.0, 56.0, 24.0);
        send1_bool(rate_field, selector("setEditable:"), 1);
        send1_bool(rate_field, selector("setBordered:"), 1);
        send_msg_str(rate_field, selector("setStringValue:"), &rate_str);
        send1(accessory, selector("addSubview:"), rate_field);
        keep(rate_field);

        let acts_label = send_msg_str(label_cls, selector("labelWithString:"), "actions/sec");
        send_rect(
            acts_label,
            selector("setFrame:"),
            182.0,
            y_speed - 24.0,
            90.0,
            16.0,
        );
        send1(accessory, selector("addSubview:"), acts_label);

        let y_login = y_speed - 52.0;
        let login_check = checkbox(
            "Launch at login",
            14.0,
            y_login,
            138.0,
            20.0,
            settings.launch_at_login,
        );
        send1(accessory, selector("addSubview:"), login_check);
        keep(login_check);

        let y_overrides = y_login - 34.0;
        let overrides_header = send_msg_str(
            label_cls,
            selector("labelWithString:"),
            "Override rules (JSON)",
        );
        send_rect(
            overrides_header,
            selector("setFrame:"),
            14.0,
            y_overrides + 4.0,
            200.0,
            17.0,
        );
        send1(accessory, selector("addSubview:"), overrides_header);

        let scroll = alloc_frame("NSScrollView", 12.0, 10.0, 316.0, 150.0);
        send1_bool(scroll, selector("setHasVerticalScroller:"), 1);
        send1(accessory, selector("addSubview:"), scroll);
        keep(scroll);

        let margin = 4.0;
        let tv = alloc_frame(
            "NSTextView",
            margin,
            margin,
            308.0 - 2.0 * margin,
            142.0 - 2.0 * margin,
        );
        send1_bool(tv, selector("setEditable:"), 1);
        send1_bool(tv, selector("setSelectable:"), 1);

        let overrides_json =
            serde_json::to_string_pretty(&settings.overrides).unwrap_or_else(|_| "[]".to_owned());
        send_msg_str(tv, selector("setString:"), &overrides_json);

        send1(scroll, selector("setDocumentView:"), tv);
        keep(tv);

        send1(alert, selector("setAccessoryView:"), accessory);

        let response = send_state(alert, selector("runModal"));
        let save_clicked = response == 1000;

        if save_clicked {
            let ctrl_on = send_state(ctrl_btn, selector("state")) != 0;
            let opt_on = send_state(opt_btn, selector("state")) != 0;
            let cmd_on = send_state(cmd_btn, selector("state")) != 0;
            let shift_on = send_state(shift_btn, selector("state")) != 0;

            let key_str = control_text(key_field);
            let key_char = key_str.chars().next().unwrap_or('v');
            let lower = key_char.to_ascii_lowercase();
            if lower != 'v' && lower != '\n' {
                show_error("Only V or Enter are supported as trigger keys on macOS.");
                return;
            }

            let shortcut = Shortcut {
                modifiers: Modifiers {
                    control: ctrl_on,
                    alt: opt_on,
                    meta: cmd_on,
                    shift: shift_on,
                },
                key: ShortcutKey::Character(lower),
            };

            let speed = if send_state(pace_check, selector("state")) != 0 {
                let rate_str = control_text(rate_field);
                let rate: u16 = match rate_str.parse() {
                    Ok(r @ 1..=1000) => r,
                    _ => {
                        show_error("Paced rate must be a number 1-1000.");
                        return;
                    }
                };
                TypingSpeed::Paced(rate)
            } else {
                TypingSpeed::Unthrottled
            };

            let login = send_state(login_check, selector("state")) != 0;

            let overrides_str = utf8_from_id(send0(tv, selector("string")));
            let overrides: Vec<OverrideRule> = match serde_json::from_str(&overrides_str) {
                Ok(v) => v,
                Err(e) => {
                    show_error(&format!("Override rules JSON is invalid: {e}"));
                    return;
                }
            };

            let new_settings = Settings {
                shortcut,
                speed,
                launch_at_login: login,
                overrides,
                ..settings
            };

            if let Err(e) = new_settings.save(&default_path()) {
                error!("Failed to save settings: {}", e);
                show_error(&format!("Failed to save settings: {e}"));
                return;
            }

            info!("Settings saved — {:?}", new_settings.shortcut);
            let info = format!(
                "Shortcut {}-{}-{} saved. Restart the app or wait for live reload.",
                shortcut_mod_string(&new_settings.shortcut),
                key_char_to_string(&new_settings.shortcut),
                speed_string(new_settings.speed),
            );
            let done_alert = send0(alert_class, selector("new"));
            send_msg_str(done_alert, selector("setMessageText:"), "Settings Saved");
            send_msg_str(done_alert, selector("addButtonWithTitle:"), "OK");
            send_msg_str(done_alert, selector("setInformativeText:"), &info);
            let _ = send_state(done_alert, selector("runModal"));
        }

        if let Ok(mut guard) = KEPT.0.lock() {
            guard.clear();
        }
    }
}

unsafe fn checkbox(title: &str, x: f64, y: f64, w: f64, h: f64, checked: bool) -> Id {
    let btn = alloc_frame("NSButton", x, y, w, h);
    send1_i64(btn, selector("setButtonType:"), 3); // NSSwitchButton
    send_msg_str(btn, selector("setTitle:"), title);
    send1_i64(btn, selector("setState:"), if checked { 1 } else { 0 });
    btn
}

unsafe fn show_error(msg: &str) {
    let alert = send0(objc_getClass(c_string("NSAlert").as_ptr()), selector("new"));
    send_msg_str(alert, selector("setMessageText:"), "Validation Error");
    send_msg_str(alert, selector("addButtonWithTitle:"), "OK");
    send_msg_str(alert, selector("setInformativeText:"), msg);
    let _ = send_state(alert, selector("runModal"));
}

fn shortcut_key_char(shortcut: &Shortcut) -> String {
    match shortcut.key {
        ShortcutKey::Character(c) => c.to_string(),
        _ => "v".to_owned(),
    }
}

fn shortcut_mod_string(shortcut: &Shortcut) -> String {
    let mut s = String::new();
    if shortcut.modifiers.control {
        s.push_str("Ctrl+");
    }
    if shortcut.modifiers.alt {
        s.push_str("Opt+");
    }
    if shortcut.modifiers.meta {
        s.push_str("Cmd+");
    }
    if shortcut.modifiers.shift {
        s.push_str("Shift+");
    }
    if s.is_empty() {
        s.push_str("(none)+");
    }
    s
}

fn key_char_to_string(shortcut: &Shortcut) -> String {
    match shortcut.key {
        ShortcutKey::Character('\n') => "Enter".to_owned(),
        ShortcutKey::Character(c) => c.to_string(),
        _ => "v".to_owned(),
    }
}

fn speed_string(speed: TypingSpeed) -> String {
    match speed {
        TypingSpeed::Unthrottled => "unthrottled".to_owned(),
        TypingSpeed::Paced(r) => format!("{r} acts/sec"),
    }
}
