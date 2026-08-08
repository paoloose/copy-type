//! Platform-neutral units and capability types.

pub mod action;
pub mod backend;
pub mod capability;
pub mod error;

pub use action::{
    KeyChord, LogicalAction, LogicalKey, MAX_CLIPBOARD_BYTES, MAX_COMPILED_ACTIONS,
    MAX_OVERRIDE_RULES, MAX_RULE_REPLACEMENT_ACTIONS, MAX_SOURCE_SCALARS, MAX_TOKEN_SCALARS,
    Modifiers, Shortcut, ShortcutKey, SourceText, TypingSpeed, WarningReason,
};
pub use backend::{
    BackendError, BackendServices, BatchInjector, CancellationToken, InjectionBatch,
    InjectionOutcome, NativePlan, PlatformBackend, PreflightFailure, inject_plan,
    inject_plan_paced,
};
pub use capability::{BackendId, BackendReadiness};
pub use error::{LimitKind, ValidationError};
