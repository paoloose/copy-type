use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use thiserror::Error;

use crate::{BackendId, BackendReadiness, LogicalAction, Shortcut};

/// Opaque handle for the exact native plan produced by a successful preflight.
/// The adapter owns the actual native data and must not rebuild it during injection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NativePlan(pub u64);

/// A bounded native submission result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InjectionBatch {
    pub submitted_actions: usize,
    pub finished: bool,
}

/// Terminal result of the bounded injection driver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InjectionOutcome {
    Completed {
        submitted_actions: usize,
    },
    Cancelled {
        submitted_actions: usize,
    },
    Failed {
        submitted_actions: usize,
        error: BackendError,
    },
}

/// Shared cancellation state checked by injection workers between bounded batches.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// User-visible preparation failures that do not contain clipboard contents.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum PreflightFailure {
    #[error("literal text is not exactly representable by the active backend")]
    UnsupportedText,
    #[error("the requested key chord is not supported by the active backend")]
    UnsupportedChord,
    #[error("required backend permission is unavailable")]
    PermissionDenied,
    #[error("the backend keymap could not be proven stable")]
    KeymapUnavailable,
}

/// Native backend errors after preparation has started.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum BackendError {
    #[error("backend is unavailable")]
    Unavailable,
    #[error("native event submission failed")]
    SubmissionFailed,
    #[error("synthetic key cleanup failed")]
    CleanupFailed,
    #[error("external input observer stopped")]
    ObserverLost,
    #[error("injection batch size must be greater than zero")]
    InvalidBatchSize,
    #[error("backend returned an invalid injection batch")]
    InvalidBatch,
    #[error("accessibility permission to post events is not granted")]
    PermissionRequired,
}

/// Independently reported platform services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendServices {
    pub activation: BackendReadiness,
    pub clipboard: BackendReadiness,
    pub literal_injection: BackendReadiness,
    pub chord_injection: BackendReadiness,
    pub cancellation_observer: BackendReadiness,
}

/// Native adapter boundary. Implementations own native plans and exact cleanup state.
pub trait PlatformBackend {
    fn id(&self) -> &BackendId;
    fn services(&self) -> BackendServices;
    fn register_shortcut(&mut self, shortcut: Shortcut) -> Result<(), BackendError>;
    fn read_clipboard(&mut self) -> Result<String, BackendError>;
    fn preflight(&mut self, actions: &[LogicalAction]) -> Result<NativePlan, PreflightFailure>;
    fn inject_batch(
        &mut self,
        plan: NativePlan,
        start: usize,
        max_actions: usize,
        cancellation: &CancellationToken,
    ) -> Result<InjectionBatch, BackendError>;
    fn cancel_injection(&mut self, plan: NativePlan);
    fn release_synthetic_state(&mut self, plan: NativePlan) -> Result<(), BackendError>;
}

/// Minimal worker-side contract for a preflighted native plan.
pub trait BatchInjector {
    fn inject_batch(
        &mut self,
        plan: NativePlan,
        start: usize,
        max_actions: usize,
        cancellation: &CancellationToken,
    ) -> Result<InjectionBatch, BackendError>;
    fn cancel_injection(&mut self, plan: NativePlan);
}

impl<T: PlatformBackend> BatchInjector for T {
    fn inject_batch(
        &mut self,
        plan: NativePlan,
        start: usize,
        max_actions: usize,
        cancellation: &CancellationToken,
    ) -> Result<InjectionBatch, BackendError> {
        PlatformBackend::inject_batch(self, plan, start, max_actions, cancellation)
    }

    fn cancel_injection(&mut self, plan: NativePlan) {
        PlatformBackend::cancel_injection(self, plan);
    }
}

/// Runs a preflighted native plan without re-expanding or re-preflighting it.
/// The backend is called only in bounded batches and cancellation is checked between batches.
pub fn inject_plan<B: BatchInjector>(
    backend: &mut B,
    plan: NativePlan,
    action_count: usize,
    max_batch: usize,
    cancellation: &CancellationToken,
) -> InjectionOutcome {
    inject_plan_paced(backend, plan, action_count, max_batch, cancellation, None)
}

