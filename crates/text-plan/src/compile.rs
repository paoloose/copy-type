use std::{collections::BTreeMap, fmt};

use thiserror::Error;
use typing_copypaste_platform::{
    LogicalAction, MAX_CLIPBOARD_BYTES, MAX_COMPILED_ACTIONS, MAX_OVERRIDE_RULES,
    MAX_RULE_REPLACEMENT_ACTIONS, MAX_TOKEN_SCALARS, SourceText, TypingSpeed, ValidationError,
    WarningReason,
};

use crate::{OverrideRule, canonicalize_line_endings};

/// The compiled, immutable source snapshot and output actions for one activation.
#[derive(Clone, PartialEq, Eq)]
pub struct CompiledPlan {
    source: SourceText,
    actions: Vec<LogicalAction>,
    source_newline_count: usize,
}

impl fmt::Debug for CompiledPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledPlan")
            .field("source_scalar_count", &self.source.scalar_count())
            .field("action_count", &self.actions.len())
            .field("source_newline_count", &self.source_newline_count)
            .finish()
    }
}

impl CompiledPlan {
    #[must_use]
    pub fn source(&self) -> &SourceText {
        &self.source
    }

    #[must_use]
    pub fn actions(&self) -> &[LogicalAction] {
        &self.actions
    }

    #[must_use]
    pub fn source_newline_count(&self) -> usize {
        self.source_newline_count
    }
}

/// Counts used for user confirmation messaging without exposing source contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarningAnalysis {
    pub source_scalar_count: usize,
    pub source_newline_count: usize,
    pub action_count: usize,
    pub reasons: Vec<WarningReason>,
}

/// Planner validation failure. None of these failures produce a partial plan.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum PlanError {
    #[error(transparent)]
    Validation(#[from] ValidationError),
    #[error("clipboard text is empty")]
    EmptySource,
    #[error("override rule {id:?} has an empty source token")]
    EmptyRuleSource { id: String },
    #[error("override rule {id:?} has an empty replacement")]
    EmptyRuleReplacement { id: String },
    #[error(
        "override source token {token:?} is duplicated by rules {first_id:?} and {second_id:?}"
    )]
    DuplicateRuleSource {
        token: String,
        first_id: String,
        second_id: String,
    },
}

/// Compiles one clipboard value with deterministic, longest-prefix override matching.
pub fn compile(source: &str, rules: &[OverrideRule]) -> Result<CompiledPlan, PlanError> {
    if source.len() > MAX_CLIPBOARD_BYTES {
        return Err(ValidationError::LimitExceeded {
            kind: typing_copypaste_platform::LimitKind::ClipboardBytes,
            limit: MAX_CLIPBOARD_BYTES,
        }
        .into());
    }
    if rules.len() > MAX_OVERRIDE_RULES {
        return Err(ValidationError::LimitExceeded {
            kind: typing_copypaste_platform::LimitKind::OverrideRules,
            limit: MAX_OVERRIDE_RULES,
        }
        .into());
    }

    let source = SourceText::from_canonical(canonicalize_line_endings(source))?;
    if source.as_str().is_empty() {
        return Err(PlanError::EmptySource);
    }

    let matcher = Matcher::build(rules)?;
    let source_scalars: Vec<char> = source.as_str().chars().collect();
    let source_newline_count = source_scalars
        .iter()
        .filter(|&&scalar| scalar == '\n')
        .count();
    let mut actions = Vec::with_capacity(source_scalars.len());
    let mut position = 0;

    while position < source_scalars.len() {
        if let Some((rule_index, scalar_len)) = matcher.longest_match(&source_scalars, position) {
            let replacement = &matcher.rules[rule_index].replacement;
            append_actions(&mut actions, replacement)?;
            position += scalar_len;
        } else {
            append_actions(
                &mut actions,
                &[LogicalAction::TextScalar(source_scalars[position])],
            )?;
            position += 1;
        }
    }

    Ok(CompiledPlan {
        source,
        actions,
        source_newline_count,
    })
}

