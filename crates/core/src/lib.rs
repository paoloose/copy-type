//! Pure lifecycle reducer for clipboard activation, confirmation, typing, and cleanup.

mod effect;
mod event;
mod run;
mod state;

pub use effect::{Effect, Notification};
pub use event::{
    ActivationFailure, CleanupResult, Event, InjectionFailure, InjectionResult, PreparedRun,
};
pub use run::{ActivationId, CommittedRun, PendingConfirmation, RunId, RunSnapshot};
pub use state::{Machine, State};
