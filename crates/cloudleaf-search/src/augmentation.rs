//! 复用普通候选，研究通道只占用本次按键修订的剩余预算。
use super::context_pool::{
    CharacterTransitions, apply_word_evidence, bounded_character_pool, word_evidence,
};
use super::{Noop, Path, Scorer, expand_allowed, insert_unique, resident_allowed};
use crate::profiling::{Observer, Phase, Profile, SearchOperation};
use crate::rescue::build_rescue_graph_observed;
use crate::{
    BigramModel, Budget, Cancellation, Candidate, Config, Edge, EdgeInterpretation, Lattice,
    Method, Ranker, SearchResult, Statistics, search_graph_cancellable,
};
use cloudleaf_pinyin::{ChangeKind, PinyinScheme, SchemeConfig};
use std::{cmp::Reverse, collections::BTreeMap};

#[path = "augmentation/language.rs"]
mod language;
pub use language::{LanguageOrder, WordRankingTrace, rerank_with_words};

pub const LIGHTWEIGHT_VERSION: &str = "round35-ordinary-character-v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LightweightRerank {
    Character,
    Confidence,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightweightResult {
    pub order: Vec<usize>,
    pub scored: usize,
    pub comparisons: usize,
    pub character_transitions: usize,
    pub promoted: bool,
}

impl LightweightResult {
    pub fn work(&self) -> usize {
        self.scored + self.comparisons + self.character_transitions
    }
}

/// 只在当前普通池已存在的正文上评分，从不生成或扩大候选池。
pub fn rerank_ordinary(
    candidates: &[Candidate],
    character: &BigramModel,
    policy: LightweightRerank,
) -> LightweightResult {
    let mut result = LightweightResult {
        order: (0..candidates.len()).collect(),
        scored: 0,
        comparisons: 0,
        character_transitions: 0,
        promoted: false,
    };
    let Some(model) = &character.character else {
        return result;
    };
    if candidates.len() <= 1 || candidates.len() > 50 {
        return result;
    }
    let scores: Vec<_> = candidates
        .iter()
        .map(|candidate| {
            let score = model.direct_support(&candidate.text);
            if let Some((length, _, _)) = score {
                result.scored += 1;
                result.character_transitions += length + 1;
            }
            score
        })
        .collect();

    let rank = |index: usize| {
        let features = &candidates[index].features;
        (
            features.interpretation_cost,
            Reverse(features.user_preference_units),
            Reverse(scores[index].map(|(_, _, score)| score)),
            index,
        )
    };
    match policy {
        LightweightRerank::Character => {
            result.order.sort_unstable_by(|&left, &right| {
                result.comparisons += 1;
                rank(left).cmp(&rank(right))
            });
        }
        LightweightRerank::Confidence => {
            for index in 1..candidates.len() {
                result.comparisons += 1;
                if let (
                    Some((length, before, original_score)),
                    Some((other_length, after, new_score)),
                ) = (scores[0], scores[index])
                    && length == other_length
                    && length >= CONFIDENCE_MIN_LENGTH
                    && candidates[0].features.interpretation_cost
                        == candidates[index].features.interpretation_cost
                    && candidates[0].features.user_preference_units
                        == candidates[index].features.user_preference_units
                    && supported_margin(length, before, after, new_score - original_score)
                {
                    let current = result.order[0];
                    if current == 0 || rank(index) < rank(current) {
                        if current != 0 {
                            result.comparisons += 1;
                        }
                        result.order[0] = index;
                    } else {
                        result.comparisons += 1;
                    }
                }
            }
            let winner = std::mem::replace(&mut result.order[0], 0);
            result.order[..=winner].rotate_right(1);
            result.promoted = winner != 0;
        }
    }
    result
}

fn supported_margin(length: usize, before: usize, after: usize, margin: i64) -> bool {
    before * 4 >= (length + 1) * 3 && after * 4 >= (length + 1) * 3 && margin >= CONFIDENCE_MARGIN
}

pub const AUGMENTATION_VERSION: &str = "round34-shared-candidates-v1";
pub const CONFIDENCE_VERSION: &str = "round34-observed-character-margin-v1";
const CONTEXT_EXPANSIONS: usize = 120_000;
const ASSISTED_EXPANSIONS: usize = 30_000;
const EXPERIMENT_EDGES: usize = 8_192;
const EXPERIMENT_RESIDENT: usize = 8_192;
const ASSISTED_SLOTS: usize = 2;
const ASSISTED_WIDTH: usize = 16;
const CONFIDENCE_MIN_LENGTH: usize = 4;
// 定点分值每 bit 为 1024；门槛是等长正文的总优势。
const CONFIDENCE_MARGIN: i64 = 3_072;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AugmentationMode {
    Context,
    ContextConfidence,
    Assisted,
    Combined,
}

impl AugmentationMode {
    fn uses_context(self) -> bool {
        self != Self::Assisted
    }

    fn uses_assisted(self) -> bool {
        matches!(self, Self::Assisted | Self::Combined)
    }
}

/// 显式深度实验的展示合同。旧通道继续作为独立对照。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeepFusion {
    Protected,
    Evidence,
    Adaptive,
    Unified,
    UnifiedFrontier,
    SelectiveFrontier,
}

impl DeepFusion {
    fn unified(self) -> bool {
        matches!(
            self,
            Self::Unified | Self::UnifiedFrontier | Self::SelectiveFrontier
        )
    }

    fn assisted(self) -> bool {
        matches!(
            self,
            Self::Adaptive | Self::Unified | Self::UnifiedFrontier | Self::SelectiveFrontier
        )
    }
}