/// Computes whether a compiled source requires second-shortcut confirmation.
pub fn analyze_warnings(
    plan: &CompiledPlan,
    speed: TypingSpeed,
) -> Result<WarningAnalysis, PlanError> {
    let source_scalar_count = plan.source().scalar_count();
    let action_count = plan.actions().len();
    let mut reasons = Vec::new();
    let special_character_count = plan
        .source()
        .as_str()
        .chars()
        .filter(|&scalar| scalar != '\n' && (!scalar.is_ascii() || scalar.is_control()))
        .count();

    if plan.source_newline_count() > 0 {
        reasons.push(WarningReason::SourceContainsNewlines {
            count: plan.source_newline_count(),
        });
    }
    if special_character_count > 0 {
        reasons.push(WarningReason::SourceContainsSpecialCharacters {
            count: special_character_count,
        });
    }

    match speed.actions_per_second()? {
        None => {
            if source_scalar_count.max(action_count) > 5_000 {
                reasons.push(WarningReason::LongUnthrottledRun { action_count });
            }
        }
        Some(actions_per_second) => {
            if action_count > usize::from(actions_per_second) * 10 {
                reasons.push(WarningReason::LongPacedRun {
                    action_count,
                    actions_per_second,
                });
            }
        }
    }

    Ok(WarningAnalysis {
        source_scalar_count,
        source_newline_count: plan.source_newline_count(),
        action_count,
        reasons,
    })
}

fn append_actions(
    destination: &mut Vec<LogicalAction>,
    addition: &[LogicalAction],
) -> Result<(), PlanError> {
    let Some(action_count) = destination.len().checked_add(addition.len()) else {
        return Err(ValidationError::LimitExceeded {
            kind: typing_copypaste_platform::LimitKind::CompiledActions,
            limit: MAX_COMPILED_ACTIONS,
        }
        .into());
    };
    if action_count > MAX_COMPILED_ACTIONS {
        return Err(ValidationError::LimitExceeded {
            kind: typing_copypaste_platform::LimitKind::CompiledActions,
            limit: MAX_COMPILED_ACTIONS,
        }
        .into());
    }

    destination.extend_from_slice(addition);
    Ok(())
}

struct Matcher<'a> {
    nodes: Vec<TrieNode>,
    rules: &'a [OverrideRule],
}

impl<'a> Matcher<'a> {
    fn build(rules: &'a [OverrideRule]) -> Result<Self, PlanError> {
        let mut nodes = vec![TrieNode::default()];
        let mut seen_sources = BTreeMap::new();

        for (rule_index, rule) in rules.iter().enumerate() {
            let source = canonicalize_line_endings(&rule.source);
            let source_scalar_count = source.chars().count();
            if source_scalar_count == 0 {
                return Err(PlanError::EmptyRuleSource {
                    id: rule.id.clone(),
                });
            }
            if source_scalar_count > MAX_TOKEN_SCALARS {
                return Err(ValidationError::LimitExceeded {
                    kind: typing_copypaste_platform::LimitKind::RuleSourceScalars,
                    limit: MAX_TOKEN_SCALARS,
                }
                .into());
            }
            if rule.replacement.is_empty() {
                return Err(PlanError::EmptyRuleReplacement {
                    id: rule.id.clone(),
                });
            }
            if rule.replacement.len() > MAX_RULE_REPLACEMENT_ACTIONS {
                return Err(ValidationError::LimitExceeded {
                    kind: typing_copypaste_platform::LimitKind::RuleReplacementActions,
                    limit: MAX_RULE_REPLACEMENT_ACTIONS,
                }
                .into());
            }
            if let Some(first_rule_index) = seen_sources.insert(source.clone(), rule_index) {
                return Err(PlanError::DuplicateRuleSource {
                    token: source,
                    first_id: rules[first_rule_index].id.clone(),
                    second_id: rule.id.clone(),
                });
            }

            let mut node_index = 0;
            for scalar in source.chars() {
                let next_node = match nodes[node_index].children.get(&scalar) {
                    Some(&next_node) => next_node,
                    None => {
                        let next_node = nodes.len();
                        nodes.push(TrieNode::default());
                        nodes[node_index].children.insert(scalar, next_node);
                        next_node
                    }
                };
                node_index = next_node;
            }
            nodes[node_index].rule_index = Some(rule_index);
        }

        Ok(Self { nodes, rules })
    }

