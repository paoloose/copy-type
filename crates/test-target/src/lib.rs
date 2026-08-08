use serde::{Deserialize, Serialize};

/// In-memory event record used by native target adapters and benchmark harnesses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedAction {
    pub index: usize,
    pub scalar: Option<char>,
    pub keycode: Option<u16>,
    pub down: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetLog {
    events: Vec<ReceivedAction>,
    text: String,
}

impl TargetLog {
    pub fn record_text(&mut self, scalar: char) {
        self.events.push(ReceivedAction {
            index: self.events.len(),
            scalar: Some(scalar),
            keycode: None,
            down: true,
        });
        self.text.push(scalar);
    }

    pub fn record_key(&mut self, keycode: u16, down: bool) {
        self.events.push(ReceivedAction {
            index: self.events.len(),
            scalar: None,
            keycode: Some(keycode),
            down,
        });
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.text.clear();
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub fn events(&self) -> &[ReceivedAction] {
        &self.events
    }

    #[must_use]
    pub fn checksum(&self) -> u64 {
        self.text.bytes().fold(14695981039346656037, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_text_and_key_events_without_external_state() {
        let mut target = TargetLog::default();
        target.record_text('a');
        target.record_key(30, true);
        target.record_key(30, false);

        assert_eq!(target.text(), "a");
        assert_eq!(target.events().len(), 3);
        assert_ne!(target.checksum(), 0);
    }
}
