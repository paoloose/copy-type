use typing_copypaste_platform::SourceText;
use typing_copypaste_text_plan::WarningAnalysis;

use crate::{ActivationFailure, ActivationId, RunId};

/// Work requested by the pure reducer. The application executes these effects asynchronously.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    ReadClipboard {
        activation_id: ActivationId,
    },
    CompileAndPreflight {
        activation_id: ActivationId,
        source: SourceText,
    },
    ArmCancellationObserver {
        run_id: RunId,
    },
    DisarmCancellationObserver {
        run_id: RunId,
    },
    BeginInjection {
        run_id: RunId,
    },
    CancelInjection {
        run_id: RunId,
    },
    ReleaseSyntheticState {
        run_id: RunId,
    },
    ReleasePreparedPlan {
        native_plan: typing_copypaste_platform::NativePlan,
    },
    ArmRearmObserver {
        run_id: RunId,
    },
    Notify(Notification),
    Exit,
}

/// Focus-preserving feedback that never contains source or plan contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notification {
    ClipboardUnavailable,
    ClipboardEmpty,
    PreparationFailed(ActivationFailure),
    ConfirmationRequired(WarningAnalysis),
    RuntimeFailure,
    BackendUnavailable,
}
