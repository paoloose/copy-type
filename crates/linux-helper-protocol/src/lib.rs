//! Bounded, privacy-preserving protocol model for the Linux helper.

use std::convert::TryFrom;

use thiserror::Error;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_CHUNK_ACTIONS: usize = 4_096;
pub const MAX_RUN_ACTIONS: usize = 10_000_000;
pub const MAX_KEYCODE: u16 = 767;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyAction {
    pub keycode: u16,
    pub down: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelperState {
    Disconnected,
    Authorized { session: SessionId },
    Idle { session: SessionId },
    Armed { session: SessionId, run: RunId },
    Injecting { session: SessionId, run: RunId },
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Hello { version: u16 },
    Authorize { session: SessionId },
    BeginRun { run: RunId, action_count: u32 },
    Chunk { run: RunId, actions: Vec<KeyAction> },
    Finish { run: RunId },
    Cancel { run: RunId },
    Cleanup { run: RunId },
    Heartbeat { run: RunId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelperEvent {
    ActivationObserved,
    TriggerReleased,
    ExternalKeyDown,
    ChunkAccepted { run: RunId, actions: u16 },
    RunStopped { run: RunId },
    Revoked,
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("unsupported protocol version")]
    Version,
    #[error("payload exceeds the protocol limit")]
    PayloadTooLarge,
    #[error("chunk exceeds the action limit")]
    ChunkTooLarge,
    #[error("run exceeds the action limit")]
    RunTooLarge,
    #[error("message is invalid for the current helper state")]
    InvalidState,
    #[error("run action count does not match received chunks")]
    ActionCountMismatch,
    #[error("keycode is outside the Linux input range")]
    KeycodeOutOfRange,
    #[error("a key chunk is not balanced at its IPC boundary")]
    UnbalancedChunk,
    #[error("framed message is truncated or malformed")]
    MalformedFrame,
    #[error("session is not authorized")]
    Unauthorized,
}

impl Message {
    #[must_use]
    pub fn payload_size(&self) -> usize {
        match self {
            Self::Hello { .. } => 4,
            Self::Authorize { .. } => 12,
            Self::BeginRun { .. } => 16,
            Self::Chunk { actions, .. } => 14 + actions.len() * 4,
            Self::Finish { .. } | Self::Cancel { .. } | Self::Cleanup { .. } => 12,
            Self::Heartbeat { .. } => 12,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.payload_size() > MAX_PAYLOAD_BYTES {
            return Err(ProtocolError::PayloadTooLarge);
        }
        match self {
            Self::Hello { version } if *version != PROTOCOL_VERSION => Err(ProtocolError::Version),
            Self::BeginRun { action_count, .. }
                if usize::try_from(*action_count).unwrap_or(usize::MAX) > MAX_RUN_ACTIONS =>
            {
                Err(ProtocolError::RunTooLarge)
            }
            Self::Chunk { actions, .. } if actions.len() > MAX_CHUNK_ACTIONS => {
                Err(ProtocolError::ChunkTooLarge)
            }
            Self::Chunk { actions, .. } => validate_actions(actions),
            _ => Ok(()),
        }
    }
}

fn validate_actions(actions: &[KeyAction]) -> Result<(), ProtocolError> {
    let mut held = [false; (MAX_KEYCODE as usize) + 1];
    for action in actions {
        if action.keycode > MAX_KEYCODE {
            return Err(ProtocolError::KeycodeOutOfRange);
        }
        let slot = &mut held[usize::from(action.keycode)];
        if action.down {
            if *slot {
                return Err(ProtocolError::UnbalancedChunk);
            }
            *slot = true;
        } else {
            if !*slot {
                return Err(ProtocolError::UnbalancedChunk);
            }
            *slot = false;
        }
    }
    if held.iter().any(|value| *value) {
        return Err(ProtocolError::UnbalancedChunk);
    }
    Ok(())
}

/// Encodes one bounded length-prefixed protocol frame.
pub fn encode_frame(message: &Message) -> Result<Vec<u8>, ProtocolError> {
    message.validate()?;
    let mut payload = Vec::with_capacity(message.payload_size() + 4);
    payload.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    match message {
        Message::Hello { .. } => payload.push(1),
        Message::Authorize { .. } => payload.push(2),
        Message::BeginRun { .. } => payload.push(3),
        Message::Chunk { .. } => payload.push(4),
        Message::Finish { .. } => payload.push(5),
        Message::Cancel { .. } => payload.push(6),
        Message::Cleanup { .. } => payload.push(7),
        Message::Heartbeat { .. } => payload.push(8),
    }
    payload.push(0);
    match message {
        Message::Hello { version } => payload.extend_from_slice(&version.to_be_bytes()),
        Message::Authorize { session } => payload.extend_from_slice(&session.0.to_be_bytes()),
        Message::BeginRun { run, action_count } => {
            payload.extend_from_slice(&run.0.to_be_bytes());
            payload.extend_from_slice(&action_count.to_be_bytes());
        }
        Message::Chunk { run, actions } => {
            payload.extend_from_slice(&run.0.to_be_bytes());
            payload.extend_from_slice(&(actions.len() as u16).to_be_bytes());
            for action in actions {
                payload.extend_from_slice(&action.keycode.to_be_bytes());
                payload.push(u8::from(action.down));
                payload.push(0);
            }
        }
        Message::Finish { run }
        | Message::Cancel { run }
        | Message::Cleanup { run }
        | Message::Heartbeat { run } => payload.extend_from_slice(&run.0.to_be_bytes()),
    }
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(ProtocolError::PayloadTooLarge);
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Decodes one complete frame. Extra bytes are rejected; callers should buffer framing externally.
pub fn decode_frame(frame: &[u8]) -> Result<Message, ProtocolError> {
    if frame.len() < 8 {
        return Err(ProtocolError::MalformedFrame);
    }
    let length = u32::from_be_bytes(
        frame[..4]
            .try_into()
            .map_err(|_| ProtocolError::MalformedFrame)?,
    ) as usize;
    if length > MAX_PAYLOAD_BYTES || length + 4 != frame.len() {
        return Err(ProtocolError::MalformedFrame);
    }
    let payload = &frame[4..];
    let version = u16::from_be_bytes(
        payload[..2]
            .try_into()
            .map_err(|_| ProtocolError::MalformedFrame)?,
    );
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::Version);
    }
    let kind = payload[2];
    let body = &payload[4..];
    let read_u64 = |bytes: &[u8]| -> Result<u64, ProtocolError> {
        Ok(u64::from_be_bytes(
            bytes
                .try_into()
                .map_err(|_| ProtocolError::MalformedFrame)?,
        ))
    };
    let message = match kind {
        1 if body.len() == 2 => Message::Hello {
            version: u16::from_be_bytes(
                body.try_into().map_err(|_| ProtocolError::MalformedFrame)?,
            ),
        },
        2 if body.len() == 8 => Message::Authorize {
            session: SessionId(read_u64(body)?),
        },
        3 if body.len() == 12 => Message::BeginRun {
            run: RunId(read_u64(&body[..8])?),
            action_count: u32::from_be_bytes(
                body[8..]
                    .try_into()
                    .map_err(|_| ProtocolError::MalformedFrame)?,
            ),
        },
        4 if body.len() >= 10 => {
            let run = RunId(read_u64(&body[..8])?);
            let count = usize::from(u16::from_be_bytes(
                body[8..10]
                    .try_into()
                    .map_err(|_| ProtocolError::MalformedFrame)?,
            ));
            if body.len() != 10 + count * 4 {
                return Err(ProtocolError::MalformedFrame);
            }
            let mut actions = Vec::with_capacity(count);
            for chunk in body[10..].chunks_exact(4) {
                actions.push(KeyAction {
                    keycode: u16::from_be_bytes([chunk[0], chunk[1]]),
                    down: chunk[2] != 0,
                });
            }
            Message::Chunk { run, actions }
        }
        5..=8 if body.len() == 8 => {
            let run = RunId(read_u64(body)?);
            match kind {
                5 => Message::Finish { run },
                6 => Message::Cancel { run },
                7 => Message::Cleanup { run },
                _ => Message::Heartbeat { run },
            }
        }
        _ => return Err(ProtocolError::MalformedFrame),
    };
    message.validate()?;
    Ok(message)
}

#[derive(Clone, Debug)]
pub struct ProtocolMachine {
    state: HelperState,
    expected_actions: usize,
    received_actions: usize,
}

impl Default for ProtocolMachine {
    fn default() -> Self {
        Self {
            state: HelperState::Disconnected,
            expected_actions: 0,
            received_actions: 0,
        }
    }
}

impl ProtocolMachine {
    #[must_use]
    pub const fn state(&self) -> HelperState {
        self.state
    }

    pub fn bind_peer_session(&mut self, session: SessionId) -> Result<(), ProtocolError> {
        if self.state
            != (HelperState::Authorized {
                session: SessionId(0),
            })
        {
            return Err(ProtocolError::InvalidState);
        }
        self.state = HelperState::Authorized { session };
        Ok(())
    }

    pub fn apply(&mut self, message: Message) -> Result<Vec<HelperEvent>, ProtocolError> {
        message.validate()?;
        match (self.state, message) {
            (HelperState::Disconnected, Message::Hello { .. }) => {
                self.state = HelperState::Authorized {
                    session: SessionId(0),
                };
                Ok(Vec::new())
            }
            (HelperState::Authorized { session: current }, Message::Authorize { session })
                if current == SessionId(0) || current == session =>
            {
                self.state = HelperState::Idle { session };
                Ok(Vec::new())
            }
            (HelperState::Idle { session }, Message::BeginRun { run, action_count }) => {
                self.expected_actions =
                    usize::try_from(action_count).map_err(|_| ProtocolError::RunTooLarge)?;
                self.received_actions = 0;
                self.state = HelperState::Armed { session, run };
                Ok(Vec::new())
            }
            (
                HelperState::Armed {
                    session,
                    run: current,
                },
                Message::Chunk { run, actions },
            ) if current == run => {
                let action_count = actions.len();
                let next = self.received_actions + action_count;
                if next > self.expected_actions {
                    return Err(ProtocolError::ActionCountMismatch);
                }
                self.received_actions = next;
                self.state = HelperState::Injecting { session, run };
                Ok(vec![HelperEvent::ChunkAccepted {
                    run,
                    actions: u16::try_from(action_count)
                        .map_err(|_| ProtocolError::ChunkTooLarge)?,
                }])
            }
            (
                HelperState::Injecting {
                    session: _,
                    run: current,
                },
                Message::Chunk { run, actions },
            ) if current == run => {
                let action_count = actions.len();
                let next = self.received_actions + action_count;
                if next > self.expected_actions {
                    return Err(ProtocolError::ActionCountMismatch);
                }
                self.received_actions = next;
                Ok(vec![HelperEvent::ChunkAccepted {
                    run,
                    actions: u16::try_from(action_count)
                        .map_err(|_| ProtocolError::ChunkTooLarge)?,
                }])
            }
            (HelperState::Injecting { run: current, .. }, Message::Finish { run })
                if current == run && self.received_actions == self.expected_actions =>
            {
                self.state = HelperState::Idle {
                    session: match self.state {
                        HelperState::Injecting { session, .. } => session,
                        _ => unreachable!(),
                    },
                };
                Ok(vec![HelperEvent::RunStopped { run }])
            }
            (
                HelperState::Armed { run: current, .. }
                | HelperState::Injecting { run: current, .. },
                Message::Cancel { run },
            ) if current == run => {
                let session = match self.state {
                    HelperState::Armed { session, .. } | HelperState::Injecting { session, .. } => {
                        session
                    }
                    _ => unreachable!(),
                };
                self.state = HelperState::Idle { session };
                Ok(vec![HelperEvent::RunStopped { run }])
            }
            (
                HelperState::Idle { .. }
                | HelperState::Armed { .. }
                | HelperState::Injecting { .. },
                Message::Heartbeat { .. },
            ) => Ok(Vec::new()),
            (
                HelperState::Injecting {
                    session,
                    run: current,
                },
                Message::Cleanup { run },
            ) if current == run => {
                self.state = HelperState::Idle { session };
                self.expected_actions = 0;
                self.received_actions = 0;
                Ok(vec![HelperEvent::RunStopped { run }])
            }
            (HelperState::Idle { .. }, Message::Cleanup { .. }) => Ok(Vec::new()),
            _ => Err(ProtocolError::InvalidState),
        }
    }

    pub fn revoke(&mut self) -> Vec<HelperEvent> {
        self.state = HelperState::Revoked;
        vec![HelperEvent::Revoked]
    }

    pub fn disconnect(&mut self) {
        self.state = HelperState::Disconnected;
        self.expected_actions = 0;
        self.received_actions = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_bounded_complete_runs() {
        let mut protocol = ProtocolMachine::default();
        protocol
            .apply(Message::Hello { version: 1 })
            .expect("hello");
        protocol
            .apply(Message::Authorize {
                session: SessionId(7),
            })
            .expect("authorize");
        protocol
            .apply(Message::BeginRun {
                run: RunId(1),
                action_count: 4,
            })
            .expect("begin");
        protocol
            .apply(Message::Chunk {
                run: RunId(1),
                actions: vec![
                    KeyAction {
                        keycode: 30,
                        down: true,
                    },
                    KeyAction {
                        keycode: 30,
                        down: false,
                    },
                ],
            })
            .expect("chunk one");
        protocol
            .apply(Message::Chunk {
                run: RunId(1),
                actions: vec![
                    KeyAction {
                        keycode: 31,
                        down: true,
                    },
                    KeyAction {
                        keycode: 31,
                        down: false,
                    },
                ],
            })
            .expect("chunk two");
        protocol
            .apply(Message::Finish { run: RunId(1) })
            .expect("finish");
        assert_eq!(
            protocol.state(),
            HelperState::Idle {
                session: SessionId(7)
            }
        );
    }

    #[test]
    fn rejects_oversized_and_incomplete_messages() {
        let mut protocol = ProtocolMachine::default();
        assert_eq!(
            protocol.apply(Message::Hello { version: 99 }),
            Err(ProtocolError::Version)
        );
        protocol
            .apply(Message::Hello { version: 1 })
            .expect("hello");
        protocol
            .apply(Message::Authorize {
                session: SessionId(1),
            })
            .expect("authorize");
        protocol
            .apply(Message::BeginRun {
                run: RunId(2),
                action_count: 4,
            })
            .expect("begin");
        assert_eq!(
            protocol.apply(Message::Finish { run: RunId(2) }),
            Err(ProtocolError::InvalidState)
        );
        assert_eq!(
            protocol.apply(Message::Chunk {
                run: RunId(2),
                actions: vec![
                    KeyAction {
                        keycode: 30,
                        down: true
                    },
                    KeyAction {
                        keycode: 30,
                        down: false
                    },
                    KeyAction {
                        keycode: 31,
                        down: true
                    },
                    KeyAction {
                        keycode: 31,
                        down: false
                    },
                    KeyAction {
                        keycode: 32,
                        down: true
                    },
                    KeyAction {
                        keycode: 32,
                        down: false
                    }
                ],
            }),
            Err(ProtocolError::ActionCountMismatch)
        );
    }

    #[test]
    fn frames_round_trip_and_reject_unbalanced_chunks() {
        let message = Message::Chunk {
            run: RunId(9),
            actions: vec![
                KeyAction {
                    keycode: 30,
                    down: true,
                },
                KeyAction {
                    keycode: 30,
                    down: false,
                },
            ],
        };
        let frame = encode_frame(&message).expect("encode");
        assert_eq!(decode_frame(&frame).expect("decode"), message);
        assert_eq!(
            encode_frame(&Message::Chunk {
                run: RunId(9),
                actions: vec![KeyAction {
                    keycode: 30,
                    down: true
                }],
            }),
            Err(ProtocolError::UnbalancedChunk)
        );
    }

    #[test]
    fn revocation_and_disconnect_are_terminal_for_the_current_lease() {
        let mut protocol = ProtocolMachine::default();
        protocol
            .apply(Message::Hello { version: 1 })
            .expect("hello");
        protocol
            .apply(Message::Authorize {
                session: SessionId(4),
            })
            .expect("authorize");
        assert_eq!(protocol.revoke(), vec![HelperEvent::Revoked]);
        assert_eq!(
            protocol.apply(Message::BeginRun {
                run: RunId(1),
                action_count: 1,
            }),
            Err(ProtocolError::InvalidState)
        );
        protocol.disconnect();
        assert_eq!(protocol.state(), HelperState::Disconnected);
    }
}
