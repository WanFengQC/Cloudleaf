//! 固定宽度的 Marian 对照解码，不调整输入、词表或译文字面。

use cloudleaf_translation::{TranslationCancellation, TranslationError};

const WIDTH: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StopPolicy {
    Legacy,
    ProvenBound,
    FullBudget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecodeEnd {
    Eos,
    FrontierEmpty,
    LegacyEarlyStop,
    ProvenBound,
    GenerationLimit,
}

pub(super) struct BeamTokens {
    pub start: u32,
    pub eos: u32,
    pub pad: u32,
    pub limit: usize,
}

pub(super) struct BeamOutput {
    pub tokens: Vec<u32>,
    pub evaluations: usize,
    pub log_probability: f64,
    pub length_score: f64,
    pub end: DecodeEnd,
}

struct Prefix<S> {
    state: S,
    tokens: Vec<u32>,
    score: f64,
}

struct Extension {
    parent: usize,
    token: u32,
    score: f64,
}

pub(super) fn decode<S: Clone>(
    model: S,
    bounds: BeamTokens,
    policy: StopPolicy,
    cancellation: &TranslationCancellation,
    mut step: impl FnMut(&mut S, u32, usize) -> Result<Vec<f32>, TranslationError>,
) -> Result<BeamOutput, TranslationError> {
    let mut active = vec![Prefix {
        state: model,
        tokens: Vec::new(),
        score: 0.0,
    }];
    let mut finished: Option<(Vec<u32>, f64)> = None;
    let mut evaluations = 0;
    let mut end = DecodeEnd::GenerationLimit;

    for position in 0..bounds.limit {
        let mut extensions = Vec::with_capacity(WIDTH * 2 * WIDTH);
        for (index, prefix) in active.iter_mut().enumerate() {
            cancellation.check()?;
            let last = prefix.tokens.last().copied().unwrap_or(bounds.start);
            let logits = step(&mut prefix.state, last, position)?;
            evaluations += 1;
            cancellation.check()?;
            let required_eos = (policy != StopPolicy::Legacy).then_some(bounds.eos);
            for (token, log_probability) in
                top_with_log_probabilities(&logits, bounds.pad, required_eos)?
            {
                let score = prefix.score + log_probability;
                if token == bounds.eos {
                    if !prefix.tokens.is_empty()
                        && finished.as_ref().is_none_or(|(tokens, old_score)| {
                            adjusted(score, prefix.tokens.len())
                                .total_cmp(&adjusted(*old_score, tokens.len()))
                                .then_with(|| tokens.cmp(&prefix.tokens))
                                .is_gt()
                        })
                    {
                        finished = Some((prefix.tokens.clone(), score));
                    }
                } else {
                    extensions.push(Extension {
                        parent: index,
                        token,
                        score,
                    });
                }
            }
        }
        cancellation.check()?;
        extensions.sort_unstable_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| active[a.parent].tokens.cmp(&active[b.parent].tokens))
                .then_with(|| a.token.cmp(&b.token))
        });
        let Some(front) = extensions.first() else {
            end = DecodeEnd::FrontierEmpty;
            break;
        };

        let stop = finished.as_ref().and_then(|(tokens, score)| {
            let best = adjusted(*score, tokens.len());
            match policy {
                StopPolicy::Legacy if best >= adjusted(front.score, position + 1) => {
                    Some(DecodeEnd::LegacyEarlyStop)
                }
                // 后续对数概率非正，最长合法正文只有 limit - 1 个 token（最后一步需 EOS）。
                // 平分仍继续，以保留原词序比较的平局规则。
                StopPolicy::ProvenBound if best > adjusted(front.score, bounds.limit - 1) => {
                    Some(DecodeEnd::ProvenBound)
                }
                _ => None,
            }
        });
        if let Some(reason) = stop {
            end = reason;
            break;
        }
        active = extensions
            .into_iter()
            .take(WIDTH)
            .map(|extension| {
                let parent = &active[extension.parent];
                let mut tokens = parent.tokens.clone();
                tokens.push(extension.token);
                Prefix {
                    state: parent.state.clone(),
                    tokens,
                    score: extension.score,
                }
            })
            .collect();
    }
    let (tokens, log_probability) = finished.ok_or(TranslationError::ResponseTooLarge)?;
    let length_score = adjusted(log_probability, tokens.len());
    Ok(BeamOutput {
        tokens,
        evaluations,
        log_probability,
        length_score,
        end,
    })
}

