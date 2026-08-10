use typing_copypaste_platform::SourceText;

use crate::{
    ActivationFailure, ActivationId, CleanupResult, CommittedRun, Effect, Event, InjectionResult,
    Notification, PendingConfirmation, PreparedRun, RunId,
};

/// The externally meaningful lifecycle state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    ReadingClipboard {
        activation_id: ActivationId,
        pending: Option<PendingConfirmation>,
    },
    Preparing {
        activation_id: ActivationId,
        source: SourceText,
        pending: Option<PendingConfirmation>,
    },
    PendingConfirmation(PendingConfirmation),
    WaitingForTriggerRelease(CommittedRun),
    Typing(CommittedRun),
    Stopping {
        run: CommittedRun,
        shutdown: bool,
        runtime_failure: bool,
    },
    WaitingForRearm {
        run_id: RunId,
    },
    BackendFailed,
    Terminated,
}

/// A pure state machine. Platform adapters supply events and execute its returned effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    state: State,
    next_run_id: u64,
    next_activation_id: u64,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Idle,
            next_run_id: 1,
            next_activation_id: 1,
        }
    }

    #[must_use]
    pub const fn state(&self) -> &State {
        &self.state
    }

    /// Reduces one platform event and returns all required side effects in execution order.
    pub fn reduce(&mut self, event: Event) -> Vec<Effect> {
        if matches!(event, Event::ShutdownRequested) {
            return self.begin_shutdown();
        }

        match (self.state.clone(), event) {
            (State::Idle, Event::ActivationObserved) => {
                let activation_id = self.next_activation();
                self.state = State::ReadingClipboard {
                    activation_id,
                    pending: None,
                };
                vec![Effect::ReadClipboard { activation_id }]
            }
            (State::PendingConfirmation(pending), Event::ActivationObserved) => {
                let activation_id = self.next_activation();
                self.state = State::ReadingClipboard {
                    activation_id,
                    pending: Some(pending),
                };
                vec![Effect::ReadClipboard { activation_id }]
            }
            (
                State::ReadingClipboard {
                    activation_id,
                    pending,
                },
                Event::ClipboardRead {
                    activation_id: event_id,
                    result,
                },
            ) if activation_id == event_id => {
                self.reduce_clipboard_read(activation_id, pending, result)
            }
            (
                State::Preparing {
                    activation_id,
                    source,
                    pending,
                },
                Event::PlanPrepared {
                    activation_id: event_id,
                    result,
                },
            ) if activation_id == event_id => self.reduce_plan_prepared(source, pending, result),
            (State::WaitingForTriggerRelease(run), Event::TriggerReleased { run_id })
                if run.id == run_id =>
            {
                self.state = State::Typing(run.clone());
                vec![Effect::BeginInjection { run_id: run.id }]
            }
            (State::WaitingForTriggerRelease(run), Event::ExternalKeyDown { run_id })
            | (State::Typing(run), Event::ExternalKeyDown { run_id })
                if run.id == run_id =>
            {
                self.begin_stopping(run, false, false, true)
            }
            (State::Typing(run), Event::ActivationObserved) => {
                // Pressing the activation chord again during typing cancels the
                // committed run. This is the permission-light cancellation path:
                // the Carbon hotkey callback fires without any Accessibility or
                // AppleEvents grant, so a second shortcut press always cancels
                // even when the any-key event observer is unavailable.
                self.begin_stopping(run, false, false, true)
            }
            (State::Typing(run), Event::InjectionFinished { run_id, result })
                if run.id == run_id =>
            {
                self.begin_stopping(
                    run,
                    false,
                    matches!(result, InjectionResult::Failed(_)),
                    false,
                )
            }
            (State::Stopping { run, .. }, Event::CleanupFinished { run_id, result })
                if run.id == run_id =>
            {
                self.finish_cleanup(result)
            }
            (State::WaitingForRearm { run_id }, Event::ShortcutRearmed { run_id: event_id })
                if run_id == event_id =>
            {
                self.state = State::Idle;
                Vec::new()
            }
            (State::BackendFailed | State::Terminated, _) => Vec::new(),
            (_, Event::BackendLost | Event::SessionRevoked) => self.reduce_backend_loss(),
            _ => Vec::new(),
        }
    }

    fn reduce_clipboard_read(
        &mut self,
        activation_id: ActivationId,
        pending: Option<PendingConfirmation>,
        result: Result<SourceText, ActivationFailure>,
    ) -> Vec<Effect> {
        match result {
            Ok(source) => {
                if let Some(pending) = pending.as_ref()
                    && pending.source != source
                {
                    self.state = State::Preparing {
                        activation_id,
                        source: source.clone(),
                        pending: None,
                    };
                    return vec![Effect::CompileAndPreflight {
                        activation_id,
                        source,
                    }];
                }

                self.state = State::Preparing {
                    activation_id,
                    source: source.clone(),
                    pending,
                };
                vec![Effect::CompileAndPreflight {
                    activation_id,
                    source,
                }]
            }
            Err(failure) => {
                self.state = State::Idle;
                vec![Effect::Notify(notification_for_activation_failure(failure))]
            }
        }
    }

    fn reduce_plan_prepared(
        &mut self,
        expected_source: SourceText,
        pending: Option<PendingConfirmation>,
        result: Result<PreparedRun, ActivationFailure>,
    ) -> Vec<Effect> {
        match result {
            Ok(prepared) if prepared.source() == &expected_source => {
                self.reduce_prepared_run(pending, prepared)
            }
            Err(failure) if pending.is_some() => {
                let pending = pending.expect("checked is_some");
                self.state = State::PendingConfirmation(pending);
                vec![Effect::Notify(notification_for_activation_failure(failure))]
            }
            Ok(_) if pending.is_some() => {
                let pending = pending.expect("checked is_some");
                self.state = State::PendingConfirmation(pending);
                vec![Effect::Notify(Notification::PreparationFailed(
                    ActivationFailure::InvalidClipboard,
                ))]
            }
            Err(failure) => {
                self.state = State::Idle;
                vec![Effect::Notify(notification_for_activation_failure(failure))]
            }
            Ok(_) => {
                self.state = State::Idle;
                vec![Effect::Notify(Notification::PreparationFailed(
                    ActivationFailure::InvalidClipboard,
                ))]
            }
        }
    }

    fn reduce_prepared_run(
        &mut self,
        pending: Option<PendingConfirmation>,
        prepared: PreparedRun,
    ) -> Vec<Effect> {
        if let Some(previous) = pending {
            let introduced_warning = prepared
                .warnings
                .reasons
                .iter()
                .any(|reason| !previous.shown_warnings.contains(reason));
            if introduced_warning {
                let next_pending = PendingConfirmation {
                    source: prepared.plan.source().clone(),
                    shown_warnings: prepared.warnings.reasons.clone(),
                };
                self.state = State::PendingConfirmation(next_pending);
                return vec![
                    Effect::ReleasePreparedPlan {
                        native_plan: prepared.native_plan,
                    },
                    Effect::Notify(Notification::ConfirmationRequired(prepared.warnings)),
                ];
            }

            return self.commit(prepared);
        }

        if prepared.warnings.reasons.is_empty() {
            self.commit(prepared)
        } else {
            let pending = PendingConfirmation {
                source: prepared.plan.source().clone(),
                shown_warnings: prepared.warnings.reasons.clone(),
            };
            self.state = State::PendingConfirmation(pending);
            vec![
                Effect::ReleasePreparedPlan {
                    native_plan: prepared.native_plan,
                },
                Effect::Notify(Notification::ConfirmationRequired(prepared.warnings)),
            ]
        }
    }

    fn commit(&mut self, prepared: PreparedRun) -> Vec<Effect> {
        let id = RunId(self.next_run_id);
        self.next_run_id = self.next_run_id.saturating_add(1);
        self.state = State::WaitingForTriggerRelease(CommittedRun {
            id,
            plan: prepared.plan,
            native_plan: prepared.native_plan,
            snapshot: prepared.snapshot,
        });
        vec![Effect::ArmCancellationObserver { run_id: id }]
    }

    fn begin_stopping(
        &mut self,
        run: CommittedRun,
        shutdown: bool,
        runtime_failure: bool,
        cancel_injection: bool,
    ) -> Vec<Effect> {
        self.state = State::Stopping {
            run: run.clone(),
            shutdown,
            runtime_failure,
        };
        let mut effects = Vec::with_capacity(3);
        if cancel_injection {
            effects.push(Effect::CancelInjection { run_id: run.id });
        }
        effects.extend([
            Effect::DisarmCancellationObserver { run_id: run.id },
            Effect::ReleaseSyntheticState { run_id: run.id },
        ]);
        effects
    }

    fn finish_cleanup(&mut self, result: CleanupResult) -> Vec<Effect> {
        let (shutdown, runtime_failure, run_id) = match &self.state {
            State::Stopping {
                run,
                shutdown,
                runtime_failure,
                ..
            } => (*shutdown, *runtime_failure, run.id),
            _ => return Vec::new(),
        };

        if result == CleanupResult::Failed {
            self.state = State::BackendFailed;
            return vec![Effect::Notify(Notification::RuntimeFailure)];
        }

        if shutdown {
            self.state = State::Terminated;
            vec![Effect::Exit]
        } else {
            self.state = State::WaitingForRearm { run_id };
            let mut effects = vec![Effect::ArmRearmObserver { run_id }];
            if runtime_failure {
                effects.push(Effect::Notify(Notification::RuntimeFailure));
            }
            effects
        }
    }

    fn reduce_backend_loss(&mut self) -> Vec<Effect> {
        match &self.state {
            State::Idle => {
                self.state = State::BackendFailed;
                vec![Effect::Notify(Notification::BackendUnavailable)]
            }
            State::PendingConfirmation(_) => {
                self.state = State::BackendFailed;
                vec![Effect::Notify(Notification::BackendUnavailable)]
            }
            State::ReadingClipboard { pending, .. } | State::Preparing { pending, .. } => {
                self.state = pending
                    .clone()
                    .map_or(State::Idle, State::PendingConfirmation);
                vec![Effect::Notify(Notification::BackendUnavailable)]
            }
            State::WaitingForTriggerRelease(run) | State::Typing(run) => {
                self.begin_stopping(run.clone(), false, true, true)
            }
            State::Stopping { .. }
            | State::WaitingForRearm { .. }
            | State::BackendFailed
            | State::Terminated => Vec::new(),
        }
    }

    fn begin_shutdown(&mut self) -> Vec<Effect> {
        match &self.state {
            State::Terminated | State::BackendFailed => Vec::new(),
            State::WaitingForTriggerRelease(run) | State::Typing(run) => {
                self.begin_stopping(run.clone(), true, false, true)
            }
            State::Stopping {
                run,
                runtime_failure,
                ..
            } => {
                self.state = State::Stopping {
                    run: run.clone(),
                    shutdown: true,
                    runtime_failure: *runtime_failure,
                };
                Vec::new()
            }
            _ => {
                self.state = State::Terminated;
                vec![Effect::Exit]
            }
        }
    }

    fn next_activation(&mut self) -> ActivationId {
        let id = ActivationId(self.next_activation_id);
        self.next_activation_id = self.next_activation_id.saturating_add(1);
        id
    }
}

