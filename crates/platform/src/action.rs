use std::{fmt, num::NonZeroU16, time::Duration};

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::{LimitKind, ValidationError};

/// Maximum encoded clipboard text accepted by the application.
pub const MAX_CLIPBOARD_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of Unicode scalar values in canonical source text.
pub const MAX_SOURCE_SCALARS: usize = 1_000_000;
/// Maximum number of logical actions after override expansion.
pub const MAX_COMPILED_ACTIONS: usize = 2_000_000;
/// Maximum Unicode scalar values in an override source token.
pub const MAX_TOKEN_SCALARS: usize = 1_024;
/// Maximum number of override rules.
pub const MAX_OVERRIDE_RULES: usize = 1_024;
/// Maximum number of actions produced by one override rule.
pub const MAX_RULE_REPLACEMENT_ACTIONS: usize = 100_000;

/// Canonical clipboard text: valid Unicode with only `\n` line endings.
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SourceText(String);

impl SourceText {
    /// Validates canonical text after newline normalization.
    pub fn from_canonical(value: String) -> Result<Self, ValidationError> {
        if value.is_empty() {
            return Err(ValidationError::EmptySource);
        }
        if value.contains('\0') {
            return Err(ValidationError::EmbeddedNul);
        }
        if value.contains('\r') {
            return Err(ValidationError::NonCanonicalLineEnding);
        }

        let scalar_count = value.chars().count();
        if scalar_count > MAX_SOURCE_SCALARS {
            return Err(ValidationError::LimitExceeded {
                kind: LimitKind::SourceScalars,
                limit: MAX_SOURCE_SCALARS,
            });
        }

        Ok(Self(value))
    }

    /// Returns the canonical source text without exposing it through diagnostics.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn scalar_count(&self) -> usize {
        self.0.chars().count()
    }
}

impl<'de> Deserialize<'de> for SourceText {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::from_canonical(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Debug for SourceText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourceText")
            .field("scalar_count", &self.scalar_count())
            .finish_non_exhaustive()
    }
}

/// A typed output unit. A scalar and a complete key chord are both indivisible logical actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogicalAction {
    TextScalar(char),
    Chord(KeyChord),
}

/// A portable logical key accepted by version 1 override rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum LogicalKey {
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Escape,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Function(NonZeroU16),
}

impl<'de> Deserialize<'de> for LogicalKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        enum WireKey {
            Enter,
            Tab,
            Space,
            Backspace,
            Delete,
            Escape,
            Home,
            End,
            PageUp,
            PageDown,
            ArrowUp,
            ArrowDown,
            ArrowLeft,
            ArrowRight,
            Function(u16),
        }

        match WireKey::deserialize(deserializer)? {
            WireKey::Enter => Ok(Self::Enter),
            WireKey::Tab => Ok(Self::Tab),
            WireKey::Space => Ok(Self::Space),
            WireKey::Backspace => Ok(Self::Backspace),
            WireKey::Delete => Ok(Self::Delete),
            WireKey::Escape => Ok(Self::Escape),
            WireKey::Home => Ok(Self::Home),
            WireKey::End => Ok(Self::End),
            WireKey::PageUp => Ok(Self::PageUp),
            WireKey::PageDown => Ok(Self::PageDown),
            WireKey::ArrowUp => Ok(Self::ArrowUp),
            WireKey::ArrowDown => Ok(Self::ArrowDown),
            WireKey::ArrowLeft => Ok(Self::ArrowLeft),
            WireKey::ArrowRight => Ok(Self::ArrowRight),
            WireKey::Function(number) => Self::function(number).map_err(serde::de::Error::custom),
        }
    }
}

impl LogicalKey {
    /// Creates a function key in the portable F1 through F24 range.
    pub fn function(number: u16) -> Result<Self, ValidationError> {
        let Some(number) = NonZeroU16::new(number) else {
            return Err(ValidationError::UnsupportedFunctionKey { number });
        };

        if number.get() > 24 {
            return Err(ValidationError::UnsupportedFunctionKey {
                number: number.get(),
            });
        }

        Ok(Self::Function(number))
    }
}