    fn longest_match(&self, source: &[char], start: usize) -> Option<(usize, usize)> {
        let mut node_index = 0;
        let mut match_result = None;

        for (offset, scalar) in source[start..].iter().enumerate() {
            let Some(&next_node) = self.nodes[node_index].children.get(scalar) else {
                break;
            };
            node_index = next_node;
            if let Some(rule_index) = self.nodes[node_index].rule_index {
                match_result = Some((rule_index, offset + 1));
            }
        }

        match_result
    }
}

#[derive(Default)]
struct TrieNode {
    children: BTreeMap<char, usize>,
    rule_index: Option<usize>,
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use typing_copypaste_platform::{KeyChord, LogicalKey, Modifiers};

    use super::*;

    fn text_actions(text: &str) -> Vec<LogicalAction> {
        text.chars().map(LogicalAction::TextScalar).collect()
    }

    #[test]
    fn canonicalizes_clipboard_line_endings_before_matching_rules() {
        let rules = [OverrideRule::new("newline", "\n", text_actions("/"))];

        let plan = compile("a\r\nb\rc\nd", &rules).expect("valid plan");

        assert_eq!(plan.source().as_str(), "a\nb\nc\nd");
        assert_eq!(plan.actions(), text_actions("a/b/c/d"));
    }

    #[test]
    fn preserves_unicode_without_normalization() {
        let input = "e\u{301}😀";
        let plan = compile(input, &[]).expect("valid plan");

        assert_eq!(plan.actions(), text_actions(input));
    }

    #[test]
    fn compiled_plan_debug_output_does_not_expose_source_or_actions() {
        let plan = compile("sensitive clipboard", &[]).expect("valid plan");

        assert!(!format!("{plan:?}").contains("sensitive"));
        assert!(!format!("{plan:?}").contains("clipboard"));
    }

    #[test]
    fn selects_the_longest_matching_source_token() {
        let rules = [
            OverrideRule::new("short", "ab", text_actions("X")),
            OverrideRule::new("long", "abc", text_actions("Y")),
        ];

        let plan = compile("abcd", &rules).expect("valid plan");

        assert_eq!(plan.actions(), text_actions("Yd"));
    }

    #[test]
    fn rejects_duplicate_sources_after_line_ending_canonicalization() {
        let rules = [
            OverrideRule::new("first", "\r\n", text_actions("x")),
            OverrideRule::new("second", "\n", text_actions("y")),
        ];

        assert!(matches!(
            compile("value", &rules),
            Err(PlanError::DuplicateRuleSource { .. })
        ));
    }

    #[test]
    fn does_not_rescan_replacement_output() {
        let rules = [
            OverrideRule::new("first", "a", text_actions("b")),
            OverrideRule::new("second", "b", text_actions("c")),
        ];

        let plan = compile("a", &rules).expect("valid plan");

        assert_eq!(plan.actions(), text_actions("b"));
    }

    #[test]
    fn default_rules_map_tab_to_space_and_newline_to_enter() {
        let rules = OverrideRule::defaults();

        let plan = compile("a\tb\nc", &rules).expect("valid plan");

        assert_eq!(
            plan.actions(),
            [
                LogicalAction::TextScalar('a'),
                LogicalAction::TextScalar(' '),
                LogicalAction::TextScalar('b'),
                LogicalAction::Chord(KeyChord::new(Modifiers::default(), LogicalKey::Enter)),
                LogicalAction::TextScalar('c'),
            ]
        );
    }

