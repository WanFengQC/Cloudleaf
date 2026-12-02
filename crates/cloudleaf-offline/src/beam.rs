//! 固定宽度的 Marian 对照解码，不调整输入、词表或译文字面。

use cloudleaf_translation::{TranslationCancellation, TranslationError};

const WIDTH: usize = 2;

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

    for position in 0..bounds.limit {
        let mut extensions = Vec::with_capacity(WIDTH * 2 * WIDTH);
        for (index, prefix) in active.iter_mut().enumerate() {
            cancellation.check()?;
            let last = prefix.tokens.last().copied().unwrap_or(bounds.start);
            let logits = step(&mut prefix.state, last, position)?;
            evaluations += 1;
            cancellation.check()?;
            for (token, log_probability) in top_with_log_probabilities(&logits, bounds.pad)? {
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
            break;
        };
        // 仅比较当前长度的活跃路径。将来长度奖励仍可能改变次序，因此是有界近似。
        if finished.as_ref().is_some_and(|(tokens, score)| {
            adjusted(*score, tokens.len()) >= adjusted(front.score, position + 1)
        }) {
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
    })
}

fn adjusted(score: f64, length: usize) -> f64 {
    score / ((5.0 + length as f64) / 6.0).powf(0.6)
}

fn top_with_log_probabilities(
    logits: &[f32],
    pad: u32,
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
    let max = f64::from(top.first().ok_or(TranslationError::InvalidResponse)?.1);
    let normalizer = logits
        .iter()
        .enumerate()
        .filter(|&(id, value)| id != pad as usize && value.is_finite())
        .map(|(_, value)| (f64::from(*value) - max).exp())
        .sum::<f64>()
        .ln()
        + max;
    Ok(top
        .into_iter()
        .map(|(id, value)| (id, f64::from(value) - normalizer))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
        let choices = top_with_log_probabilities(&[f32::NAN, 10.0, 10.0, 100.0], 3).unwrap();
        assert_eq!(choices.iter().map(|v| v.0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(choices[0].1, choices[1].1);
        let cancellation = TranslationCancellation::new(Duration::from_secs(2));
        let configure = || BeamTokens {
            start: 2,
            eos: 0,
            pad: 2,
            limit: 3,
        };
        let result = decode((), configure(), &cancellation, |_, _, _| {
            Ok(vec![f32::NEG_INFINITY, 1.0, 99.0])
        });
        assert!(matches!(result, Err(TranslationError::ResponseTooLarge)));
        let stopped = decode((), configure(), &cancellation, |_, _, _| {
            cancellation.cancel();
            Ok(vec![1.0, 2.0, 99.0])
        });
        assert!(matches!(stopped, Err(TranslationError::Cancelled)));
    }
}
