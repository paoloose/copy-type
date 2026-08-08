use typing_copypaste_platform::SourceText;
use typing_copypaste_text_plan::{CompiledPlan, WarningAnalysis};

use crate::{ActivationId, RunId};

/// Expected failure categories that are safe to surface to a user without source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivationFailure {
    ClipboardUnavailable,
    ClipboardEmpty,
    InvalidClipboard,
    UnsupportedPlan,
    BackendUnavailable,
}

/// Runtime injection failure categories. Earlier input may have reached the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InjectionFailure {
    BackendError,
    LayoutChanged,
    TargetChanged,
    ObserverLost,
}

/// Terminal state reported by an injector batch worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InjectionResult {
    Completed,
    Cancelled,
    Failed(InjectionFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupResult {
    Complete,
    Failed,
}

/// A successful, atomically preflighted plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedRun {
    pub plan: CompiledPlan,
    pub warnings: WarningAnalysis,
    pub native_plan: typing_copypaste_platform::NativePlan,
    pub snapshot: crate::RunSnapshot,
}

impl PreparedRun {
    #[must_use]
    pub fn source(&self) -> &SourceText {
        self.plan.source()
    }
}

/// Inputs to the pure lifecycle reducer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    ActivationObserved,
    ClipboardRead {
        activation_id: ActivationId,
        result: Result<SourceText, ActivationFailure>,
    },
    PlanPrepared {
        activation_id: ActivationId,
        result: Result<PreparedRun, ActivationFailure>,
    },
    TriggerReleased {
        run_id: RunId,
    },
    ExternalKeyDown {
        run_id: RunId,
    },
    InjectionFinished {
        run_id: RunId,
        result: InjectionResult,
    },
    CleanupFinished {
        run_id: RunId,
        result: CleanupResult,
    },
    ShortcutRearmed {
        run_id: RunId,
    },
    BackendLost,
    SessionRevoked,
    ShutdownRequested,
}
