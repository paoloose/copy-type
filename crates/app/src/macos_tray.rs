use tray_icon::{
    TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

pub struct Tray {
    _icon: TrayIcon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Settings,
    Quit,
}

const ACTION_SETTINGS: &str = "settings";
const ACTION_QUIT: &str = "quit";

impl Tray {
    pub fn install() -> Result<Self, Box<dyn std::error::Error>> {
        let icon = Tray::make_icon();
        let menu = Menu::new();
        let heading = MenuItem::with_id("heading", "Typing Copypaste", false, None);
        menu.append(&heading)?;
        let settings = MenuItem::with_id(ACTION_SETTINGS, "Settings…", true, None);
        menu.append(&settings)?;
        let quit = MenuItem::with_id(ACTION_QUIT, "Quit", true, None);
        menu.append(&quit)?;

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .with_icon_as_template(true)
            .with_tooltip("Typing Copypaste — Ctrl+Alt+V to paste")
            .build()?;

        Ok(Self { _icon: tray_icon })
    }

    pub fn poll_tray_action() -> Option<TrayAction> {
        if let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.0.as_str() {
                ACTION_SETTINGS => return Some(TrayAction::Settings),
                ACTION_QUIT => return Some(TrayAction::Quit),
                _ => {}
            }
        }
        if let Ok(event) = TrayIconEvent::receiver().try_recv() {
            let _ = event;
        }
        None
    }

    fn make_icon() -> tray_icon::Icon {
        const SIZE: u32 = 32;
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];

        let set_pixel = |pixels: &mut [u8], x: u32, y: u32| {
            if x < SIZE && y < SIZE {
                let index = ((y * SIZE + x) * 4) as usize;
                pixels[index] = 0x00;
                pixels[index + 1] = 0x00;
                pixels[index + 2] = 0x00;
                pixels[index + 3] = 0xFF;
            }
        };

        // Clipboard body, with a small sheet offset behind it to suggest copying.
        for y in 7..26 {
            for x in 8..24 {
                let rounded_top = y == 7 && (x < 10 || x > 21);
                let rounded_bottom = y == 25 && (x < 10 || x > 21);
                if !rounded_top && !rounded_bottom {
                    set_pixel(&mut pixels, x, y);
                }
            }
        }
        for y in 5..8 {
            for x in 12..20 {
                set_pixel(&mut pixels, x, y);
            }
        }

        // Cut out the paper area and leave a clean copy mark in the center.
        for y in 11..22 {
            for x in 11..21 {
                let index = ((y * SIZE + x) * 4) as usize;
                pixels[index + 3] = 0;
            }
        }
        for y in 13..20 {
            for x in 13..19 {
                set_pixel(&mut pixels, x, y);
            }
        }
        tray_icon::Icon::from_rgba(pixels, SIZE, SIZE).expect("icon from rgba")
    }
}
