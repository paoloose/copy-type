use thiserror::Error;

/// The bounded resource that failed validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    ClipboardBytes,
    SourceScalars,
    CompiledActions,
    OverrideRules,
    RuleSourceScalars,
    RuleReplacementActions,
}

/// Validation failures shared by pure domain crates.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("source text is empty")]
    EmptySource,
    #[error("source text contains an embedded NUL")]
    EmbeddedNul,
    #[error("line endings must be canonicalized before creating SourceText")]
    NonCanonicalLineEnding,
    #[error("{kind:?} exceeds the maximum of {limit}")]
    LimitExceeded { kind: LimitKind, limit: usize },
    #[error("function key F{number} is outside the portable F1 through F24 range")]
    UnsupportedFunctionKey { number: u16 },
    #[error("paced speed {rate} must be between 1 and 1000 actions per second")]
    InvalidPacedSpeed { rate: u16 },
}