    #[test]
    fn supports_custom_shift_enter_newline_action() {
        let rules = [OverrideRule::new(
            "newline",
            "\n",
            vec![LogicalAction::Chord(KeyChord::new(
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                LogicalKey::Enter,
            ))],
        )];

        let plan = compile("a\nb", &rules).expect("valid plan");

        assert!(matches!(
            plan.actions()[1],
            LogicalAction::Chord(KeyChord {
                modifiers: Modifiers { shift: true, .. },
                key: LogicalKey::Enter,
            })
        ));
    }

    #[test]
    fn emits_source_newline_and_long_run_warnings_at_documented_boundaries() {
        let newline = compile("a\nb", &[]).expect("valid plan");
        assert_eq!(
            analyze_warnings(&newline, TypingSpeed::Unthrottled)
                .expect("valid pace")
                .reasons,
            vec![WarningReason::SourceContainsNewlines { count: 1 }]
        );

        let five_thousand = compile(&"a".repeat(5_000), &[]).expect("valid plan");
        assert!(
            analyze_warnings(&five_thousand, TypingSpeed::Unthrottled)
                .expect("valid pace")
                .reasons
                .is_empty()
        );

        let five_thousand_one = compile(&"a".repeat(5_001), &[]).expect("valid plan");
        assert!(matches!(
            analyze_warnings(&five_thousand_one, TypingSpeed::Unthrottled)
                .expect("valid pace")
                .reasons
                .as_slice(),
            [WarningReason::LongUnthrottledRun { .. }]
        ));

        let one_thousand = compile(&"a".repeat(1_000), &[]).expect("valid plan");
        assert!(
            analyze_warnings(&one_thousand, TypingSpeed::Paced(100))
                .expect("valid pace")
                .reasons
                .is_empty()
        );

        let one_thousand_one = compile(&"a".repeat(1_001), &[]).expect("valid plan");
        assert!(matches!(
            analyze_warnings(&one_thousand_one, TypingSpeed::Paced(100))
                .expect("valid pace")
                .reasons
                .as_slice(),
            [WarningReason::LongPacedRun { .. }]
        ));
    }

    #[test]
    fn warns_for_non_ascii_and_control_characters_but_not_newlines() {
        let plan = compile("a\tb\n€", &[]).expect("valid plan");

        assert_eq!(
            analyze_warnings(&plan, TypingSpeed::Unthrottled)
                .expect("valid speed")
                .reasons,
            vec![
                WarningReason::SourceContainsNewlines { count: 1 },
                WarningReason::SourceContainsSpecialCharacters { count: 2 },
            ]
        );
    }

    #[test]
    fn counts_expansion_when_deciding_unthrottled_long_run_confirmation() {
        let rules = [OverrideRule::new(
            "expand",
            "x",
            text_actions(&"a".repeat(5_001)),
        )];
        let plan = compile("x", &rules).expect("valid plan");

        assert!(matches!(
            analyze_warnings(&plan, TypingSpeed::Unthrottled)
                .expect("valid pace")
                .reasons
                .as_slice(),
            [WarningReason::LongUnthrottledRun {
                action_count: 5_001
            }]
        ));
    }

    proptest! {
        #[test]
        fn compilation_without_rules_preserves_canonical_scalar_order(input in "[\\u{1}-\\u{9}\\u{b}-\\u{c}\\u{e}-\\u{10ffff}]{1,128}") {
            let plan = compile(&input, &[]).expect("input is non-empty");
            let canonical = canonicalize_line_endings(&input);

            prop_assert_eq!(plan.source().as_str(), canonical);
            prop_assert_eq!(plan.actions(), text_actions(plan.source().as_str()));
        }
    }
}
