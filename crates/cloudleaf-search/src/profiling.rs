//! 仅显式研究入口读钟；默认入口使用零状态观察器，共用全部算法实现。
use crate::{BigramModel, Config, Lattice, Lexicon, SearchError, SearchResult};
use std::{collections::BTreeMap, time::Instant};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Phase {
    QueryTotal,
    Normalize,
    Lattice,
    SearchValidate,
    Traversal,
    Scoring,
    BucketSortDedup,
    FinalSortDedup,
    ContextRerank,
    Materialize,
    SchemeInterpret,
    SchemeIntersection,
    CharacterTraversal,
    CharacterScoring,
    SuffixReachability,
    PathMaterialize,
    BucketAdmission,
    TextDedup,
    RescueGraph,
    RescueTraversal,
    CandidateFusion,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Self::QueryTotal => "query_total",
            Self::Normalize => "normalize",
            Self::Lattice => "lattice",
            Self::SearchValidate => "search_validate",
            Self::Traversal => "traversal",
            Self::Scoring => "scoring",
            Self::BucketSortDedup => "bucket_sort_dedup",
            Self::FinalSortDedup => "final_sort_dedup",
            Self::ContextRerank => "context_rerank",
            Self::Materialize => "materialize",
            Self::SchemeInterpret => "scheme_interpret",
            Self::SchemeIntersection => "scheme_intersection",
            Self::CharacterTraversal => "character_traversal",
            Self::CharacterScoring => "character_scoring",
            Self::SuffixReachability => "suffix_reachability",
            Self::PathMaterialize => "path_materialize",
            Self::BucketAdmission => "bucket_admission",
            Self::TextDedup => "text_dedup",
            Self::RescueGraph => "rescue_graph",
            Self::RescueTraversal => "rescue_traversal",
            Self::CandidateFusion => "candidate_fusion",
        }
    }
}

/// 单独观测新方案的映射和词典交集；默认查询仍走原入口，无额外读钟。
pub fn profile_scheme_query<'a>(
    lexicon: &'a Lexicon,
    input: &str,
    config: &Config,
    scheme: &cloudleaf_pinyin::SchemeConfig,
    model: Option<&BigramModel>,
) -> (
    Result<(Lattice<'a>, SearchResult), SearchError>,
    Profile,
    cloudleaf_pinyin::InterpretationProfile,
) {
    profile_scheme_query_with_admission(
        lexicon,
        input,
        config,
        scheme,
        model,
        crate::SchemeAdmission::for_scheme(scheme),
    )
}

/// 以冻结输入比较触顶选边策略；输入核心继续使用生产策略。
pub fn profile_scheme_query_with_admission<'a>(
    lexicon: &'a Lexicon,
    input: &str,
    config: &Config,
    scheme: &cloudleaf_pinyin::SchemeConfig,
    model: Option<&BigramModel>,
    admission: crate::SchemeAdmission,
) -> (
    Result<(Lattice<'a>, SearchResult), SearchError>,
    Profile,
    cloudleaf_pinyin::InterpretationProfile,
) {
    if scheme.is_default() {
        let (result, profile) = profile_query(lexicon, input, config, model, None);
        return (
            result,
            profile,
            cloudleaf_pinyin::InterpretationProfile::default(),
        );
    }
    let mut profile = Profile::default();
    let mut interpretation = cloudleaf_pinyin::InterpretationProfile::default();
    let total = profile.start(Phase::QueryTotal);
    let result = (|| {
        config.validate()?;
        if input.len() > config.max_input_bytes {
            return Err(SearchError::new(
                crate::ErrorKind::InvalidInput,
                "原始输入超过搜索预算",
            ));
        }
        let stamp = profile.start(Phase::SchemeInterpret);
        let (hypotheses, measured) = cloudleaf_pinyin::interpret_profiled(input, scheme);
        interpretation = measured;
        profile.stop(Phase::SchemeInterpret, stamp);
        let hypotheses = hypotheses.map_err(|_| {
            SearchError::new(crate::ErrorKind::InvalidInput, "输入方案配置或按键无效")
        })?;
        let stamp = profile.start(Phase::SchemeIntersection);
        let graph = Lattice::from_phonetic(lexicon, input, config, scheme, hypotheses, admission);
        profile.stop(Phase::SchemeIntersection, stamp);
        let graph = graph?;
        crate::search::search_observed(lexicon, &graph, config, model, None, &mut profile)
            .map(|result| (graph, result))
    })();
    profile.stop(Phase::QueryTotal, total);
    (result, profile, interpretation)
}

#[derive(Clone, Debug, Default)]
pub struct Measurement {
    pub nanos: u128,
    pub calls: u64,
}

/// 显式剖析中，普通路径评分、比较和物化的操作计数。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum SearchOperation {
    ScoreAttempts,
    FinishScores,
    StaticFeatureReads,
    LexicalModelLookups,
    LexicalMemoHits,
    WordModelLookups,
    CharacterModelLookups,
    RankComparisons,
    BucketTextComparisons,
    FinalDedupInputs,
    ConstructedPaths,
    CopiedTextBytes,
    CopiedEntryIndices,
    CopiedEdgeIndices,
    PositionEdgeVisits,
    PositionLogicalExpansions,
    PositionBoundChecks,
    PositionSafelyExcluded,
    PositionBatchExcluded,
    CharacterEdgeVisits,
    CharacterMemoHits,
    CharacterWidthRejections,
    CharacterPrefixMerges,
    RescueEdgeVisits,
    FusionComparisons,
    FusionBodyProbes,
    PathTextReservations,
    PathEntryReservations,
    PathEdgeReservations,
    PositionBufferReuses,
    CompactRetainedSteps,
    CompactCopiedEdgeSlots,
}

