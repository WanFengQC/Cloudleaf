use super::{
    AugmentationMode, Candidate, Config, ExperimentalDiagnostic, ExperimentalStrategy, LaneStatus,
    LanguageSnapshot, Lattice, LightweightRerank, ResearchLanguageSnapshot, SearchDiagnostic,
    SearchPath, SearchSnapshot, SentenceBackend, project_augmentation,
};
use cloudleaf_pinyin::SchemeConfig;
use cloudleaf_search::{
    Cancellation, LatticeSnapshot, SearchResult,
    augmentation::{
        DeepFusion, DeepFusionDiagnostics, LanguageOrder, LightweightResult, WordRankingTrace,
        augment_candidates_realtime, augment_candidates_with_fusion, rerank_ordinary,
        rerank_with_words,
    },
};
use cloudleaf_types::{CoreError, ErrorCode};
use std::sync::Arc;

pub const MAX_DEEP_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;
const STRATEGY_VERSION: &str = "cloudleaf-realtime-context-v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealtimeDiagnostic {
    pub scored: usize,
    pub comparisons: usize,
    pub character_transitions: usize,
    pub promoted: bool,
}

pub(super) struct DeepPreparation {
    graph: LatticeSnapshot,
    ordinary: SearchResult,
    fast_work: usize,
    bytes: usize,
}

impl DeepPreparation {
    pub(super) fn from_graph(
        graph: Lattice<'_>,
        ordinary: SearchResult,
        fast_work: usize,
        snapshot: &SearchSnapshot,
    ) -> Option<Self> {
        let graph = graph.detach();
        let bytes = graph.estimated_bytes()
            + snapshot
                .bounds(ordinary.candidates.len())
                .max_diagnostic_bytes;
        (bytes <= MAX_DEEP_SNAPSHOT_BYTES).then_some(Self {
            graph,
            ordinary,
            fast_work,
            bytes,
        })
    }
}

struct DeepOwner {
    identity: Arc<()>,
    revision: u64,
}

struct DeepBinding {
    owner: DeepOwner,
    projection: Option<DeepOwner>,
    snapshot: Arc<SearchSnapshot>,
    lexical: Arc<LanguageSnapshot>,
    character: Arc<LanguageSnapshot>,
    scheme: SchemeConfig,
    rerank: LightweightRerank,
    candidate_ids: Vec<String>,
    raw: String,
}

/// 只拥有固定词格、不可变资源与当前帧身份，不持有宿主或输入引擎。
pub struct DeepCandidateRequest {
    binding: DeepBinding,
    preparation: DeepPreparation,
    config: Config,
    display_limit: usize,
    previous_word: Option<String>,
    context_identity: Option<Arc<()>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WordResearchPolicy {
    pub order: LanguageOrder,
    pub selective_frontier: bool,
}

impl DeepCandidateRequest {
    pub fn estimated_bytes(&self) -> usize {
        self.preparation.bytes
    }

    pub fn compute(self, cancellation: &Cancellation) -> Result<DeepCandidateResult, CoreError> {
        self.compute_with_policy(cancellation, None, None)
    }

    pub fn compute_with_fusion(
        self,
        cancellation: &Cancellation,
        fusion: DeepFusion,
    ) -> Result<DeepCandidateResult, CoreError> {
        self.compute_with_policy(cancellation, Some(fusion), None)
    }

