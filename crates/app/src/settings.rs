use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use typing_copypaste_platform::{Shortcut, TypingSpeed};
use typing_copypaste_text_plan::OverrideRule;

const SETTINGS_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    pub shortcut: Shortcut,
    pub speed: TypingSpeed,
    pub launch_at_login: bool,
    pub overrides: Vec<OverrideRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            shortcut: Shortcut::default_activation(),
            speed: TypingSpeed::Unthrottled,
            launch_at_login: false,
            overrides: OverrideRule::defaults().to_vec(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let settings: Self = serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = temporary_path(path);
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        {
            let mut file = File::create(&temporary)?;
            std::io::Write::write_all(&mut file, &bytes)?;
            file.sync_all()?;
        }
        fs::rename(&temporary, path)?;
        if let Some(parent) = path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    }

    fn validate(&self) -> io::Result<()> {
        if self.version != SETTINGS_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported settings version",
            ));
        }
        self.speed
            .actions_per_second()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        typing_copypaste_text_plan::compile("validation", &self.overrides)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(())
    }
}

pub fn default_path() -> PathBuf {
    #[cfg(windows)]
    if let Ok(app_data) = std::env::var("APPDATA") {
        return PathBuf::from(app_data)
            .join("Typing Copypaste")
            .join("settings.json");
    }
    #[cfg(target_os = "linux")]
    if let Ok(config_home) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(config_home)
            .join("typing-copypaste")
            .join("settings.json");
    }
    if let Ok(home) = std::env::var("HOME") {
        #[cfg(target_os = "linux")]
        return PathBuf::from(home)
            .join(".config")
            .join("typing-copypaste")
            .join("settings.json");
        #[cfg(not(target_os = "linux"))]
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Typing Copypaste")
            .join("settings.json");
    }
    PathBuf::from("settings.json")
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    PathBuf::from(temporary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip_atomically_without_clipboard_content() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("settings.json");
        let settings = Settings::default();

        settings.save(&path).expect("save settings");
        assert_eq!(Settings::load(&path).expect("load settings"), settings);
        assert!(
            !std::fs::read_to_string(path)
                .expect("settings bytes")
                .contains("clipboard")
        );
    }
}
