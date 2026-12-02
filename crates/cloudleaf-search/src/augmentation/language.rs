use super::{Augmentation, AugmentedCandidate, CandidateSource, LaneStatus};
use crate::{BigramModel, Cancellation, Lattice, ResearchScore, SearchResult, WordContextModel};
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LanguageOrder {
    Unigram,
    Bigram,
    Character,
    Joint,
    Conditional,
}

impl LanguageOrder {
    pub fn version(self) -> &'static str {
        match self {
            Self::Unigram => "cloudleaf-deep-word-unigram-v1",
            Self::Bigram => "cloudleaf-deep-word-bigram-v1",
            Self::Character => "cloudleaf-deep-word-character-v1",
            Self::Joint => "cloudleaf-deep-word-joint-v1",
            Self::Conditional => "cloudleaf-deep-word-conditional-v1",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WordRankingTrace {
    pub scored: usize,
    pub unscored: usize,
    pub comparisons: usize,
    pub previous_observed: bool,
    pub promoted_from: Option<usize>,
    pub anchor: Option<ResearchScore>,
    pub proposed: Option<ResearchScore>,
    pub budget_refused: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn rerank_with_words(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    result: &mut Augmentation,
    words: &WordContextModel,
    character: &BigramModel,
    previous: Option<&str>,
    order: LanguageOrder,
    max_expansions: usize,
    cancellation: &Cancellation,
) -> WordRankingTrace {
    let seed = result.candidates.is_empty()
        && matches!(
            result.context,
            LaneStatus::Complete | LaneStatus::Approximate
        );
    let total = if seed {
        ordinary.candidates.len()
    } else {
        result.candidates.len()
    };
    let mut trace = WordRankingTrace {
        scored: 0,
        unscored: total,
        comparisons: 0,
        previous_observed: previous.is_some_and(|text| words.observed_count(text).is_some()),
        promoted_from: None,
        anchor: None,
        proposed: None,
        budget_refused: false,
    };
    let cost =
        |candidate: &crate::Candidate| 5 * candidate.edge_indices.len() + candidate.text.len() + 4;
    let scoring = if seed {
        ordinary.candidates.iter().map(cost).sum::<usize>()
    } else {
        result
            .candidates
            .iter()
            .map(|row| cost(&row.candidate))
            .sum()
    };
    // 三轮稳定排序、概率扫描和最后排布都受当前请求的剩余工作量约束。
    let bound = scoring + 4 * total * total + total;
    if bound > max_expansions.saturating_sub(result.work.expansions) {
        trace.budget_refused = true;
        return trace;
    }
    if seed {
        result.candidates.extend(
            ordinary
                .candidates
                .iter()
                .cloned()
                .map(|row| AugmentedCandidate::from_graph(graph, row, CandidateSource::Lexical)),
        );
    }
    let mut evidence = Vec::with_capacity(total);
    for row in &result.candidates {
        if cancellation.is_cancelled() {
            return trace;
        }
        let score = if matches!(
            row.source,
            CandidateSource::Lexical | CandidateSource::Character | CandidateSource::WordCharacter
        ) {
            words
                .score_candidate(graph, &row.candidate, Some(character), previous)
                .ok()
        } else {
            // 救援边属于另一图，独立保留已有准入和排序。
            None
        };
        evidence.push(score);
    }
    trace.scored = evidence.iter().flatten().count();
    trace.unscored = total - trace.scored;
    trace.anchor = evidence.first().copied().flatten();
    if let Some(anchor) = trace.anchor {
        if order == LanguageOrder::Conditional {
            let first = &result.candidates[0].candidate.features;
            let mut best = None;
            for (index, score) in evidence.iter().copied().enumerate().skip(1) {
                let Some(score) = score else { continue };
                let candidate = &result.candidates[index];
                let f = &candidate.candidate.features;
                trace.comparisons += 1;
                if f.interpretation_cost != first.interpretation_cost
                    || f.interpretation_cost.edits != 0
                    || f.interpretation_cost.fuzzy != 0
                    || f.interpretation_cost.prefixes != 0
                    || f.user_preference_units < first.user_preference_units
                    || !supports_promotion(anchor, score)
                {
                    continue;
                }
                let key = (
                    score.word_units,
                    score.internal_observed_pairs,
                    score.unigram_units,
                );
                if best.is_none_or(|(prior, _)| key > prior) {
                    best = Some((key, index));
                }
            }
            if let Some((_, index)) = best {
                trace.proposed = evidence[index];
                trace.promoted_from = Some(index);
                result.candidates[..=index].rotate_right(1);
            }
        } else {
            let mut indices: Vec<_> = (0..total).filter(|&i| evidence[i].is_some()).collect();
            let mut word_ranks = vec![0; total];
            let mut character_ranks = vec![0; total];
            if order == LanguageOrder::Joint {
                for (name, ranks) in [
                    (LanguageOrder::Bigram, &mut word_ranks),
                    (LanguageOrder::Character, &mut character_ranks),
                ] {
                    let keys: Vec<_> = evidence
                        .iter()
                        .map(|score| score.map(|score| Reverse(single(score, name))))
                        .collect();
                    indices.sort_by(|&a, &b| {
                        trace.comparisons += 1;
                        keys[a].cmp(&keys[b])
                    });
                    for (rank, &i) in indices.iter().enumerate() {
                        ranks[i] = 1024 / (8 + rank);
                    }
                }
            }
            let keys: Vec<_> = (0..total)
                .map(|i| {
                    let score = evidence[i]?;
                    let f = &result.candidates[i].candidate.features;
                    let units = if order == LanguageOrder::Joint {
                        (word_ranks[i] + character_ranks[i]) as i64
                    } else {
                        single(score, order)
                    };
                    Some((
                        f.interpretation_cost,
                        Reverse(f.user_preference_units),
                        Reverse(units),
                        i,
                    ))
                })
                .collect();
            indices.sort_by(|&a, &b| {
                trace.comparisons += 1;
                keys[a].cmp(&keys[b])
            });
            if indices.first().is_some_and(|&i| i != 0) {
                trace.promoted_from = indices.first().copied();
                trace.proposed = evidence[indices[0]];
            }
            let mut original: Vec<_> = std::mem::take(&mut result.candidates)
                .into_iter()
                .map(Some)
                .collect();
            let mut ranked = indices.into_iter();
            result.candidates = (0..total)
                .map(|i| {
                    let source = if evidence[i].is_some() {
                        ranked.next().unwrap()
                    } else {
                        i
                    };
                    original[source].take().unwrap()
                })
                .collect();
        }
    }
    result.work.expansions += if order == LanguageOrder::Conditional {
        scoring + trace.comparisons
    } else {
        // 排序的预算预留保守上界，实际比较次数单独记录。
        bound
    };
    trace
}

fn single(value: ResearchScore, order: LanguageOrder) -> i64 {
    match order {
        LanguageOrder::Unigram => value.unigram_units,
        LanguageOrder::Character => value.character_units.unwrap_or(i64::MIN),
        LanguageOrder::Bigram | LanguageOrder::Joint | LanguageOrder::Conditional => {
            value.word_units
        }
    }
}

fn supports_promotion(anchor: ResearchScore, candidate: ResearchScore) -> bool {
    let observed = candidate.observed_words;
    if observed == 0
        || observed < 2 * candidate.unknown_words
        || candidate.character_count == 0
        || candidate.unknown_characters != 0
    {
        return false;
    }
    let (Some(reference), Some(next)) = (anchor.character_units, candidate.character_units) else {
        return false;
    };
    // 在词级和字级各自的量纲内比较；字符证据是失配拒绝条件。
    let word_margin = candidate.word_units - anchor.word_units;
    let prior_gain =
        candidate.prior_context_gain.unwrap_or(0) - anchor.prior_context_gain.unwrap_or(0);
    let internal_agreement = candidate.internal_observed_pairs > 0
        && candidate.unigram_units + 512 >= anchor.unigram_units;
    next + 512 >= reference
        && word_margin >= 384
        && (internal_agreement || candidate.prior_context_observed && prior_gain >= 512)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_rejects_sparse_words_and_weaker_character_evidence() {
        let anchor = ResearchScore {
            pool_index: 0,
            base_units: 0,
            unigram_units: -4000,
            word_units: -6000,
            character_units: Some(-4000),
            boundary_units: 0,
            observed_words: 2,
            unknown_words: 0,
            observed_pairs: 1,
            internal_observed_pairs: 0,
            character_count: 4,
            unknown_characters: 0,
            prior_context_observed: false,
            prior_context_gain: None,
            final_units: 0,
        };
        let candidate = ResearchScore {
            word_units: -4800,
            internal_observed_pairs: 1,
            ..anchor
        };
        assert!(supports_promotion(anchor, candidate));
        assert!(!supports_promotion(
            anchor,
            ResearchScore {
                unknown_words: 2,
                ..candidate
            }
        ));
        assert!(!supports_promotion(
            anchor,
            ResearchScore {
                character_units: Some(-5000),
                ..candidate
            }
        ));
        assert!(!supports_promotion(
            anchor,
            ResearchScore {
                internal_observed_pairs: 0,
                ..candidate
            }
        ));
    }
}
