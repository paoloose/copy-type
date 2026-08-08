use serde::{Deserialize, Serialize};
use typing_copypaste_platform::{KeyChord, LogicalAction, LogicalKey, Modifiers};

/// Stable ID for the editable built-in newline rule.
pub const DEFAULT_NEWLINE_RULE_ID: &str = "builtin-newline";
/// Stable ID for the editable built-in tab rule.
pub const DEFAULT_TAB_RULE_ID: &str = "builtin-tab";

/// Maps one exact source token to an ordered, non-recursive action sequence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideRule {
    pub id: String,
    pub source: String,
    pub replacement: Vec<LogicalAction>,
}

impl OverrideRule {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        source: impl Into<String>,
        replacement: Vec<LogicalAction>,
    ) -> Self {
        Self {
            id: id.into(),
            source: source.into(),
            replacement,
        }
    }

    #[must_use]
    pub fn defaults() -> [Self; 2] {
        [
            Self::new(
                DEFAULT_NEWLINE_RULE_ID,
                "\n",
                vec![LogicalAction::Chord(KeyChord::new(
                    Modifiers::default(),
                    LogicalKey::Enter,
                ))],
            ),
            Self::new(
                DEFAULT_TAB_RULE_ID,
                "\t",
                vec![LogicalAction::TextScalar(' ')],
            ),
        ]
    }
}