pub fn inject_plan_paced<B: BatchInjector>(
    backend: &mut B,
    plan: NativePlan,
    action_count: usize,
    max_batch: usize,
    cancellation: &CancellationToken,
    action_interval: Option<Duration>,
) -> InjectionOutcome {
    if max_batch == 0 {
        return InjectionOutcome::Failed {
            submitted_actions: 0,
            error: BackendError::InvalidBatchSize,
        };
    }

    let mut submitted_actions = 0;
    while submitted_actions < action_count {
        if cancellation.is_cancelled() {
            backend.cancel_injection(plan);
            return InjectionOutcome::Cancelled { submitted_actions };
        }

        let remaining = action_count - submitted_actions;
        let requested = remaining.min(max_batch);
        let batch = match backend.inject_batch(plan, submitted_actions, requested, cancellation) {
            Ok(batch) => batch,
            Err(error) => {
                backend.cancel_injection(plan);
                return InjectionOutcome::Failed {
                    submitted_actions,
                    error,
                };
            }
        };

        if batch.submitted_actions == 0 || batch.submitted_actions > requested {
            return InjectionOutcome::Failed {
                submitted_actions,
                error: BackendError::InvalidBatch,
            };
        }

        submitted_actions += batch.submitted_actions;
        if batch.finished != (submitted_actions == action_count) {
            return InjectionOutcome::Failed {
                submitted_actions,
                error: BackendError::InvalidBatch,
            };
        }
        if let Some(interval) = action_interval
            && submitted_actions < action_count
        {
            let deadline =
                std::time::Instant::now() + interval.saturating_mul(batch.submitted_actions as u32);
            while std::time::Instant::now() < deadline {
                if cancellation.is_cancelled() {
                    backend.cancel_injection(plan);
                    return InjectionOutcome::Cancelled { submitted_actions };
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    InjectionOutcome::Completed { submitted_actions }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BackendId, BackendReadiness, KeyChord, LogicalAction, LogicalKey, Modifiers, Shortcut,
    };

    struct FakeBackend {
        injected: Vec<(usize, usize)>,
        fail_preflight: bool,
        cancel_calls: usize,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                injected: Vec::new(),
                fail_preflight: false,
                cancel_calls: 0,
            }
        }
    }

    impl PlatformBackend for FakeBackend {
        fn id(&self) -> &BackendId {
            static ID: std::sync::OnceLock<BackendId> = std::sync::OnceLock::new();
            ID.get_or_init(|| BackendId::new("fake"))
        }

        fn services(&self) -> BackendServices {
            BackendServices {
                activation: BackendReadiness::Ready,
                clipboard: BackendReadiness::Ready,
                literal_injection: BackendReadiness::Ready,
                chord_injection: BackendReadiness::Ready,
                cancellation_observer: BackendReadiness::Ready,
            }
        }

        fn register_shortcut(&mut self, _shortcut: Shortcut) -> Result<(), BackendError> {
            Ok(())
        }

        fn read_clipboard(&mut self) -> Result<String, BackendError> {
            Ok("fake".to_owned())
        }

        fn preflight(
            &mut self,
            _actions: &[LogicalAction],
        ) -> Result<NativePlan, PreflightFailure> {
            if self.fail_preflight {
                Err(PreflightFailure::UnsupportedText)
            } else {
                Ok(NativePlan(42))
            }
        }

        fn inject_batch(
            &mut self,
            _plan: NativePlan,
            start: usize,
            max_actions: usize,
            _cancellation: &CancellationToken,
        ) -> Result<InjectionBatch, BackendError> {
            self.injected.push((start, max_actions));
            Ok(InjectionBatch {
                submitted_actions: max_actions,
                finished: start + max_actions == 10,
            })
        }

        fn cancel_injection(&mut self, _plan: NativePlan) {
            self.cancel_calls += 1;
        }

        fn release_synthetic_state(&mut self, _plan: NativePlan) -> Result<(), BackendError> {
            Ok(())
        }
    }

    fn actions() -> Vec<LogicalAction> {
        vec![
            LogicalAction::TextScalar('a'),
            LogicalAction::Chord(KeyChord::new(Modifiers::default(), LogicalKey::Enter)),
        ]
    }

    #[test]
    fn injection_uses_only_the_preflighted_native_plan_and_bounded_batches() {
        let mut backend = FakeBackend::new();
        let plan = backend
            .preflight(&actions())
            .expect("preflight should pass");
        let token = CancellationToken::new();

        assert_eq!(
            inject_plan(&mut backend, plan, 10, 3, &token),
            InjectionOutcome::Completed {
                submitted_actions: 10
            }
        );
        assert_eq!(backend.injected, vec![(0, 3), (3, 3), (6, 3), (9, 1)]);
    }

    #[test]
    fn cancellation_before_the_first_batch_emits_no_native_events() {
        let mut backend = FakeBackend::new();
        let token = CancellationToken::new();
        token.cancel();

        assert_eq!(
            inject_plan(&mut backend, NativePlan(42), 10, 3, &token),
            InjectionOutcome::Cancelled {
                submitted_actions: 0
            }
        );
        assert!(backend.injected.is_empty());
        assert_eq!(backend.cancel_calls, 1);
    }

    #[test]
    fn invalid_batch_reports_failure_instead_of_looping() {
        let mut backend = FakeBackend::new();
        assert!(matches!(
            inject_plan(
                &mut backend,
                NativePlan(42),
                1,
                0,
                &CancellationToken::new()
            ),
            InjectionOutcome::Failed {
                error: BackendError::InvalidBatchSize,
                ..
            }
        ));
    }
}