fn adjusted(score: f64, length: usize) -> f64 {
    score / ((5.0 + length as f64) / 6.0).powf(0.6)
}

fn top_with_log_probabilities(
    logits: &[f32],
    pad: u32,
    required_eos: Option<u32>,
) -> Result<Vec<(u32, f64)>, TranslationError> {
    let mut top = Vec::with_capacity(2 * WIDTH);
    for (id, value) in logits.iter().copied().enumerate() {
        let id = id as u32;
        if id == pad || !value.is_finite() {
            continue;
        }
        let position = top.partition_point(|&(_, current)| current >= value);
        if position < 2 * WIDTH {
            if top.len() == 2 * WIDTH {
                top.pop();
            }
            top.insert(position, (id, value));
        }
    }
    if let Some(eos) = required_eos
        && eos != pad
        && !top.iter().any(|&(id, _)| id == eos)
        && let Some(&value) = logits.get(eos as usize).filter(|value| value.is_finite())
    {
        top.push((eos, value));
    }
    let max = f64::from(top.first().ok_or(TranslationError::InvalidResponse)?.1);
    let log_shifted_sum = logits
        .iter()
        .enumerate()
        .filter(|&(id, value)| id != pad as usize && value.is_finite())
        .map(|(_, value)| (f64::from(*value) - max).exp())
        .sum::<f64>()
        .ln();
    Ok(top
        .into_iter()
        .map(|(id, value)| {
            let value = f64::from(value);
            let probability = if required_eos.is_some() {
                (value - max) - log_shifted_sum
            } else {
                // 历史臂保留原来的浮点运算顺序，供精确回放。
                value - (log_shifted_sum + max)
            };
            (id, probability)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn longer_completion_can_overtake_the_current_best_finished_path() {
        let cancellation = TranslationCancellation::new(Duration::from_secs(2));
        let run = |policy| {
            decode(
                Vec::new(),
                BeamTokens {
                    start: 3,
                    eos: 0,
                    pad: 3,
                    limit: 6,
                },
                policy,
                &cancellation,
                |cache, token, position| {
                    assert_eq!(cache.len(), position);
                    cache.push(token);
                    let n = f32::NEG_INFINITY;
                    Ok(match cache.as_slice() {
                        [3] => vec![n, 0.0, n, n],
                        [3, 1] => vec![0.1, n, 0.0, n],
                        _ if position < 5 => vec![n, n, 0.0, n],
                        _ => vec![0.0, n, n, n],
                    })
                },
            )
            .unwrap()
        };

        // 这棵树只存在两条可完成非空路径，分叉后的确定性步不改变对数概率。
        let log_sum = 0.1_f64.exp().ln_1p();
        let short = adjusted(0.1 - log_sum, 1);
        let long = adjusted(-log_sum, 5);
        assert!(short > adjusted(-log_sum, 2));
        assert!(long > short);
        let old = run(StopPolicy::Legacy);
        let corrected = run(StopPolicy::ProvenBound);
        let reference = run(StopPolicy::FullBudget);
        assert_eq!(old.tokens, [1]);
        assert_eq!(old.end, DecodeEnd::LegacyEarlyStop);
        assert_eq!(corrected.tokens, [1, 2, 2, 2, 2]);
        assert_eq!(corrected.tokens, reference.tokens);
        assert_eq!(corrected.log_probability, reference.log_probability);
    }

    #[test]
    fn finite_eos_outside_the_lexical_shortlist_is_still_a_legitimate_completion() {
        let run = |policy| {
            decode(
                (),
                BeamTokens {
                    start: 5,
                    eos: 0,
                    pad: 5,
                    limit: 2,
                },
                policy,
                &TranslationCancellation::new(Duration::from_secs(2)),
                |_, _, position| {
                    let n = f32::NEG_INFINITY;
                    Ok(if position == 0 {
                        vec![n, 0.0, n, n, n, n]
                    } else {
                        vec![-20.0, 0.0, 0.0, 0.0, 0.0, n]
                    })
                },
            )
        };
        assert!(matches!(
            run(StopPolicy::Legacy),
            Err(TranslationError::ResponseTooLarge)
        ));
        let (a, b) = (
            run(StopPolicy::FullBudget).unwrap(),
            run(StopPolicy::ProvenBound).unwrap(),
        );
        assert_eq!(a.tokens, [1]);
        assert_eq!(a.tokens, b.tokens);
        assert_eq!(a.log_probability, b.log_probability);
        assert_eq!(a.end, DecodeEnd::GenerationLimit);
    }

    #[test]
    fn strict_bound_can_stop_early_without_changing_width_two_result() {
        let run = |policy| {
            decode(
                (),
                BeamTokens {
                    start: 3,
                    eos: 0,
                    pad: 3,
                    limit: 8,
                },
                policy,
                &TranslationCancellation::new(Duration::from_secs(2)),
                |_, _, position| {
                    Ok(if position == 0 {
                        vec![f32::NEG_INFINITY, 0.0, f32::NEG_INFINITY, 9.0]
                    } else {
                        vec![8.0, -10.0, -10.0, 9.0]
                    })
                },
            )
            .unwrap()
        };
        let b = run(StopPolicy::ProvenBound);
        let reference = run(StopPolicy::FullBudget);
        assert_eq!(b.tokens, reference.tokens);
        assert_eq!(b.log_probability, reference.log_probability);
        assert_eq!(b.end, DecodeEnd::ProvenBound);
        assert!(b.evaluations < reference.evaluations);
    }

    #[test]
    fn chooses_joint_evidence_over_first_token_and_keeps_branch_state_separate() {
        let cancellation = TranslationCancellation::new(Duration::from_secs(2));
        let output = decode(
            Vec::new(),
            BeamTokens {
                start: 3,
                eos: 0,
                pad: 3,
                limit: 5,
            },
            StopPolicy::Legacy,
            &cancellation,
            |cache, token, position| {
                assert_eq!(cache.len(), position);
                cache.push(token);
                Ok(match cache.as_slice() {
                    [3] => vec![-12.0, 2.0, 1.95, 100.0],
                    [3, 1] => vec![1.0, 1.0, 1.0, 100.0],
                    [3, 2] => vec![6.0, 0.0, 0.0, 100.0],
                    _ => vec![-1.0, -2.0, -2.0, 100.0],
                })
            },
        )
        .unwrap();
        assert_eq!(output.tokens, [2]);
        assert_eq!(output.evaluations, 3);
        assert!(output.log_probability.is_finite() && output.log_probability < 0.0);
    }

    #[test]
    fn rejects_cancelled_or_unterminated_results_and_breaks_ties_by_token_id() {
        let choices = top_with_log_probabilities(&[f32::NAN, 10.0, 10.0, 100.0], 3, None).unwrap();
        assert_eq!(choices.iter().map(|v| v.0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(choices[0].1, choices[1].1);
        let cancellation = TranslationCancellation::new(Duration::from_secs(2));
        let configure = || BeamTokens {
            start: 2,
            eos: 0,
            pad: 2,
            limit: 3,
        };
        let result = decode(
            (),
            configure(),
            StopPolicy::ProvenBound,
            &cancellation,
            |_, _, _| Ok(vec![f32::NEG_INFINITY, 1.0, 99.0]),
        );
        assert!(matches!(result, Err(TranslationError::ResponseTooLarge)));
        let stopped = decode(
            (),
            configure(),
            StopPolicy::ProvenBound,
            &cancellation,
            |_, _, _| {
                cancellation.cancel();
                Ok(vec![1.0, 2.0, 99.0])
            },
        );
        assert!(matches!(stopped, Err(TranslationError::Cancelled)));
    }
}
