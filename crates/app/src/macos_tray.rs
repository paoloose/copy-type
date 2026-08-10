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
        let separator = MenuItem::with_id("separator", "---", false, None);
        menu.append(&separator)?;
        let settings = MenuItem::with_id(ACTION_SETTINGS, "Settings…", true, None);
        menu.append(&settings)?;
        let quit = MenuItem::with_id(ACTION_QUIT, "Quit", true, None);
        menu.append(&quit)?;

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(icon)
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
        let glyph_t = [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ];
        let glyph_c = [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ];

        let scale = 2u32;
        let font_width = 5u32;
        let gap = 1u32;
        let glyph_height = 7u32;
        let mask_width = font_width * 2 + gap;
        let mask_height = glyph_height;
        let mut mask = vec![0u8; (mask_width * mask_height) as usize];
        for (row_index, _row) in glyph_t.iter().chain(glyph_c.iter()).enumerate() {
            let glyph = row_index / glyph_height as usize;
            let row = row_index % glyph_height as usize;
            let x_base = glyph * (font_width + gap) as usize;
            for bit in 0..font_width as usize {
                if row & (1 << (font_width as usize - 1 - bit)) != 0 {
                    mask[(row * mask_width as usize) + x_base + bit] = 1;
                }
            }
        }

        let w = mask_width * scale;
        let h = mask_height * scale;
        let ox = (SIZE - w) / 2;
        let oy = (SIZE - h) / 2;

        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = ((y * SIZE + x) * 4) as usize;
                let in_rect = x >= ox && x < ox + w && y >= oy && y < oy + h;
                let corner_radius = 3u32;
                let mut rounded = false;
                if in_rect {
                    let dx = (x as i64 - ox as i64).abs() as u32;
                    let dy = (y as i64 - oy as i64).abs() as u32;
                    let near_right = dx >= (w as i64 - corner_radius as i64) as u32;
                    let near_bottom = dy >= (h as i64 - corner_radius as i64) as u32;
                    if near_right && near_bottom {
                        let cx = (w as i64 - corner_radius as i64 - 1) as u32;
                        let cy = (h as i64 - corner_radius as i64 - 1) as u32;
                        rounded = (dx * dx + dy * dy) <= (cx * cx + cy * cy);
                    } else {
                        rounded = true;
                    }
                }
                if rounded {
                    pixels[i] = 0x30;
                    pixels[i + 1] = 0x6E;
                    pixels[i + 2] = 0xB8;
                    pixels[i + 3] = 0xE6;
                }
                let inside_mask = x >= ox
                    && y >= oy
                    && x - ox < w
                    && y - oy < h
                    && mask[(((y - oy) / scale as u32) * mask_width + (x - ox) / scale as u32)
                        as usize]
                        != 0;
                if inside_mask {
                    pixels[i] = 0xFF;
                    pixels[i + 1] = 0xFF;
                    pixels[i + 2] = 0xFF;
                    pixels[i + 3] = 0xFF;
                }
            }
        }
        tray_icon::Icon::from_rgba(pixels, SIZE, SIZE).expect("icon from rgba")
    }
}