#[derive(Clone, Copy)]
struct ResearchFusion {
    policy: DeepFusion,
    limit: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DeepFusionDiagnostics {
    pub protected: usize,
    pub mixed: LaneStatus,
    pub mixed_work: Statistics,
    pub frontier: LaneStatus,
    pub frontier_work: Statistics,
    pub selective_added: usize,
    pub selective_supported: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LaneStatus {
    #[default]
    NotRun,
    Complete,
    Approximate,
    BudgetExhausted(Budget),
    Cancelled,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateSource {
    Lexical,
    Character,
    WordCharacter,
    Transposition,
    Fuzzy,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AugmentedEdge {
    pub edge: Edge,
    pub interpretation: Option<EdgeInterpretation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AugmentedCandidate {
    pub candidate: Candidate,
    /// 使用生成该候选的实际图边；不得在另一张图中复用 candidate.edge_indices。
    pub edges: Vec<AugmentedEdge>,
    pub source: CandidateSource,
    pub sources: Vec<CandidateSource>,
}

impl AugmentedCandidate {
    fn from_graph(graph: &Lattice<'_>, candidate: Candidate, source: CandidateSource) -> Self {
        let edges = candidate
            .edge_indices
            .iter()
            .map(|&index| AugmentedEdge {
                edge: graph.edges[index].clone(),
                interpretation: graph.interpretation(index).cloned(),
            })
            .collect();
        Self {
            candidate,
            edges,
            source,
            sources: vec![source],
        }
    }

    fn merge_sources(&mut self, other: &[CandidateSource]) {
        for &source in other {
            if !self.sources.contains(&source) {
                self.sources.push(source);
            }
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConfidenceEvidence {
    pub characters: usize,
    pub ordinary_observed: usize,
    pub proposed_observed: usize,
    pub margin: i64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Augmentation {
    /// 完整显示次序。空列表表示直接复用普通显示，避免资源触顶时复制路径。
    pub candidates: Vec<AugmentedCandidate>,
    pub context: LaneStatus,
    pub assisted: LaneStatus,
    /// 总工作量同时包含普通通道、两个研究通道和候选融合。
    pub work: Statistics,
    pub context_work: Statistics,
    pub assisted_work: Statistics,
    pub assisted_interpreter_work: usize,
    pub fusion_work: usize,
    pub width_cutoff_rejections: usize,
    pub prefix_merges: usize,
    pub unreachable_extensions: usize,
    pub promoted: bool,
    pub confidence: Option<ConfidenceEvidence>,
    pub displaced_ordinary: Vec<String>,
    pub research_fusion: Option<DeepFusionDiagnostics>,
}

/// 普通结果必须由同一张图及同一组资源上限生成，普通通道始终优先使用预算。
#[allow(clippy::too_many_arguments)]
pub fn augment_candidates(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: Option<&BigramModel>,
    character_model: Option<&BigramModel>,
    mode: AugmentationMode,
    cancellation: &Cancellation,
) -> Augmentation {
    augment_observed(
        graph,
        ordinary,
        config,
        scheme,
        lexical_model,
        character_model,
        mode,
        cancellation,
        &mut [Noop, Noop, Noop],
        None,
        None,
    )
}

/// 只复用此任务内完全相同的字符转移，保持同一扩展顺序、候选和预算。
#[allow(clippy::too_many_arguments)]
pub fn augment_candidates_realtime(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: Option<&BigramModel>,
    character_model: Option<&BigramModel>,
    mode: AugmentationMode,
    cancellation: &Cancellation,
) -> Augmentation {
    augment_observed(
        graph,
        ordinary,
        config,
        scheme,
        lexical_model,
        character_model,
        mode,
        cancellation,
        &mut [Noop, Noop, Noop],
        Some(&mut CharacterTransitions::default()),
        None,
    )
}

/// 在现有帧上增加有界研究候选，普通候选仍可选择。
#[allow(clippy::too_many_arguments)]
pub fn augment_candidates_with_fusion(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: &BigramModel,
    character_model: &BigramModel,
    policy: DeepFusion,
    display_limit: usize,
    cancellation: &Cancellation,
) -> Augmentation {
    augment_fusion_observed(
        graph,
        ordinary,
        config,
        scheme,
        lexical_model,
        character_model,
        policy,
        display_limit,
        cancellation,
        &mut [Noop, Noop, Noop],
    )
}

#[allow(clippy::too_many_arguments)]
fn augment_fusion_observed<O: Observer>(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: &BigramModel,
    character_model: &BigramModel,
    policy: DeepFusion,
    display_limit: usize,
    cancellation: &Cancellation,
    observers: &mut [O; 3],
) -> Augmentation {
    let limit = display_limit.min(config.output_k.saturating_mul(2)).min(50);
    let mode = if policy.assisted() {
        AugmentationMode::Combined
    } else {
        AugmentationMode::Context
    };
    augment_observed(
        graph,
        ordinary,
        config,
        scheme,
        Some(lexical_model),
        Some(character_model),
        mode,
        cancellation,
        observers,
        Some(&mut CharacterTransitions::default()),
        Some(ResearchFusion { policy, limit }),
    )
}

#[derive(Clone, Debug)]
pub struct AugmentationProfile {
    pub context: Profile,
    pub assisted: Profile,
    pub fusion: Profile,
}

/// 使用与无插桩研究融合相同的预算与搜索，仅供单独测量阶段和工作量。
#[allow(clippy::too_many_arguments)]
pub fn profile_augmentation_with_fusion(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: &BigramModel,
    character_model: &BigramModel,
    policy: DeepFusion,
    display_limit: usize,
    cancellation: &Cancellation,
) -> (Augmentation, AugmentationProfile) {
    let mut profiles = std::array::from_fn(|_| Profile::default());
    let result = augment_fusion_observed(
        graph,
        ordinary,
        config,
        scheme,
        lexical_model,
        character_model,
        policy,
        display_limit,
        cancellation,
        &mut profiles,
    );
    (result, profiles.into())
}

impl From<[Profile; 3]> for AugmentationProfile {
    fn from([context, assisted, fusion]: [Profile; 3]) -> Self {
        Self {
            context,
            assisted,
            fusion,
        }
    }
}

/// 独立采集各通道的实际工作；内部阶段与各自的总时长存在嵌套。
#[allow(clippy::too_many_arguments)]
pub fn profile_augmentation(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: Option<&BigramModel>,
    character_model: Option<&BigramModel>,
    mode: AugmentationMode,
    cancellation: &Cancellation,
    reuse_character_transitions: bool,
) -> (Augmentation, AugmentationProfile) {
    let mut profiles = std::array::from_fn(|_| Profile::default());
    let mut transitions = reuse_character_transitions.then(CharacterTransitions::default);
    let result = augment_observed(
        graph,
        ordinary,
        config,
        scheme,
        lexical_model,
        character_model,
        mode,
        cancellation,
        &mut profiles,
        transitions.as_mut(),
        None,
    );
    (result, profiles.into())
}

#[allow(clippy::too_many_arguments)]
fn augment_observed<O: Observer>(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: Option<&BigramModel>,
    character_model: Option<&BigramModel>,
    mode: AugmentationMode,
    cancellation: &Cancellation,
    observers: &mut [O; 3],
    mut transitions: Option<&mut CharacterTransitions>,
    fusion: Option<ResearchFusion>,
) -> Augmentation {
    let mut result = Augmentation {
        work: ordinary.statistics.clone(),
        ..Augmentation::default()
    };
    if graph.waiting() || graph.letters().is_empty() || config.output_k == 0 {
        return result;
    }
    let limits = Config {
        max_edges: config.max_edges.min(16_384),
        max_expansions: config.max_expansions.min(200_000),
        max_resident_paths: config.max_resident_paths.min(50_000),
        ..config.clone()
    };
    let ordinary_budget = ordinary.statistics.budget.or(graph.budget()).or({
        if graph.edges.len() > limits.max_edges {
            Some(Budget::GraphEdges)
        } else if ordinary.statistics.expansions > limits.max_expansions {
            Some(Budget::Expansions)
        } else if ordinary.statistics.resident_high_water > limits.max_resident_paths {
            Some(Budget::ResidentPaths)
        } else {
            None
        }
    });
    if let Some(budget) = ordinary_budget {
        result.set_requested(mode, LaneStatus::BudgetExhausted(budget));
        return result;
    }
    if cancellation.is_cancelled() {
        result.set_requested(mode, LaneStatus::Cancelled);
        return result;
    }
    let display_limit = fusion.map_or(config.output_k, |value| value.limit);
    if fusion.is_some() && display_limit < ordinary.candidates.len() {
        return result;
    }
    let research_mixed = fusion.is_some_and(|value| value.policy != DeepFusion::Protected);
    let unified = fusion.is_some_and(|value| value.policy.unified());
    let exact = fusion.is_some_and(|value| value.policy == DeepFusion::UnifiedFrontier);
    // 预算保留和运行计数覆盖各来源入组、证据扫描与最终投影。
    let selective_extra = if fusion.is_some_and(|v| v.policy == DeepFusion::SelectiveFrontier) {
        config.context_pool.min(50)
    } else {
        0
    };
    let fusion_reservation = if fusion.is_some() {
        8 * (2 * config.context_pool + config.output_k + 2 * ASSISTED_SLOTS + display_limit)
            + selective_extra
    } else {
        6 * (config.context_pool + config.output_k + 2 * ASSISTED_SLOTS)
    };
    let mut remaining = Config {
        max_edges: limits.max_edges,
        max_expansions: limits
            .max_expansions
            .saturating_sub(result.work.expansions + fusion_reservation),
        max_resident_paths: limits
            .max_resident_paths
            .saturating_sub(ordinary.candidates.len() + display_limit),
        ..config.clone()
    };
    let mut characters = Vec::new();
    let mut research = fusion.map(|_| DeepFusionDiagnostics::default());
    if mode.uses_context() {
        let mut context_config = Config {
            output_k: config.context_pool.min(50),
            beam_width: config.beam_width.min(256),
            max_expansions: remaining.max_expansions.min(CONTEXT_EXPANSIONS),
            max_resident_paths: remaining.max_resident_paths.min(EXPERIMENT_RESIDENT),
            ..remaining.clone()
        };
        result.context = if let Some(status) = no_capacity(&context_config) {
            status
        } else if let Some(model) = character_model {
            if exact {
                let config = Config {
                    method: Method::ExactDag,
                    ranker: Ranker::CharacterBigram,
                    max_resident_paths: remaining.max_resident_paths,
                    ..context_config.clone()
                };
                let trace = research.as_mut().expect("精确前沿仅用于研究融合");
                let (status, work, completed) =
                    exact_character_frontier(graph, &config, model, cancellation);
                remaining.max_expansions -= work.expansions;
                context_config.max_expansions -= work.expansions;
                trace.frontier = status;
                trace.frontier_work = work;
                characters = completed;
            }
            if !characters.is_empty() {
                LaneStatus::Complete
            } else if cancellation.is_cancelled() {
                LaneStatus::Cancelled
            } else if let Some(status) = no_capacity(&context_config) {
                status
            } else {
                match bounded_character_pool(
                    graph,
                    &context_config,
                    model,
                    None,
                    cancellation,
                    true,
                    &mut observers[0],
                    transitions.as_deref_mut(),
                    None,
                    unified,
                ) {
                    Ok(pool) => {
                        remaining.max_expansions -= pool.work.expansions;
                        result.prefix_merges = pool.prefix_merges;
                        result.unreachable_extensions = pool.unreachable_extensions;
                        result.width_cutoff_rejections = pool.width_cutoff_rejections;
                        result.context_work = pool.work;
                        if cancellation.is_cancelled() {
                            LaneStatus::Cancelled
                        } else if let Some(budget) = result.context_work.budget {
                            LaneStatus::BudgetExhausted(budget)
                        } else {
                            characters = pool.candidates;
                            if pool.complete_for_score {
                                LaneStatus::Complete
                            } else {
                                LaneStatus::Approximate
                            }
                        }
                    }
                    Err(_) => LaneStatus::Unavailable,
                }
            }
        } else {
            LaneStatus::Unavailable
        };
    }
    let mut mixed = Vec::new();
    if research_mixed
        && matches!(
            result.context,
            LaneStatus::Complete | LaneStatus::Approximate
        )
        && let Some(model) = character_model
        && let Some(lexical) = lexical_model
        && lexical.has_lexical_signal()
    {
        let mixed_config = Config {
            output_k: config.context_pool.min(50),
            beam_width: config.beam_width.min(256),
            max_expansions: remaining.max_expansions.min(CONTEXT_EXPANSIONS),
            max_resident_paths: remaining
                .max_resident_paths
                .saturating_sub(characters.len())
                .min(EXPERIMENT_RESIDENT),
            ..remaining.clone()
        };
        let trace = research.as_mut().expect("混合通道仅用于研究融合");
        trace.mixed = if let Some(status) = no_capacity(&mixed_config) {
            status
        } else {
            match bounded_character_pool(
                graph,
                &mixed_config,
                model,
                None,
                cancellation,
                false,
                &mut observers[0],
                transitions,
                Some(lexical),
                unified,
            ) {
                Ok(pool) => {
                    trace.mixed_work = pool.work;
                    remaining.max_expansions -= trace.mixed_work.expansions;
                    if let Some(budget) = trace.mixed_work.budget {
                        LaneStatus::BudgetExhausted(budget)
                    } else {
                        mixed = pool.candidates;
                        if pool.complete_for_score {
                            LaneStatus::Complete
                        } else {
                            LaneStatus::Approximate
                        }
                    }
                }
                Err(error) if error.kind == crate::ErrorKind::Cancelled => LaneStatus::Cancelled,
                Err(_) => LaneStatus::Unavailable,
            }
        };
    }
    result.research_fusion = research;

    let mut rescued = Vec::new();
    if mode.uses_assisted() {
        let assisted_config = Config {
            max_edges: remaining
                .max_edges
                .saturating_sub(graph.edges.len())
                .min(EXPERIMENT_EDGES),
            max_expansions: remaining.max_expansions.min(ASSISTED_EXPANSIONS),
            max_resident_paths: remaining
                .max_resident_paths
                .saturating_sub(characters.len() + mixed.len())
                .min(EXPERIMENT_RESIDENT),
            ..remaining
        };
        (result.assisted, rescued) = assisted(
            graph,
            &assisted_config,
            scheme,
            lexical_model,
            character_model.filter(|model| {
                fusion.is_some_and(|v| v.policy.assisted())
                    && model.has_character_transitions()
                    && model.is_compatible_lexicon(graph.lexicon)
            }),
            cancellation,
            &mut result,
            &mut observers[1],
        );
    }
    let base_resident = ordinary.candidates.len();
    result.work.graph_edges = graph.edges.len() + result.assisted_work.graph_edges;
    result.work.expansions += result.context_work.expansions + result.assisted_work.expansions;
    result.work.resident_high_water = result
        .work
        .resident_high_water
        .max(base_resident + result.context_work.resident_high_water)
        .max(base_resident + characters.len() + result.assisted_work.resident_high_water);
    result.work.beam_pruned += result.context_work.beam_pruned
        + result.width_cutoff_rejections
        + result.assisted_work.beam_pruned;
    if let Some(trace) = &result.research_fusion {
        result.work.expansions += trace.frontier_work.expansions + trace.mixed_work.expansions;
        result.work.beam_pruned += trace.frontier_work.beam_pruned + trace.mixed_work.beam_pruned;
        result.work.resident_high_water = result
            .work
            .resident_high_water
            .max(base_resident + trace.frontier_work.resident_high_water)
            .max(base_resident + characters.len() + trace.mixed_work.resident_high_water)
            .max(
                base_resident
                    + characters.len()
                    + mixed.len()
                    + result.assisted_work.resident_high_water,
            );
    }
    if cancellation.is_cancelled() {
        result.set_requested(mode, LaneStatus::Cancelled);
        return result;
    }
    if characters.is_empty() && mixed.is_empty() && rescued.is_empty() {
        return result;
    }
    let retained = base_resident + characters.len() + mixed.len() + rescued.len();
    result.work.resident_high_water = result
        .work
        .resident_high_water
        .max(retained + display_limit);
    let stamp = observers[2].start(Phase::CandidateFusion);
    if let Some(fusion) = fusion {
        fuse_research(
            graph,
            &ordinary.candidates,
            &characters,
            &mixed,
            &rescued,
            fusion,
            &mut result,
            &mut observers[2],
        );
        if fusion.policy == DeepFusion::SelectiveFrontier
            && let Some(model) = character_model
        {
            extend_selective_frontier(
                graph,
                model,
                cancellation,
                &remaining,
                fusion.limit,
                ordinary.candidates.len() + rescued.len(),
                &characters,
                &mixed,
                &mut result,
            );
        }
    } else {
        fuse(
            graph,
            ordinary,
            &characters,
            rescued,
            limits.output_k,
            character_model.filter(|_| mode == AugmentationMode::ContextConfidence),
            &mut result,
            &mut observers[2],
        );
    }
    observers[2].stop(Phase::CandidateFusion, stamp);
    result.work.expansions += result.fusion_work;
    result
}

fn exact_character_frontier(
    graph: &Lattice<'_>,
    config: &Config,
    model: &BigramModel,
    cancellation: &Cancellation,
) -> (LaneStatus, Statistics, Vec<Candidate>) {
    match search_graph_cancellable(
        graph.lexicon,
        graph,
        config,
        Some(model),
        None,
        cancellation,
    ) {
        Ok(result) if result.guaranteed => {
            (LaneStatus::Complete, result.statistics, result.candidates)
        }
        Ok(result) => {
            let status = result
                .statistics
                .budget
                .map_or(LaneStatus::Unavailable, LaneStatus::BudgetExhausted);
            (status, result.statistics, Vec::new())
        }
        Err(error) => {
            let status = if error.kind == crate::ErrorKind::Cancelled {
                LaneStatus::Cancelled
            } else {
                LaneStatus::Unavailable
            };
            (status, Statistics::default(), Vec::new())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn extend_selective_frontier(
    graph: &Lattice<'_>,
    model: &BigramModel,
    cancellation: &Cancellation,
    remaining: &Config,
    limit: usize,
    ordinary_and_rescued: usize,
    characters: &[Candidate],
    mixed: &[Candidate],
    result: &mut Augmentation,
) {
    let expansions = remaining
        .max_expansions
        .saturating_sub(result.assisted_work.expansions);
    let resident = remaining.max_resident_paths.saturating_sub(
        characters.len() + mixed.len() + result.candidates.len() + ordinary_and_rescued,
    );
    let disagrees = characters
        .first()
        .zip(mixed.first())
        .is_some_and(|(a, b)| a.text != b.text);
    if result.width_cutoff_rejections == 0
        || (!disagrees && result.candidates.len() == limit)
        || expansions < 2 * graph.edges.len()
        || resident <= limit
    {
        return;
    }
    let config = Config {
        method: Method::ExactDag,
        ranker: Ranker::CharacterBigram,
        output_k: remaining.context_pool.min(50),
        max_expansions: expansions.min(CONTEXT_EXPANSIONS),
        max_resident_paths: resident,
        ..remaining.clone()
    };
    let (status, work, exact) = exact_character_frontier(graph, &config, model, cancellation);
    let trace = result.research_fusion.as_mut().expect("精确前沿研究");
    trace.frontier = status;
    trace.frontier_work = work;
    result.work.expansions += trace.frontier_work.expansions;
    result.work.resident_high_water = result.work.resident_high_water.max(
        limit
            + ordinary_and_rescued
            + characters.len()
            + mixed.len()
            + result.candidates.len()
            + trace.frontier_work.resident_high_water,
    );
    // 已在用户帧中的候选保留位置。精确前沿只能补充支持证据或填充空位。
    let indexed: BTreeMap<_, _> = result
        .candidates
        .iter()
        .enumerate()
        .map(|(i, row)| (row.candidate.text.as_str(), i))
        .collect();
    let mut supported = Vec::new();
    let mut added = Vec::new();
    for candidate in exact {
        result.fusion_work += 1;
        if let Some(i) = indexed.get(candidate.text.as_str()) {
            supported.push(*i);
        } else if result.candidates.len() + added.len() < limit {
            added.push(candidate);
        }
    }
    for i in supported {
        let row = &mut result.candidates[i];
        if !row.sources.contains(&CandidateSource::Character) {
            row.merge_sources(&[CandidateSource::Character]);
            trace.selective_supported += 1;
        }
    }
    trace.selective_added = added.len();
    result.candidates.extend(
        added
            .into_iter()
            .map(|row| AugmentedCandidate::from_graph(graph, row, CandidateSource::Character)),
    );
}

impl Augmentation {
    fn set_requested(&mut self, mode: AugmentationMode, status: LaneStatus) {
        if mode.uses_context() {
            self.context = status;
        }
        if mode.uses_assisted() {
            self.assisted = status;
        }
    }
}

fn no_capacity(config: &Config) -> Option<LaneStatus> {
    let budget = if config.max_edges == 0 {
        Budget::GraphEdges
    } else if config.max_expansions == 0 {
        Budget::Expansions
    } else if config.max_resident_paths == 0 {
        Budget::ResidentPaths
    } else {
        return None;
    };
    Some(LaneStatus::BudgetExhausted(budget))
}

#[allow(clippy::too_many_arguments)]
fn assisted<O: Observer>(
    ordinary: &Lattice<'_>,
    config: &Config,
    scheme: &SchemeConfig,
    lexical_model: Option<&BigramModel>,
    character_model: Option<&BigramModel>,
    cancellation: &Cancellation,
    result: &mut Augmentation,
    observer: &mut O,
) -> (LaneStatus, Vec<AugmentedCandidate>) {
    let transpose = scheme.scheme == PinyinScheme::FullPinyin
        && scheme
            .correction
            .as_ref()
            .is_some_and(|item| item.transpose);
    let fuzzy = !scheme.fuzzy.is_empty();
    if cancellation.is_cancelled() {
        return (LaneStatus::Cancelled, Vec::new());
    }
    if (!transpose && !fuzzy) || ordinary.raw().len() > 32 || config.output_k < 2 {
        return (LaneStatus::Unavailable, Vec::new());
    }
    if let Some(status) = no_capacity(config) {
        return (status, Vec::new());
    }
    let mut controls = scheme.clone();
    controls.limits.max_work = controls.limits.max_work.min(config.max_expansions);
    let stamp = observer.start(Phase::RescueGraph);
    let graph = build_rescue_graph_observed(
        ordinary.lexicon,
        ordinary.raw(),
        config,
        &controls,
        transpose,
        observer,
    );
    observer.stop(Phase::RescueGraph, stamp);
    let Ok(graph) = graph else {
        return (LaneStatus::Unavailable, Vec::new());
    };
    let work = &mut result.assisted_work;
    work.graph_edges = graph.edges.len();
    work.budget = graph.budget();
    result.assisted_interpreter_work = graph
        .scheme_statistics()
        .map_or(0, |stats| stats.interpreter_work);
    work.expansions = result.assisted_interpreter_work.min(config.max_expansions);
    if let Some(budget) = work.budget {
        return (LaneStatus::BudgetExhausted(budget), Vec::new());
    }
    if cancellation.is_cancelled() {
        return (LaneStatus::Cancelled, Vec::new());
    }
    if graph.letters != ordinary.letters {
        return (LaneStatus::Unavailable, Vec::new());
    }
    let evidence = match word_evidence(
        &graph,
        config,
        lexical_model.filter(|_| character_model.is_some()),
        work,
        cancellation,
        observer,
    ) {
        Ok(values) => values,
        Err(_) => return (LaneStatus::Cancelled, Vec::new()),
    };
    if let Some(budget) = work.budget {
        return (LaneStatus::BudgetExhausted(budget), Vec::new());
    }
    let scorer = Scorer {
        lexicon: graph.lexicon,
        graph: &graph,
        ranker: character_model.map_or(config.ranker, |_| Ranker::CharacterBigram),
        model: character_model.or(lexical_model),
        cancellation: Some(cancellation),
        lexical_cache: None,
    };
    let rank_limit = ASSISTED_SLOTS.min(config.output_k - 1);
    let end = graph.letters.len();
    // 0 尚未救援，1 已交换一次，2 已替换一次模糊音；状态内排序与词汇基线一致。
    let mut buckets: Vec<[Vec<Path>; 3]> = (0..=end).map(|_| Default::default()).collect();
    buckets[0][0].push(Path::default());
    let mut resident = 1;
    let traversal = observer.start(Phase::RescueTraversal);
    let completed = (|| {
        for position in 0..end {
            for (lane, paths) in std::mem::take(&mut buckets[position])
                .into_iter()
                .enumerate()
            {
                for path in paths {
                    for &index in &graph.outgoing[position] {
                        if cancellation.is_cancelled() {
                            return (LaneStatus::Cancelled, Vec::new());
                        }
                        if !expand_allowed(work, config) {
                            return (LaneStatus::BudgetExhausted(Budget::Expansions), Vec::new());
                        }
                        observer.count(SearchOperation::RescueEdgeVisits, 1);
                        let cost = graph.interpretation_cost(index);
                        if cost.abbreviations != 0 || cost.prefixes != 0 {
                            continue;
                        }
                        let next_lane = match (lane, cost.edits, cost.fuzzy) {
                            (_, 0, 0) => lane,
                            (0, 0, 1) if fuzzy => 2,
                            (0, 1, 0)
                                if transpose
                                    && graph.interpretation(index).is_some_and(|details| {
                                        details
                                            .arcs
                                            .iter()
                                            .flat_map(|arc| &arc.changes)
                                            .any(|change| change.kind == ChangeKind::Transpose)
                                    }) =>
                            {
                                1
                            }
                            _ => continue,
                        };
                        let target = graph.edges[index].end;
                        if target == end && next_lane == 0 {
                            continue;
                        }
                        if !resident_allowed(work, resident + 1, config) {
                            return (
                                LaneStatus::BudgetExhausted(Budget::ResidentPaths),
                                Vec::new(),
                            );
                        }
                        let bucket = &mut buckets[target][next_lane];
                        let old = bucket.len();
                        let width = if target == end {
                            rank_limit
                        } else {
                            ASSISTED_WIDTH
                        };
                        let full = old == width;
                        let cutoff =
                            (full && character_model.is_none()).then(|| bucket.last().unwrap());
                        if let Some(mut next) = scorer.extend(&path, index, cutoff, observer) {
                            if let Some(value) = evidence.get(index) {
                                apply_word_evidence(&mut next, *value);
                            }
                            if target == end && character_model.is_some() {
                                next = scorer.finish(next, observer);
                            }
                            insert_unique(bucket, next, width, observer);
                        }
                        if target != end && full {
                            work.beam_pruned += 1;
                        }
                        resident = resident - old + bucket.len();
                    }
                    resident -= 1;
                }
            }
        }
        (LaneStatus::Complete, Vec::new())
    })();
    observer.stop(Phase::RescueTraversal, traversal);
    if completed.0 != LaneStatus::Complete {
        return completed;
    }
    let materialize = observer.start(Phase::Materialize);
    let [_, corrected, fuzzy] = buckets.pop().unwrap();
    let mut paths = [corrected.into_iter(), fuzzy.into_iter()];
    let mut candidates = Vec::new();
    for _ in 0..rank_limit {
        for (source, paths) in [CandidateSource::Transposition, CandidateSource::Fuzzy]
            .into_iter()
            .zip(&mut paths)
        {
            if let Some(path) = paths.next() {
                let candidate = Candidate {
                    text: path.text,
                    score: path.score,
                    entry_ids: path
                        .ids
                        .into_iter()
                        .map(|id| graph.lexicon.entries[id].id.clone())
                        .collect(),
                    edge_indices: path.edges,
                    features: path.features,
                };
                candidates.push(AugmentedCandidate::from_graph(&graph, candidate, source));
            }
        }
    }
    observer.stop(Phase::Materialize, materialize);
    let status = if work.beam_pruned == 0 {
        LaneStatus::Complete
    } else {
        LaneStatus::Approximate
    };
    (status, candidates)
}

#[derive(Clone, Copy, Default)]
struct Row {
    ordinary: Option<usize>,
    character: Option<usize>,
}

impl Row {
    fn representative<'a>(
        self,
        ordinary: &'a [Candidate],
        characters: &'a [Candidate],
    ) -> (&'a Candidate, CandidateSource) {
        if let Some(index) = self.ordinary {
            (&ordinary[index], CandidateSource::Lexical)
        } else {
            (
                &characters[self.character.unwrap()],
                CandidateSource::Character,
            )
        }
    }

    fn fusion_rank(self) -> (usize, bool) {
        let lexical = self.ordinary.unwrap_or(usize::MAX);
        let character = self.character.unwrap_or(usize::MAX);
        (lexical.min(character), lexical > character)
    }
}

#[allow(clippy::too_many_arguments)]
fn fuse<O: Observer>(
    graph: &Lattice<'_>,
    ordinary: &SearchResult,
    characters: &[Candidate],
    rescued: Vec<AugmentedCandidate>,
    limit: usize,
    character_model: Option<&BigramModel>,
    result: &mut Augmentation,
    observer: &mut O,
) {
    let lexical = &ordinary.candidates;
    let mut by_text = BTreeMap::<&str, Row>::new();
    for (index, candidate) in lexical.iter().enumerate() {
        by_text.entry(&candidate.text).or_default().ordinary = Some(index);
        result.fusion_work += 1;
    }
    for (index, candidate) in characters.iter().enumerate() {
        by_text.entry(&candidate.text).or_default().character = Some(index);
        result.fusion_work += 1;
    }
    observer.count(
        SearchOperation::FusionBodyProbes,
        lexical.len() + characters.len(),
    );
    let mut rows: Vec<_> = by_text
        .values()
        .map(|&row| {
            result.fusion_work += 1;
            let first = row.ordinary == Some(0);
            let (candidate, _) = row.representative(lexical, characters);
            let key = (
                !first,
                candidate.features.interpretation_cost,
                Reverse(candidate.features.user_preference_units),
                row.fusion_rank(),
            );
            (key, row)
        })
        .collect();
    rows.sort_by(|a, b| {
        observer.count(SearchOperation::FusionComparisons, 1);
        a.0.cmp(&b.0)
    });
    if let (Some(model), Some(initial), Some(proposed)) = (
        character_model.and_then(|model| model.character.as_ref()),
        lexical.first(),
        characters.first(),
    ) && initial.text != proposed.text
        && initial.features.interpretation_cost == proposed.features.interpretation_cost
        && initial.features.user_preference_units == proposed.features.user_preference_units
    {
        let ordinary_support = model.direct_support(&initial.text);
        let proposed_support = model.direct_support(&proposed.text);
        if let (Some((length, before, ordinary_score)), Some((other_length, after, proposed_score))) =
            (ordinary_support, proposed_support)
            && length == other_length
            && length >= CONFIDENCE_MIN_LENGTH
        {
            let margin = proposed_score - ordinary_score;
            result.confidence = Some(ConfidenceEvidence {
                characters: length,
                ordinary_observed: before,
                proposed_observed: after,
                margin,
            });
            if supported_margin(length, before, after, margin) {
                let index = rows
                    .iter()
                    .position(|(_, row)| row.character == Some(0))
                    .unwrap();
                rows[..=index].rotate_right(1);
                result.promoted = true;
            }
        }
    }
    let mut supplements: Vec<AugmentedCandidate> = Vec::new();
    let mut rescue_sources = BTreeMap::<&str, Vec<CandidateSource>>::new();
    for rescue in &rescued {
        result.fusion_work += 1;
        observer.count(SearchOperation::FusionBodyProbes, 1);
        let sources = rescue_sources.entry(&rescue.candidate.text).or_default();
        if !sources.contains(&rescue.source) {
            sources.push(rescue.source);
        }
    }
    for rescue in &rescued {
        if supplements.len() == ASSISTED_SLOTS.min(limit - 1) {
            break;
        }
        result.fusion_work += 1;
        if !by_text.contains_key(rescue.candidate.text.as_str())
            && !supplements
                .iter()
                .any(|old| old.candidate.text == rescue.candidate.text)
        {
            let mut entry = rescue.clone();
            entry.merge_sources(&rescue_sources[entry.candidate.text.as_str()]);
            supplements.push(entry);
        }
    }
    for (_, row) in rows.into_iter().take(limit - supplements.len()) {
        result.fusion_work += 1;
        let (candidate, source) = row.representative(lexical, characters);
        let mut entry = AugmentedCandidate::from_graph(graph, candidate.clone(), source);
        if row.ordinary.is_some() && row.character.is_some() {
            entry.sources.push(CandidateSource::Character);
        }
        if let Some(sources) = rescue_sources.get(entry.candidate.text.as_str()) {
            entry.merge_sources(sources);
        }
        result.candidates.push(entry);
    }
    result.candidates.extend(supplements);
    if !result.candidates.is_empty() {
        let displayed: std::collections::BTreeSet<_> = result
            .candidates
            .iter()
            .map(|row| row.candidate.text.as_str())
            .collect();
        result.displaced_ordinary = lexical
            .iter()
            .filter(|original| !displayed.contains(original.text.as_str()))
            .map(|original| original.text.clone())
            .collect();
        result.fusion_work += lexical.len() + result.candidates.len();
    }
}

#[derive(Clone, Copy, Default)]
struct ResearchRow {
    ordinary: Option<usize>,
    pure: Option<usize>,
    mixed: Option<usize>,
    rescue: Option<usize>,
}

impl ResearchRow {
    fn novel<'a>(
        self,
        pure: &'a [Candidate],
        mixed: &'a [Candidate],
    ) -> Option<(&'a Candidate, CandidateSource, usize)> {
        match (self.pure, self.mixed) {
            (Some(p), Some(m)) if p <= m => Some((&pure[p], CandidateSource::Character, p)),
            (_, Some(m)) => Some((&mixed[m], CandidateSource::WordCharacter, m)),
            (Some(p), None) => Some((&pure[p], CandidateSource::Character, p)),
            (None, None) => None,
        }
    }

    fn record(self, candidate: &mut AugmentedCandidate, rescued: &[AugmentedCandidate]) {
        if self.pure.is_some() {
            candidate.merge_sources(&[CandidateSource::Character]);
        }
        if self.mixed.is_some() {
            candidate.merge_sources(&[CandidateSource::WordCharacter]);
        }
        if let Some(index) = self.rescue {
            candidate.merge_sources(&rescued[index].sources);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fuse_research<O: Observer>(
    graph: &Lattice<'_>,
    ordinary: &[Candidate],
    pure: &[Candidate],
    mixed: &[Candidate],
    rescued: &[AugmentedCandidate],
    fusion: ResearchFusion,
    result: &mut Augmentation,
    observer: &mut O,
) {
    let mut by_text = BTreeMap::<&str, ResearchRow>::new();
    for (index, candidate) in pure.iter().enumerate() {
        by_text.entry(&candidate.text).or_default().pure = Some(index);
    }
    for (index, candidate) in mixed.iter().enumerate() {
        by_text.entry(&candidate.text).or_default().mixed = Some(index);
    }
    for (index, candidate) in rescued.iter().enumerate() {
        by_text
            .entry(&candidate.candidate.text)
            .or_default()
            .rescue
            .get_or_insert(index);
    }
    let probes = pure.len() + mixed.len() + rescued.len();
    result.fusion_work += probes;
    observer.count(SearchOperation::FusionBodyProbes, probes);

    // 普通候选完整保留在原容量内。新候选只能占用已显式授权的追加位置。
    for candidate in ordinary {
        result.fusion_work += 1;
        let info = by_text.remove(candidate.text.as_str()).unwrap_or_default();
        let mut entry =
            AugmentedCandidate::from_graph(graph, candidate.clone(), CandidateSource::Lexical);
        info.record(&mut entry, rescued);
        result.candidates.push(entry);
    }
    result.research_fusion.as_mut().unwrap().protected = result.candidates.len();

    // 纠错保留合法改动的真实图边，且最多仍有原有的两个补充席位。
    let mut reserved = 0;
    for candidate in rescued {
        if reserved == ASSISTED_SLOTS || result.candidates.len() == fusion.limit {
            break;
        }
        result.fusion_work += 1;
        if let Some(info) = by_text.remove(candidate.candidate.text.as_str()) {
            let mut entry = candidate.clone();
            info.record(&mut entry, rescued);
            result.candidates.push(entry);
            reserved += 1;
        }
    }

    let mut supplemental: Vec<_> = by_text
        .values()
        .filter_map(|&info| {
            result.fusion_work += 1;
            let (candidate, source, rank) = info.novel(pure, mixed)?;
            let agreement = info.pure.is_some() && info.mixed.is_some();
            let strong_word = candidate.features.lexical_observed * 2 > candidate.features.words;
            // 一档来源共识会使该来源实际占据更多席位，平局仍确定。
            let gain = match fusion.policy {
                DeepFusion::Adaptive
                | DeepFusion::Unified
                | DeepFusion::UnifiedFrontier
                | DeepFusion::SelectiveFrontier => {
                    usize::from(agreement) + usize::from(strong_word)
                }
                _ => 0,
            };
            let key = (
                candidate.features.interpretation_cost,
                Reverse(candidate.features.user_preference_units),
                rank.saturating_sub(gain),
                rank,
                source == CandidateSource::WordCharacter,
            );
            Some((key, info, candidate, source))
        })
        .collect();
    supplemental.sort_by(|a, b| {
        observer.count(SearchOperation::FusionComparisons, 1);
        a.0.cmp(&b.0)
    });
    for (_, info, candidate, source) in supplemental
        .into_iter()
        .take(fusion.limit - result.candidates.len())
    {
        result.fusion_work += 1;
        let mut entry = AugmentedCandidate::from_graph(graph, candidate.clone(), source);
        info.record(&mut entry, rescued);
        result.candidates.push(entry);
    }
    if result.candidates.len() == ordinary.len() {
        result.candidates.clear();
    }
    if fusion.policy.unified() && !result.candidates.is_empty() {
        rank_research(ordinary, pure, mixed, rescued, result, observer);
    }
}

fn rank_research<O: Observer>(
    ordinary: &[Candidate],
    pure: &[Candidate],
    mixed: &[Candidate],
    rescued: &[AugmentedCandidate],
    result: &mut Augmentation,
    observer: &mut O,
) {
    let mut evidence = BTreeMap::<&str, ResearchRow>::new();
    for (rank, candidate) in ordinary.iter().enumerate() {
        evidence.entry(&candidate.text).or_default().ordinary = Some(rank);
    }
    for (rank, candidate) in pure.iter().enumerate() {
        evidence.entry(&candidate.text).or_default().pure = Some(rank);
    }
    for (rank, candidate) in mixed.iter().enumerate() {
        evidence.entry(&candidate.text).or_default().mixed = Some(rank);
    }
    for (rank, candidate) in rescued.iter().enumerate() {
        evidence
            .entry(&candidate.candidate.text)
            .or_default()
            .rescue
            .get_or_insert(rank);
    }
    let probes = ordinary.len() + pure.len() + mixed.len() + rescued.len();
    result.fusion_work += probes + result.candidates.len();
    observer.count(SearchOperation::FusionBodyProbes, probes);
    result.candidates.sort_by_cached_key(|entry| {
        let support = &evidence[entry.candidate.text.as_str()];
        let feature = &entry.candidate.features;
        let mut cost = feature.interpretation_cost;
        // 一个纠错路径只有得到两种评分对同一正文的支持时，才参与靠前展示。
        if cost.edits == 1
            && !entry.sources.contains(&CandidateSource::Lexical)
            && support.pure.is_some()
            && support.mixed.is_some()
            && feature.character_unknown == 0
        {
            cost.edits = 0;
        }
        let rank_score =
            |rank: Option<usize>, weight: usize| rank.map_or(0, |rank| weight * 1024 / (8 + rank));
        let character = rank_score(support.pure, 8);
        let word_character = rank_score(support.mixed, 6);
        // 字符和词字符共用底模。同一正文的次强支持只作小幅加成。
        let score = character.max(word_character)
            + character.min(word_character) / 4
            + rank_score(support.ordinary, 3)
            + rank_score(support.rescue, 2);
        (
            support.ordinary != Some(0),
            cost,
            Reverse(feature.user_preference_units),
            Reverse(score),
        )
    });
}