impl SearchOperation {
    const ALL: [Self; 32] = [
        Self::ScoreAttempts,
        Self::FinishScores,
        Self::StaticFeatureReads,
        Self::LexicalModelLookups,
        Self::LexicalMemoHits,
        Self::WordModelLookups,
        Self::CharacterModelLookups,
        Self::RankComparisons,
        Self::BucketTextComparisons,
        Self::FinalDedupInputs,
        Self::ConstructedPaths,
        Self::CopiedTextBytes,
        Self::CopiedEntryIndices,
        Self::CopiedEdgeIndices,
        Self::PositionEdgeVisits,
        Self::PositionLogicalExpansions,
        Self::PositionBoundChecks,
        Self::PositionSafelyExcluded,
        Self::PositionBatchExcluded,
        Self::CharacterEdgeVisits,
        Self::CharacterMemoHits,
        Self::CharacterWidthRejections,
        Self::CharacterPrefixMerges,
        Self::RescueEdgeVisits,
        Self::FusionComparisons,
        Self::FusionBodyProbes,
        Self::PathTextReservations,
        Self::PathEntryReservations,
        Self::PathEdgeReservations,
        Self::PositionBufferReuses,
        Self::CompactRetainedSteps,
        Self::CompactCopiedEdgeSlots,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ScoreAttempts => "score_attempts",
            Self::FinishScores => "finish_scores",
            Self::StaticFeatureReads => "static_feature_reads",
            Self::LexicalModelLookups => "lexical_model_lookups",
            Self::LexicalMemoHits => "lexical_memo_hits",
            Self::WordModelLookups => "word_model_lookups",
            Self::CharacterModelLookups => "character_model_lookups",
            Self::RankComparisons => "rank_comparisons",
            Self::BucketTextComparisons => "bucket_text_comparisons",
            Self::FinalDedupInputs => "final_dedup_inputs",
            Self::ConstructedPaths => "constructed_paths",
            Self::CopiedTextBytes => "copied_text_bytes",
            Self::CopiedEntryIndices => "copied_entry_indices",
            Self::CopiedEdgeIndices => "copied_edge_indices",
            Self::PositionEdgeVisits => "position_edge_visits",
            Self::PositionLogicalExpansions => "position_logical_expansions",
            Self::PositionBoundChecks => "position_bound_checks",
            Self::PositionSafelyExcluded => "position_safely_excluded",
            Self::PositionBatchExcluded => "position_batch_excluded",
            Self::CharacterEdgeVisits => "character_edge_visits",
            Self::CharacterMemoHits => "character_memo_hits",
            Self::CharacterWidthRejections => "character_width_rejections",
            Self::CharacterPrefixMerges => "character_prefix_merges",
            Self::RescueEdgeVisits => "rescue_edge_visits",
            Self::FusionComparisons => "fusion_comparisons",
            Self::FusionBodyProbes => "fusion_body_probes",
            Self::PathTextReservations => "path_text_reservations",
            Self::PathEntryReservations => "path_entry_reservations",
            Self::PathEdgeReservations => "path_edge_reservations",
            Self::PositionBufferReuses => "position_buffer_reuses",
            Self::CompactRetainedSteps => "compact_retained_steps",
            Self::CompactCopiedEdgeSlots => "compact_copied_edge_slots",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    phases: BTreeMap<Phase, Measurement>,
    clock_reads: u64,
    operations: [u64; SearchOperation::ALL.len()],
}

impl Profile {
    pub fn phase(&self, phase: Phase) -> Option<&Measurement> {
        self.phases.get(&phase)
    }
    pub fn measurements(&self) -> impl Iterator<Item = (&Phase, &Measurement)> {
        self.phases.iter()
    }
    pub fn operation(&self, operation: SearchOperation) -> u64 {
        self.operations[operation as usize]
    }