/// Portable modifier state for an explicit key chord.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

/// A balanced portable key chord.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChord {
    pub modifiers: Modifiers,
    pub key: LogicalKey,
}

impl KeyChord {
    #[must_use]
    pub const fn new(modifiers: Modifiers, key: LogicalKey) -> Self {
        Self { modifiers, key }
    }
}

/// The key component of a configurable global shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShortcutKey {
    Character(char),
    Logical(LogicalKey),
}

/// A global shortcut in portable form. Native adapters translate its key names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Shortcut {
    pub modifiers: Modifiers,
    pub key: ShortcutKey,
}

impl Shortcut {
    #[must_use]
    pub const fn default_activation() -> Self {
        Self {
            modifiers: Modifiers {
                shift: false,
                control: true,
                alt: true,
                meta: false,
            },
            key: ShortcutKey::Character('v'),
        }
    }
}

/// Global output pace. Paced values are logical actions per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TypingSpeed {
    Unthrottled,
    Paced(u16),
}

impl<'de> Deserialize<'de> for TypingSpeed {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        enum WireSpeed {
            Unthrottled,
            Paced(u16),
        }

        match WireSpeed::deserialize(deserializer)? {
            WireSpeed::Unthrottled => Ok(Self::Unthrottled),
            WireSpeed::Paced(rate) => Self::Paced(rate)
                .actions_per_second()
                .map(|_| Self::Paced(rate))
                .map_err(serde::de::Error::custom),
        }
    }
}

impl TypingSpeed {
    pub fn actions_per_second(self) -> Result<Option<u16>, ValidationError> {
        match self {
            Self::Unthrottled => Ok(None),
            Self::Paced(rate @ 1..=1_000) => Ok(Some(rate)),
            Self::Paced(rate) => Err(ValidationError::InvalidPacedSpeed { rate }),
        }
    }

    #[must_use]
    pub fn action_interval(self) -> Option<Duration> {
        match self {
            Self::Unthrottled => None,
            Self::Paced(rate) => Some(Duration::from_secs_f64(1.0 / f64::from(rate))),
        }
    }

    #[must_use]
    pub fn batch_size(self) -> usize {
        match self {
            Self::Unthrottled => 32,
            Self::Paced(rate) => usize::from(rate).div_ceil(200).max(1),
        }
    }
}

/// A reason that requires a second shortcut activation before typing begins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WarningReason {
    SourceContainsNewlines {
        count: usize,
    },
    SourceContainsSpecialCharacters {
        count: usize,
    },
    LongUnthrottledRun {
        action_count: usize,
    },
    LongPacedRun {
        action_count: usize,
        actions_per_second: u16,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_text_redacts_its_contents_from_debug_output() {
        let text = SourceText::from_canonical("secret".to_owned()).expect("valid text");

        assert!(!format!("{text:?}").contains("secret"));
    }

    #[test]
    fn function_keys_are_limited_to_the_portable_range() {
        assert_eq!(
            LogicalKey::function(1),
            Ok(LogicalKey::Function(NonZeroU16::MIN))
        );
        assert!(LogicalKey::function(0).is_err());
        assert!(LogicalKey::function(25).is_err());
    }

    #[test]
    fn paced_speed_requires_the_supported_range() {
        assert_eq!(TypingSpeed::Paced(1).actions_per_second(), Ok(Some(1)));
        assert!(TypingSpeed::Paced(0).actions_per_second().is_err());
        assert!(TypingSpeed::Paced(1_001).actions_per_second().is_err());
    }

    #[test]
    fn empty_source_is_rejected_at_the_domain_boundary() {
        assert_eq!(
            SourceText::from_canonical(String::new()),
            Err(ValidationError::EmptySource)
        );
    }

    #[test]
    fn embedded_nul_is_rejected_before_native_clipboard_handling() {
        assert_eq!(
            SourceText::from_canonical("a\0b".to_owned()),
            Err(ValidationError::EmbeddedNul)
        );
    }
}