    /// 模型仅来自已经预载入的研究资源，不接触同步按键路径。
    pub fn compute_with_words(
        self,
        cancellation: &Cancellation,
        snapshot: &ResearchLanguageSnapshot,
        policy: WordResearchPolicy,
    ) -> Result<DeepCandidateResult, CoreError> {
        if snapshot.binding != self.binding.snapshot.version()
            || !snapshot
                .words
                .is_compatible_lexicon(&self.binding.snapshot.lexicon)
            || snapshot.words.source_policy_sha256().is_none()
            || snapshot
                .character
                .as_ref()
                .is_some_and(|model| !Arc::ptr_eq(model, &self.binding.character))
        {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "深度词级模型与当前资源不符",
            ));
        }
        let fusion = if policy.selective_frontier {
            DeepFusion::SelectiveFrontier
        } else {
            DeepFusion::Unified
        };
        self.compute_with_policy(cancellation, Some(fusion), Some((snapshot, policy.order)))
    }

    pub(crate) fn with_previous_word(mut self, previous: Option<String>, context: Arc<()>) -> Self {
        self.previous_word = previous;
        self.context_identity = Some(context);
        self
    }

    fn compute_with_policy(
        self,
        cancellation: &Cancellation,
        fusion: Option<DeepFusion>,
        words: Option<(&ResearchLanguageSnapshot, LanguageOrder)>,
    ) -> Result<DeepCandidateResult, CoreError> {
        let Self {
            binding,
            preparation,
            mut config,
            display_limit,
            previous_word,
            context_identity,
        } = self;
        let DeepPreparation {
            graph,
            ordinary,
            fast_work,
            ..
        } = preparation;
        config.max_expansions -= fast_work;
        let graph = graph
            .attach(&binding.snapshot.lexicon)
            .map_err(|_| CoreError::new(ErrorCode::InvalidConfig, "深度词格与词典身份不符"))?;
        let lexical_model = binding.lexical.snapshot.model();
        let character_model = binding.character.snapshot.model();
        let mut augmented = if let Some(policy) = fusion {
            augment_candidates_with_fusion(
                &graph,
                &ordinary,
                &config,
                &binding.scheme,
                lexical_model,
                character_model,
                policy,
                display_limit,
                cancellation,
            )
        } else {
            augment_candidates_realtime(
                &graph,
                &ordinary,
                &config,
                &binding.scheme,
                Some(lexical_model),
                Some(character_model),
                AugmentationMode::Context,
                cancellation,
            )
        };
        let word_ranking = words.map(|(snapshot, order)| {
            rerank_with_words(
                &graph,
                &ordinary,
                &mut augmented,
                &snapshot.words,
                character_model,
                previous_word.as_deref(),
                order,
                config.max_expansions,
                cancellation,
            )
        });
        if cancellation.is_cancelled() {
            return Err(CoreError::new(ErrorCode::StaleCandidate, "深度候选已取消"));
        }
        let mut experiment =
            ExperimentalDiagnostic::new(AugmentationMode::Context, Some(&binding.character));
        experiment.version = match fusion {
            None => STRATEGY_VERSION,
            Some(DeepFusion::Protected) => "cloudleaf-deep-protected-v1",
            Some(DeepFusion::Evidence) => "cloudleaf-deep-evidence-v1",
            Some(DeepFusion::Adaptive) => "cloudleaf-deep-adaptive-v1",
            Some(DeepFusion::Unified) => "cloudleaf-deep-unified-v1",
            Some(DeepFusion::UnifiedFrontier) => "cloudleaf-deep-unified-frontier-v1",
            Some(DeepFusion::SelectiveFrontier) => "cloudleaf-deep-selective-frontier-v1",
        };
        let research_version = words.map(|(model, order)| {
            experiment.version = order.version();
            format!(
                "{}:{}:{fusion:?}",
                binding.lexical.version(),
                model.version()
            )
        });
        let publish = matches!(
            augmented.context,
            LaneStatus::Complete | LaneStatus::Approximate
        ) || (matches!(
            fusion,
            Some(
                DeepFusion::Adaptive
                    | DeepFusion::Unified
                    | DeepFusion::UnifiedFrontier
                    | DeepFusion::SelectiveFrontier
            )
        ) && matches!(
            augmented.assisted,
            LaneStatus::Complete | LaneStatus::Approximate
        ));
        let fusion_diagnostic = augmented.research_fusion.clone();
        let (candidates, paths) = project_augmentation(
            &binding.snapshot,
            Some(
                research_version
                    .as_deref()
                    .unwrap_or(binding.lexical.version()),
            ),
            &binding.raw,
            &graph,
            &mut experiment,
            augmented,
            publish,
            None,
        );
        experiment.work.expansions += fast_work;
        Ok(DeepCandidateResult {
            binding,
            experiment,
            candidates,
            paths,
            cancellation: cancellation.clone(),
            fusion_diagnostic,
            word_ranking,
            context_identity,
        })
    }
}

pub struct DeepCandidateResult {
    binding: DeepBinding,
    pub(crate) experiment: ExperimentalDiagnostic,
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) paths: Vec<SearchPath>,
    cancellation: Cancellation,
    fusion_diagnostic: Option<DeepFusionDiagnostics>,
    word_ranking: Option<WordRankingTrace>,
    pub(crate) context_identity: Option<Arc<()>>,
}

impl DeepCandidateResult {
    pub fn is_publishable(&self) -> bool {
        !self.candidates.is_empty() && !self.cancellation.is_cancelled()
    }

    pub fn diagnostic(&self) -> &ExperimentalDiagnostic {
        &self.experiment
    }

    pub fn fusion_diagnostic(&self) -> Option<&DeepFusionDiagnostics> {
        self.fusion_diagnostic.as_ref()
    }

    pub fn word_ranking(&self) -> Option<&WordRankingTrace> {
        self.word_ranking.as_ref()
    }
}

impl SentenceBackend {
    pub(crate) fn set_deep_capture(&mut self, enabled: bool) {
        self.capture_deep = enabled;
        self.clear_deep_preparation();
    }

    pub(crate) fn clear_deep_preparation(&mut self) {
        self.prepared_deep = None;
    }

