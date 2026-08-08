use typing_copypaste_platform::{
    BackendId, NativePlan, Shortcut, SourceText, TypingSpeed, WarningReason,
};
use typing_copypaste_text_plan::CompiledPlan;

/// Monotonically increasing identifier that lets an adapter discard stale asynchronous work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RunId(pub u64);

/// Identifier for one activation/preparation request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActivationId(pub u64);

/// An approved source snapshot waiting for exactly one confirmation activation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingConfirmation {
    pub source: SourceText,
    pub shown_warnings: Vec<WarningReason>,
}

/// A fully compiled and preflighted plan that may begin after the trigger is released.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedRun {
    pub id: RunId,
    pub plan: CompiledPlan,
    pub native_plan: NativePlan,
    pub snapshot: RunSnapshot,
}

/// Immutable settings and backend identity captured when a run is committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSnapshot {
    pub shortcut: Shortcut,
    pub speed: TypingSpeed,
    pub backend: BackendId,
}