    pub fn operations(&self) -> impl Iterator<Item = (SearchOperation, u64)> + '_ {
        SearchOperation::ALL
            .into_iter()
            .map(|operation| (operation, self.operation(operation)))
    }

    pub fn clock_reads(&self) -> u64 {
        self.clock_reads
    }
}

pub(crate) trait Observer {
    type Stamp;
    fn start(&mut self, phase: Phase) -> Self::Stamp;
    fn stop(&mut self, phase: Phase, stamp: Self::Stamp);
    #[inline(always)]
    fn count(&mut self, _operation: SearchOperation, _amount: usize) {}
}

pub(crate) struct Noop;
impl Observer for Noop {
    type Stamp = ();
    #[inline(always)]
    fn start(&mut self, _: Phase) {}
    #[inline(always)]
    fn stop(&mut self, _: Phase, _: ()) {}
}

impl Observer for Profile {
    type Stamp = Instant;
    fn start(&mut self, _: Phase) -> Instant {
        self.clock_reads += 1;
        Instant::now()
    }
    fn stop(&mut self, phase: Phase, stamp: Instant) {
        let nanos = stamp.elapsed().as_nanos();
        self.clock_reads += 1;
        let measurement = self.phases.entry(phase).or_default();
        measurement.nanos += nanos;
        measurement.calls += 1;
    }

    fn count(&mut self, operation: SearchOperation, amount: usize) {
        self.operations[operation as usize] += amount as u64;
    }
}

/// 显式离线阶段观测。桶排序嵌套于路径遍历，不能将所有阶段相加。
pub fn profile_query<'a>(
    lexicon: &'a Lexicon,
    input: &str,
    config: &Config,
    model: Option<&BigramModel>,
    left_word: Option<&str>,
) -> (Result<(Lattice<'a>, SearchResult), SearchError>, Profile) {
    let mut profile = Profile::default();
    let total = profile.start(Phase::QueryTotal);
    let result = Lattice::build_observed(lexicon, input, config, &mut profile).and_then(|graph| {
        crate::search::search_observed(lexicon, &graph, config, model, left_word, &mut profile)
            .map(|result| (graph, result))
    });
    profile.stop(Phase::QueryTotal, total);
    (result, profile)
}