    pub(super) fn realtime_ranking(
        &self,
        ordinary: &SearchResult,
    ) -> Option<(LightweightResult, usize)> {
        let ExperimentalStrategy::Realtime { character, rerank } = &self.experiment else {
            return None;
        };
        if !ordinary.guaranteed || ordinary.waiting || ordinary.candidates.is_empty() {
            return None;
        }
        // 每个候选最多遍历一次正文，比较排序按候选数平方预留下界之外的余量。
        let count = ordinary.candidates.len();
        let upper = ordinary
            .candidates
            .iter()
            .map(|row| row.text.len() + 2)
            .sum::<usize>()
            + count * count;
        if ordinary.statistics.expansions + upper >= self.config.max_expansions {
            return None;
        }
        let ranking = rerank_ordinary(&ordinary.candidates, character.snapshot.model(), *rerank);
        let work = ranking.work();
        (ordinary.statistics.expansions + work < self.config.max_expansions)
            .then_some((ranking, work))
    }

    pub(super) fn finish_realtime(
        &self,
        ranking: LightweightResult,
        candidates: &mut Vec<Candidate>,
        diagnostic: &mut SearchDiagnostic,
    ) {
        let mut old: Vec<_> = std::mem::take(candidates).into_iter().map(Some).collect();
        let mut paths: Vec<_> = std::mem::take(&mut diagnostic.paths)
            .into_iter()
            .map(Some)
            .collect();
        candidates.extend(ranking.order.iter().map(|&rank| old[rank].take().unwrap()));
        diagnostic.paths.extend(
            ranking
                .order
                .iter()
                .map(|&rank| paths[rank].take().unwrap()),
        );
        diagnostic.finite_pool_only = true;
        diagnostic.guaranteed = false;
        diagnostic.realtime = Some(Box::new(RealtimeDiagnostic {
            scored: ranking.scored,
            comparisons: ranking.comparisons,
            character_transitions: ranking.character_transitions,
            promoted: ranking.promoted,
        }));
    }

    pub(crate) fn take_deep(
        &mut self,
        raw: &str,
        candidates: &[Candidate],
        revision: u64,
        display_limit: usize,
    ) -> Option<DeepCandidateRequest> {
        let ExperimentalStrategy::Realtime { character, rerank } = &self.experiment else {
            return None;
        };
        let preparation = *self.prepared_deep.take()?;
        if preparation.ordinary.raw_fallback != raw {
            return None;
        }
        Some(DeepCandidateRequest {
            binding: DeepBinding {
                owner: DeepOwner {
                    identity: self.deep_owner.as_ref()?.clone(),
                    revision,
                },
                projection: None,
                snapshot: self.snapshot.clone(),
                lexical: self.language.as_ref()?.clone(),
                character: character.clone(),
                scheme: self.scheme.clone(),
                rerank: *rerank,
                candidate_ids: candidates.iter().map(|row| row.id.clone()).collect(),
                raw: raw.to_owned(),
            },
            preparation,
            config: self.config.clone(),
            display_limit,
            previous_word: None,
            context_identity: None,
        })
    }

    pub(crate) fn bind_projection(
        &self,
        request: &mut DeepCandidateRequest,
        revision: u64,
        raw: &str,
        candidates: &[Candidate],
    ) -> bool {
        let Some(identity) = &self.deep_owner else {
            return false;
        };
        if self.capture_deep
            || request.binding.projection.is_some()
            || !self.matches_binding(&request.binding, raw, candidates)
        {
            return false;
        }
        request.binding.projection = Some(DeepOwner {
            identity: identity.clone(),
            revision,
        });
        true
    }

    pub(crate) fn matches_deep(
        &self,
        result: &DeepCandidateResult,
        revision: u64,
        raw: &str,
        candidates: &[Candidate],
    ) -> bool {
        let Some(identity) = &self.deep_owner else {
            return false;
        };
        let binding = &result.binding;
        std::iter::once(&binding.owner)
            .chain(binding.projection.as_ref())
            .any(|owner| owner.revision == revision && Arc::ptr_eq(&owner.identity, identity))
            && self.matches_binding(binding, raw, candidates)
    }

    fn matches_binding(&self, binding: &DeepBinding, raw: &str, candidates: &[Candidate]) -> bool {
        let ExperimentalStrategy::Realtime { character, rerank } = &self.experiment else {
            return false;
        };
        Arc::ptr_eq(&binding.snapshot, &self.snapshot)
            && self
                .language
                .as_ref()
                .is_some_and(|model| Arc::ptr_eq(&binding.lexical, model))
            && Arc::ptr_eq(&binding.character, character)
            && binding.rerank == *rerank
            && binding.scheme == self.scheme
            && binding.raw == raw
            && binding
                .candidate_ids
                .iter()
                .map(String::as_str)
                .eq(candidates.iter().map(|row| row.id.as_str()))
    }
}