fn notification_for_activation_failure(failure: ActivationFailure) -> Notification {
    match failure {
        ActivationFailure::ClipboardUnavailable | ActivationFailure::InvalidClipboard => {
            Notification::ClipboardUnavailable
        }
        ActivationFailure::ClipboardEmpty => Notification::ClipboardEmpty,
        ActivationFailure::UnsupportedPlan | ActivationFailure::BackendUnavailable => {
            Notification::PreparationFailed(failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use typing_copypaste_platform::{
        BackendId, LogicalAction, NativePlan, Shortcut, SourceText, TypingSpeed, WarningReason,
    };
    use typing_copypaste_text_plan::{OverrideRule, analyze_warnings, compile};

    use super::*;

    fn source(value: &str) -> SourceText {
        SourceText::from_canonical(value.to_owned()).expect("canonical test source")
    }

    fn prepared(value: &str) -> PreparedRun {
        let plan = compile(value, &OverrideRule::defaults()).expect("valid test plan");
        let warnings = analyze_warnings(&plan, TypingSpeed::Unthrottled).expect("valid speed");
        PreparedRun {
            plan,
            warnings,
            native_plan: NativePlan(1),
            snapshot: crate::RunSnapshot {
                shortcut: Shortcut::default_activation(),
                speed: TypingSpeed::Unthrottled,
                backend: BackendId::new("test"),
            },
        }
    }

    fn complete_first_activation(machine: &mut Machine, value: &str) -> ActivationId {
        let activation_id = ActivationId(machine.next_activation_id);
        assert_eq!(
            machine.reduce(Event::ActivationObserved),
            vec![Effect::ReadClipboard { activation_id }]
        );
        assert!(matches!(
            machine
                .reduce(Event::ClipboardRead {
                    activation_id,
                    result: Ok(source(value)),
                })
                .as_slice(),
            [Effect::CompileAndPreflight { .. }]
        ));
        activation_id
    }

    #[test]
    fn ordinary_activation_commits_only_after_full_preflight_then_waits_for_release() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "text");

        assert_eq!(
            machine.reduce(Event::PlanPrepared {
                activation_id,
                result: Ok(prepared("text")),
            }),
            vec![Effect::ArmCancellationObserver { run_id: RunId(1) }]
        );
        assert!(matches!(
            machine.state(),
            State::WaitingForTriggerRelease(_)
        ));

        assert_eq!(
            machine.reduce(Event::TriggerReleased { run_id: RunId(1) }),
            vec![Effect::BeginInjection { run_id: RunId(1) }]
        );
        assert!(matches!(machine.state(), State::Typing(_)));
    }

    #[test]
    fn preflight_failure_never_starts_injection() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "text");

        assert_eq!(
            machine.reduce(Event::PlanPrepared {
                activation_id,
                result: Err(ActivationFailure::UnsupportedPlan),
            }),
            vec![Effect::Notify(Notification::PreparationFailed(
                ActivationFailure::UnsupportedPlan
            ))]
        );
        assert_eq!(machine.state(), &State::Idle);
    }

    #[test]
    fn newline_confirmation_requires_an_identical_second_snapshot() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "first\nsecond");

        let warning_effects = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("first\nsecond")),
        });
        assert!(matches!(
            warning_effects.as_slice(),
            [
                Effect::ReleasePreparedPlan { .. },
                Effect::Notify(Notification::ConfirmationRequired(analysis))
            ]
                if analysis.reasons == vec![WarningReason::SourceContainsNewlines { count: 1 }]
        ));
        assert!(matches!(machine.state(), State::PendingConfirmation(_)));

        assert_eq!(
            machine.reduce(Event::ActivationObserved),
            vec![Effect::ReadClipboard {
                activation_id: ActivationId(2)
            }]
        );
        assert!(matches!(
            machine
                .reduce(Event::ClipboardRead {
                    activation_id: ActivationId(2),
                    result: Ok(source("changed")),
                })
                .as_slice(),
            [Effect::CompileAndPreflight { .. }]
        ));
        assert!(matches!(
            machine.state(),
            State::Preparing { pending: None, .. }
        ));
    }

    #[test]
    fn matching_second_confirmation_is_consumed_by_one_committed_run() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "first\nsecond");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("first\nsecond")),
        });

        assert_eq!(
            machine.reduce(Event::ActivationObserved),
            vec![Effect::ReadClipboard {
                activation_id: ActivationId(2)
            }]
        );
        let _ = machine.reduce(Event::ClipboardRead {
            activation_id: ActivationId(2),
            result: Ok(source("first\nsecond")),
        });
        assert_eq!(
            machine.reduce(Event::PlanPrepared {
                activation_id: ActivationId(2),
                result: Ok(prepared("first\nsecond")),
            }),
            vec![Effect::ArmCancellationObserver { run_id: RunId(1) }]
        );
        assert!(matches!(
            machine.state(),
            State::WaitingForTriggerRelease(_)
        ));
    }

    #[test]
    fn pending_confirmation_survives_repreflight_failure() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "first\nsecond");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("first\nsecond")),
        });

        let _ = machine.reduce(Event::ActivationObserved);
        let _ = machine.reduce(Event::ClipboardRead {
            activation_id: ActivationId(2),
            result: Ok(source("first\nsecond")),
        });
        assert_eq!(
            machine.reduce(Event::PlanPrepared {
                activation_id: ActivationId(2),
                result: Err(ActivationFailure::BackendUnavailable),
            }),
            vec![Effect::Notify(Notification::PreparationFailed(
                ActivationFailure::BackendUnavailable
            ))]
        );
        assert!(matches!(machine.state(), State::PendingConfirmation(_)));
    }

    #[test]
    fn cancellation_before_injection_stops_silently_and_requires_rearm() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "text");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("text")),
        });

        assert_eq!(
            machine.reduce(Event::ExternalKeyDown { run_id: RunId(1) }),
            vec![
                Effect::CancelInjection { run_id: RunId(1) },
                Effect::DisarmCancellationObserver { run_id: RunId(1) },
                Effect::ReleaseSyntheticState { run_id: RunId(1) },
            ]
        );
        assert!(matches!(machine.state(), State::Stopping { .. }));
        assert!(
            machine.reduce(Event::CleanupFinished {
                run_id: RunId(1),
                result: CleanupResult::Complete,
            }) == vec![Effect::ArmRearmObserver { run_id: RunId(1) }]
        );
        assert_eq!(
            machine.state(),
            &State::WaitingForRearm { run_id: RunId(1) }
        );
        assert!(machine.reduce(Event::ActivationObserved).is_empty());
        assert!(
            machine
                .reduce(Event::ShortcutRearmed { run_id: RunId(1) })
                .is_empty()
        );
        assert_eq!(machine.state(), &State::Idle);
    }

    #[test]
    fn stale_asynchronous_callbacks_cannot_affect_a_rearmed_machine() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "first");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("first")),
        });
        let _ = machine.reduce(Event::ExternalKeyDown { run_id: RunId(1) });
        let _ = machine.reduce(Event::CleanupFinished {
            run_id: RunId(1),
            result: CleanupResult::Complete,
        });
        let _ = machine.reduce(Event::ShortcutRearmed { run_id: RunId(1) });

        let activation_id = complete_first_activation(&mut machine, "second");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("second")),
        });

        assert!(
            machine
                .reduce(Event::TriggerReleased { run_id: RunId(1) })
                .is_empty()
        );
        assert!(
            matches!(machine.state(), State::WaitingForTriggerRelease(run) if run.id == RunId(2))
        );
    }

    #[test]
    fn runtime_failure_releases_every_owned_synthetic_key_and_notifies_nothing_on_cancellation() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "text");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("text")),
        });
        let _ = machine.reduce(Event::TriggerReleased { run_id: RunId(1) });

        let effects = machine.reduce(Event::InjectionFinished {
            run_id: RunId(1),
            result: InjectionResult::Failed(crate::InjectionFailure::BackendError),
        });
        assert_eq!(
            effects,
            vec![
                Effect::DisarmCancellationObserver { run_id: RunId(1) },
                Effect::ReleaseSyntheticState { run_id: RunId(1) },
            ]
        );
        assert_eq!(
            machine.reduce(Event::CleanupFinished {
                run_id: RunId(1),
                result: CleanupResult::Complete,
            }),
            vec![
                Effect::ArmRearmObserver { run_id: RunId(1) },
                Effect::Notify(Notification::RuntimeFailure),
            ]
        );

        let mut cancelled = Machine::new();
        let activation_id = complete_first_activation(&mut cancelled, "text");
        let _ = cancelled.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("text")),
        });
        let _ = cancelled.reduce(Event::TriggerReleased { run_id: RunId(1) });
        let cancellation_effects = cancelled.reduce(Event::ExternalKeyDown { run_id: RunId(1) });
        assert!(
            !cancellation_effects
                .iter()
                .any(|effect| matches!(effect, Effect::Notify(_)))
        );
    }

    #[test]
    fn shutdown_cleans_an_active_run_before_exiting() {
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "text");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(prepared("text")),
        });

        assert!(matches!(
            machine.reduce(Event::ShutdownRequested).as_slice(),
            [
                Effect::CancelInjection { .. },
                Effect::DisarmCancellationObserver { .. },
                Effect::ReleaseSyntheticState { .. },
            ]
        ));
        assert_eq!(
            machine.reduce(Event::CleanupFinished {
                run_id: RunId(1),
                result: CleanupResult::Complete,
            }),
            vec![Effect::Exit]
        );
        assert_eq!(machine.state(), &State::Terminated);
    }

    #[test]
    fn prepared_plan_is_immutable_after_the_clipboard_changes() {
        let original = prepared("original");
        let mut machine = Machine::new();
        let activation_id = complete_first_activation(&mut machine, "original");
        let _ = machine.reduce(Event::PlanPrepared {
            activation_id,
            result: Ok(original),
        });

        let State::WaitingForTriggerRelease(run) = machine.state() else {
            panic!("run should be committed");
        };
        assert_eq!(
            run.plan.actions(),
            [
                LogicalAction::TextScalar('o'),
                LogicalAction::TextScalar('r'),
                LogicalAction::TextScalar('i'),
                LogicalAction::TextScalar('g'),
                LogicalAction::TextScalar('i'),
                LogicalAction::TextScalar('n'),
                LogicalAction::TextScalar('a'),
                LogicalAction::TextScalar('l'),
            ]
        );
    }
}
