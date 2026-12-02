use super::{
    Noop, Path, Scorer, compare, expand_allowed, insert_unique, resident_allowed,
    search_graph_cancellable,
};
use crate::character::{BOS, CharacterModel};
use crate::profiling::{Observer, Phase, SearchOperation};
use crate::{
    BigramModel, Budget, Cancellation, Candidate, Config, ErrorKind, Features, Lattice, Method,
    Ranker, SearchError, SearchResult, Statistics,
};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
};

const MAX_INPUT: usize = 64;
const MAX_EDGES: usize = 16_384;
const MAX_EXPANSIONS: usize = 200_000;
const MAX_RESIDENT: usize = 50_000;
const MAX_WIDTH: usize = 256;
const TRANSITION_SLOTS: usize = 512;

#[path = "context_pool/compact_paths.rs"]
mod compact_paths;

pub(super) struct CharacterTransitions {
    entries: [(u64, i64); TRANSITION_SLOTS],
}

impl Default for CharacterTransitions {
    fn default() -> Self {
        Self {
            entries: [(u64::MAX, 0); TRANSITION_SLOTS],
        }
    }
}

impl CharacterTransitions {
    pub(super) fn transition<O: Observer>(
        &mut self,
        model: &CharacterModel,
        previous: u32,
        next: u32,
        observer: &mut O,
    ) -> i64 {
        let key = u64::from(previous) << 32 | u64::from(next);
        let index = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 55) as usize;
        let slot = &mut self.entries[index];
        if slot.0 == key {
            observer.count(SearchOperation::CharacterMemoHits, 1);
        } else {
            observer.count(SearchOperation::CharacterModelLookups, 1);
            *slot = (key, model.transition(previous, next));
        }
        slot.1
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct CharacterPool {
    pub candidates: Vec<Candidate>,
    pub raw_fallback: String,
    pub waiting: bool,
    pub graph_budget: Option<Budget>,
    pub work: Statistics,
    pub complete_for_score: bool,
    pub prefix_merges: usize,
    pub unreachable_extensions: usize,
    pub width_cutoff_rejections: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextSource {
    Lexical,
    Character,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FusionRank {
    pub source: ContextSource,
    pub lexical_rank: Option<usize>,
    pub character_rank: Option<usize>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct FusedPool {
    pub lexical: SearchResult,
    pub character: CharacterPool,
    pub display: Vec<FusionRank>,
    pub union_size: usize,
}

impl FusedPool {
    pub fn candidate(&self, rank: FusionRank) -> Option<&Candidate> {
        match rank.source {
            ContextSource::Lexical => self
                .lexical
                .candidates
                .get(rank.lexical_rank?.checked_sub(1)?),
            ContextSource::Character => self
                .character
                .candidates
                .get(rank.character_rank?.checked_sub(1)?),
        }
    }
}

fn bindings<'a>(
    graph: &Lattice<'_>,
    config: &Config,
    character: &'a BigramModel,
) -> Result<&'a CharacterModel, SearchError> {
    config.validate()?;
    if config.max_expansions > MAX_EXPANSIONS
        || config.max_resident_paths > MAX_RESIDENT
        || graph.raw().len() > MAX_INPUT.min(config.max_input_bytes)
        || graph.letters().len() > MAX_INPUT.min(config.max_letters)
        || graph.edges().len() > MAX_EDGES.min(config.max_edges)
        || config.beam_width > MAX_WIDTH
    {
        return Err(SearchError::new(
            ErrorKind::InvalidConfig,
            "字符候选池超出研究预算",
        ));
    }
    character
        .character
        .as_ref()
        .filter(|_| character.is_compatible_lexicon(graph.lexicon))
        .ok_or_else(|| SearchError::new(ErrorKind::InvalidModel, "字符候选池需要已绑定的字符模型"))
}

fn prepared(graph: &Lattice<'_>) -> CharacterPool {
    CharacterPool {
        candidates: Vec::new(),
        raw_fallback: graph.raw().to_owned(),
        waiting: graph.waiting(),
        graph_budget: graph.budget(),
        work: Statistics {
            graph_edges: graph.edges().len(),
            budget: graph.budget(),
            ..Statistics::default()
        },
        complete_for_score: false,
        prefix_merges: 0,
        unreachable_extensions: 0,
        width_cutoff_rejections: 0,
    }
}

fn retained_positions(
    graph: &Lattice<'_>,
    config: &Config,
    work: &mut Statistics,
    cancel: &Cancellation,
) -> Result<Vec<bool>, SearchError> {
    let end = graph.letters().len();
    if let Some(retained) = graph.retained_suffix() {
        return Ok((0..=end)
            .map(|position| retained.contains(position))
            .collect());
    }
    let mut reachable = vec![false; end + 1];
    reachable[end] = true;
    for pos in (0..end).rev() {
        for &edge in &graph.outgoing[pos] {
            cancel.check()?;
            if !expand_allowed(work, config) {
                return Ok(Vec::new());
            }
            if reachable[graph.edges[edge].end] {
                reachable[pos] = true;
                break;
            }
        }
    }
    Ok(reachable)
}

type Fingerprint = (u16, u64);
type Fingerprints = HashMap<Fingerprint, usize>;

fn fingerprint(path: &Path) -> Fingerprint {
    let mut hash = DefaultHasher::new();
    path.text.hash(&mut hash);
    (path.features.interpretation_cost.edits, hash.finish())
}

fn remove_fingerprint(index: &mut Fingerprints, key: Fingerprint) {
    let count = index.get_mut(&key).expect("索引只持有桶内路径");
    *count -= 1;
    if *count == 0 {
        index.remove(&key);
    }
}

fn retain_prefix<O: Observer>(
    bucket: &mut Vec<Path>,
    next: Path,
    width: usize,
    result: &mut CharacterPool,
    observer: &mut O,
    mut fingerprints: Option<&mut Fingerprints>,
) {
    let sort = observer.start(Phase::BucketSortDedup);
    let text = observer.start(Phase::TextDedup);
    let key = fingerprints.as_ref().map(|_| fingerprint(&next));
    // 指纹命中只恢复正文比较，碰撞不能参与合并或排序。
    let duplicate = if key
        .zip(fingerprints.as_ref())
        .is_some_and(|(key, index)| !index.contains_key(&key))
    {
        None
    } else {
        bucket.iter().position(|old| {
            if old.features.interpretation_cost.edits == next.features.interpretation_cost.edits {
                observer.count(SearchOperation::BucketTextComparisons, 1);
                old.text == next.text
            } else {
                false
            }
        })
    };
    observer.stop(Phase::TextDedup, text);
    if let Some(index) = duplicate {
        result.prefix_merges += 1;
        observer.count(SearchOperation::CharacterPrefixMerges, 1);
        observer.count(SearchOperation::RankComparisons, 1);
        // 同一正文与编辑余量共享后续状态。非空词条避免同正文的词条序列发生真前缀关系。
        if !compare(&next, &bucket[index]).is_lt() {
            observer.stop(Phase::BucketSortDedup, sort);
            return;
        }
        let removed = bucket.remove(index);
        if let Some(index) = &mut fingerprints {
            remove_fingerprint(index, fingerprint(&removed));
        }
    } else if bucket.len() == width {
        result.work.beam_pruned += 1;
    }
    let insertion = bucket.partition_point(|path| {
        observer.count(SearchOperation::RankComparisons, 1);
        !compare(path, &next).is_gt()
    });
    if insertion < width {
        bucket.insert(insertion, next);
        if let Some(index) = fingerprints {
            *index.entry(key.expect("索引与指纹配对")).or_default() += 1;
            if bucket.len() > width {
                let removed = bucket.pop().expect("满桶淘汰最后一项");
                remove_fingerprint(index, fingerprint(&removed));
            }
        } else {
            bucket.truncate(width);
        }
    }
    observer.stop(Phase::BucketSortDedup, sort);
}

#[allow(clippy::too_many_arguments)]
fn character_paths<O: Observer>(
    scorer: &Scorer<'_>,
    config: &Config,
    previous: u32,
    reachable: &[bool],
    reject_before_materializing: bool,
    result: &mut CharacterPool,
    observer: &mut O,
    mut transitions: Option<&mut CharacterTransitions>,
    word_evidence: &[Option<i64>],
    indexed: bool,
) -> Vec<Path> {
    let end = scorer.graph.letters().len();
    let mut buckets: Vec<Vec<Path>> = (0..end).map(|_| Vec::new()).collect();
    let mut fingerprints: Vec<Fingerprints> = if indexed {
        (0..end).map(|_| Fingerprints::new()).collect()
    } else {
        Vec::new()
    };
    buckets[0].push(Path {
        last_character: Some(previous),
        ..Path::default()
    });
    let mut complete = Vec::new();
    result.work.resident_high_water = 1;
    let mut resident = 1;
    for pos in 0..end {
        if let Some(index) = fingerprints.get_mut(pos) {
            *index = Fingerprints::new();
        }
        for prefix in std::mem::take(&mut buckets[pos]) {
            for &edge in &scorer.graph.outgoing[pos] {
                if scorer.cancelled() || !expand_allowed(&mut result.work, config) {
                    return complete;
                }
                observer.count(SearchOperation::CharacterEdgeVisits, 1);
                let target = scorer.graph.edges[edge].end;
                if !reachable[target] {
                    result.unreachable_extensions += 1;
                    continue;
                }
                if !resident_allowed(&mut result.work, resident + 1, config) {
                    return complete;
                }
                let cutoff = (word_evidence.is_empty()
                    && reject_before_materializing
                    && target != end
                    && buckets[target].len() == config.beam_width
                    && prefix
                        .features
                        .interpretation_cost
                        .plus(scorer.graph.interpretation_cost(edge))
                        .edits
                        <= scorer.graph.max_edit_cost())
                .then(|| buckets[target].last().unwrap());
                // 使用同一比较规则排除严格较差的记录；句末 EOS 评分仍完整执行。
                let Some(mut next) = scorer.extend_observed(
                    &prefix,
                    edge,
                    cutoff,
                    observer,
                    transitions.as_deref_mut(),
                ) else {
                    let rejected = usize::from(cutoff.is_some());
                    result.width_cutoff_rejections += rejected;
                    observer.count(SearchOperation::CharacterWidthRejections, rejected);
                    continue;
                };
                if let Some(evidence) = word_evidence.get(edge) {
                    apply_word_evidence(&mut next, *evidence);
                }
                let target_bucket = if target == end {
                    &mut complete
                } else {
                    &mut buckets[target]
                };
                let before = target_bucket.len();
                if target == end {
                    let finished = scorer.finish(next, observer);
                    insert_unique(target_bucket, finished, config.output_k, observer);
                } else {
                    retain_prefix(
                        target_bucket,
                        next,
                        config.beam_width,
                        result,
                        observer,
                        fingerprints.get_mut(target),
                    );
                }
                resident = resident - before + target_bucket.len();
            }
            resident -= 1;
        }
    }
    complete
}

/// 只供显式研究。预算耗尽时返回已完成的合法候选，并披露截断事实。
pub fn research_character_pool(
    graph: &Lattice<'_>,
    config: &Config,
    character: &BigramModel,
    previous_character: Option<char>,
    cancellation: &Cancellation,
) -> Result<CharacterPool, SearchError> {
    bounded_character_pool(
        graph,
        config,
        character,
        previous_character,
        cancellation,
        false,
        &mut Noop,
        None,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bounded_character_pool<O: Observer>(
    graph: &Lattice<'_>,
    config: &Config,
    character: &BigramModel,
    previous_character: Option<char>,
    cancellation: &Cancellation,
    reject_before_materializing: bool,
    observer: &mut O,
    transitions: Option<&mut CharacterTransitions>,
    lexical: Option<&BigramModel>,
    indexed: bool,
) -> Result<CharacterPool, SearchError> {
    let direct = indexed
        .then_some(cfg!(feature = "compact-character-research"))
        .filter(|compact| *compact || cfg!(feature = "direct-character-index-research"));
    character_pool_with_body(
        graph,
        config,
        character,
        previous_character,
        cancellation,
        reject_before_materializing,
        observer,
        transitions,
        lexical,
        indexed,
        direct,
    )
}

#[allow(clippy::too_many_arguments)]
fn character_pool_with_body<O: Observer>(
    graph: &Lattice<'_>,
    config: &Config,
    character: &BigramModel,
    previous_character: Option<char>,
    cancellation: &Cancellation,
    reject_before_materializing: bool,
    observer: &mut O,
    transitions: Option<&mut CharacterTransitions>,
    lexical: Option<&BigramModel>,
    indexed: bool,
    direct: Option<bool>,
) -> Result<CharacterPool, SearchError> {
    cancellation.check()?;
    let model = bindings(graph, config, character)?;
    let mut result = prepared(graph);
    if !graph.waiting() && !graph.letters().is_empty() {
        let suffix = observer.start(Phase::SuffixReachability);
        let reachable = retained_positions(graph, config, &mut result.work, cancellation);
        observer.stop(Phase::SuffixReachability, suffix);
        let reachable = reachable?;
        if reachable.first() == Some(&true) {
            let word_evidence = word_evidence(
                graph,
                config,
                lexical,
                &mut result.work,
                cancellation,
                observer,
            )?;
            if result.work.budget.is_some() {
                return Ok(result);
            }
            let scorer = Scorer {
                lexicon: graph.lexicon,
                graph,
                ranker: Ranker::CharacterBigram,
                model: Some(character),
                cancellation: Some(cancellation),
                lexical_cache: None,
            };
            let previous = previous_character.map_or(BOS, |value| model.known(value));
            let traversal = observer.start(Phase::CharacterTraversal);
            let paths = if let Some(compact) = direct {
                compact_paths::character_paths(
                    &scorer,
                    config,
                    previous,
                    &reachable,
                    reject_before_materializing,
                    &mut result,
                    observer,
                    transitions,
                    &word_evidence,
                    compact,
                )
            } else {
                character_paths(
                    &scorer,
                    config,
                    previous,
                    &reachable,
                    reject_before_materializing,
                    &mut result,
                    observer,
                    transitions,
                    &word_evidence,
                    indexed,
                )
            };
            observer.stop(Phase::CharacterTraversal, traversal);
            let materialize = observer.start(Phase::Materialize);
            result.candidates = paths
                .into_iter()
                .map(|path| Candidate {
                    text: path.text,
                    score: path.score,
                    entry_ids: path
                        .ids
                        .into_iter()
                        .map(|id| graph.lexicon.entries[id].id.clone())
                        .collect(),
                    edge_indices: path.edges,
                    features: path.features,
                })
                .collect();
            observer.stop(Phase::Materialize, materialize);
        }
    }
    cancellation.check()?;
    result.complete_for_score = result.work.budget.is_none()
        && result.work.beam_pruned == 0
        && result.width_cutoff_rejections == 0;
    Ok(result)
}

/// 词级观测是一项额外证据，不把词频缺失值解释成低频。
pub(super) fn word_evidence<O: Observer>(
    graph: &Lattice<'_>,
    config: &Config,
    lexical: Option<&BigramModel>,
    work: &mut Statistics,
    cancellation: &Cancellation,
    observer: &mut O,
) -> Result<Vec<Option<i64>>, SearchError> {
    let Some(model) = lexical.filter(|model| model.has_lexical_signal()) else {
        return Ok(Vec::new());
    };
    let mut evidence = Vec::with_capacity(graph.edges().len());
    for edge in graph.edges() {
        cancellation.check()?;
        if !expand_allowed(work, config) {
            return Ok(Vec::new());
        }
        let term = &graph.lexicon.entries[edge.entry];
        observer.count(SearchOperation::LexicalModelLookups, 1);
        // 只给明确收录的多字词提供有限权重，避免逐字切分累积正分。
        let units = model
            .lexical_units(&term.id)
            .filter(|_| term.text.chars().nth(1).is_some());
        evidence.push(units);
    }
    Ok(evidence)
}

pub(super) fn apply_word_evidence(path: &mut Path, evidence: Option<i64>) {
    apply_word_features(&mut path.features, &mut path.score, evidence);
}

fn apply_word_features(features: &mut Features, score: &mut i64, evidence: Option<i64>) {
    match evidence {
        Some(units) => {
            features.lexical_observed += 1;
            features.lexical_units += units;
            *score += units / 4;
        }
        None => features.lexical_missing += 1,
    }
}

fn display_ranks(lexical: &[Candidate], character: &[Candidate]) -> Vec<FusionRank> {
    let mut display = Vec::with_capacity(lexical.len() + character.len());
    for index in 0..lexical.len().max(character.len()) {
        if let Some(c) = lexical.get(index) {
            let character_rank = character
                .iter()
                .position(|path| path.text == c.text)
                .map(|i| i + 1);
            if character_rank.is_none_or(|rank| rank > index) {
                display.push(FusionRank {
                    source: ContextSource::Lexical,
                    lexical_rank: Some(index + 1),
                    character_rank,
                });
            }
        }
        if let Some(c) = character.get(index) {
            let lexical_rank = lexical
                .iter()
                .position(|path| path.text == c.text)
                .map(|i| i + 1);
            if lexical_rank.is_none_or(|rank| rank > index + 1) {
                display.push(FusionRank {
                    source: ContextSource::Character,
                    lexical_rank,
                    character_rank: Some(index + 1),
                });
            }
        }
    }
    display
}

/// 词汇池先运行，使用同一总预算的余量生成字符池。跨来源只比较名次，不比较原始分数。
pub fn research_fused_pool(
    graph: &Lattice<'_>,
    config: &Config,
    character: &BigramModel,
    lexical: &BigramModel,
    previous_character: Option<char>,
    cancellation: &Cancellation,
) -> Result<FusedPool, SearchError> {
    cancellation.check()?;
    bindings(graph, config, character)?;
    if config.context_pool > crate::MAX_RESEARCH_POOL {
        return Err(SearchError::new(
            ErrorKind::InvalidConfig,
            "融合候选池超出研究上限",
        ));
    }
    let lexical_config = Config {
        ranker: Ranker::Lexical,
        method: Method::PositionDag,
        ..config.clone()
    };
    let lexical = search_graph_cancellable(
        graph.lexicon,
        graph,
        &lexical_config,
        Some(lexical),
        None,
        cancellation,
    )?;
    let mut characters_config = config.clone();
    characters_config.output_k = config.context_pool;
    characters_config.max_expansions -= lexical.statistics.expansions;
    characters_config.max_resident_paths -= lexical.candidates.len();
    let character =
        if characters_config.max_expansions == 0 || characters_config.max_resident_paths == 0 {
            let mut result = prepared(graph);
            result.work.budget = Some(if characters_config.max_expansions == 0 {
                Budget::Expansions
            } else {
                Budget::ResidentPaths
            });
            result
        } else {
            research_character_pool(
                graph,
                &characters_config,
                character,
                previous_character,
                cancellation,
            )?
        };
    let display = display_ranks(&lexical.candidates, &character.candidates);
    let union_size = display.len();
    let mut fused = FusedPool {
        lexical,
        character,
        display: Vec::new(),
        union_size,
    };
    let mut display = display;
    // 词汇首选固定。其余相同解释／学习级内按来源交替，原文和纠错的保护级别不变。
    let fixed = usize::from(!fused.lexical.candidates.is_empty());
    display[fixed..].sort_by(|left, right| {
        let left = &fused.candidate(*left).unwrap().features;
        let right = &fused.candidate(*right).unwrap().features;
        left.interpretation_cost
            .cmp(&right.interpretation_cost)
            .then_with(|| right.user_preference_units.cmp(&left.user_preference_units))
    });
    display.truncate(config.output_k);
    fused.display = display;
    cancellation.check()?;
    Ok(fused)
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    use crate::{LanguageModelSnapshot, Lexicon};

    struct CancelAfterVisit {
        cancellation: Cancellation,
        visits: usize,
    }

    impl Observer for CancelAfterVisit {
        type Stamp = ();

        fn start(&mut self, _: Phase) {}
        fn stop(&mut self, _: Phase, _: ()) {}

        fn count(&mut self, operation: SearchOperation, amount: usize) {
            if operation == SearchOperation::CharacterEdgeVisits {
                self.visits += amount;
                self.cancellation.cancel();
            }
        }
    }

    #[test]
    fn fingerprint_hits_still_require_exact_body_and_edit_identity() {
        let config = Config::default();
        let lexicon = Lexicon::from_tsv("# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\nword\tma\t妈\t\tunknown\t\tfixture\tma\tMIT\n").unwrap();
        let graph = Lattice::build(&lexicon, "ma", &config).unwrap();
        let mut result = prepared(&graph);
        let a = Path {
            text: "妈".into(),
            score: 2,
            ..Path::default()
        };
        let b = Path {
            text: "马".into(),
            score: 1,
            ..Path::default()
        };
        let mut index = Fingerprints::from([(fingerprint(&a), 1), (fingerprint(&b), 1)]);
        let mut bucket = vec![a];
        retain_prefix(&mut bucket, b, 2, &mut result, &mut Noop, Some(&mut index));
        assert_eq!(
            bucket
                .iter()
                .map(|path| path.text.as_str())
                .collect::<Vec<_>>(),
            ["妈", "马"]
        );
        assert_eq!(result.prefix_merges, 0);
    }

    fn fixture() -> (Lexicon, LanguageModelSnapshot, Config) {
        const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let dictionary = Lexicon::from_tsv(
            "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\nword\tma\t妈\t\tunknown\t\tfixture\tma\tMIT\nalt\tma\t马\t\tunknown\t\tfixture\tma-alt\tMIT\n",
        ).unwrap();
        let model = format!(
            "# cloudleaf-language-v1\nlexicon_sha256\t{SHA}\nsource_sha256\t{SHA}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t妈\t10\n妈\t<eos>\t10\n"
        );
        let model = LanguageModelSnapshot::from_tsv(&model, &dictionary, SHA).unwrap();
        (dictionary, model, Config::default())
    }

    #[test]
    fn indexed_character_prefixes_preserve_results_and_budget_accounting() {
        let (dictionary, model, config) = fixture();
        let graph = Lattice::build(&dictionary, "mamamamama", &config).unwrap();
        for max_expansions in [15, config.max_expansions] {
            let config = Config {
                max_expansions,
                beam_width: 8,
                ..config.clone()
            };
            let search = |indexed, direct| {
                character_pool_with_body(
                    &graph,
                    &config,
                    model.model(),
                    None,
                    &Cancellation::default(),
                    true,
                    &mut Noop,
                    Some(&mut CharacterTransitions::default()),
                    None,
                    indexed,
                    direct,
                )
                .unwrap()
            };
            let baseline = search(false, None);
            assert_eq!(baseline, search(true, None));
            assert_eq!(baseline, search(true, Some(false)));
            assert_eq!(baseline, search(true, Some(true)));
        }
    }

    #[test]
    fn character_work_stops_inside_traversal_after_cancellation() {
        let (dictionary, model, config) = fixture();
        let graph = Lattice::build(&dictionary, "mamamamama", &config).unwrap();
        for (indexed, direct) in [
            (false, None),
            (true, None),
            (true, Some(false)),
            (true, Some(true)),
        ] {
            let cancellation = Cancellation::default();
            let mut observer = CancelAfterVisit {
                cancellation: cancellation.clone(),
                visits: 0,
            };
            let result = character_pool_with_body(
                &graph,
                &config,
                model.model(),
                None,
                &cancellation,
                true,
                &mut observer,
                Some(&mut CharacterTransitions::default()),
                None,
                indexed,
                direct,
            );
            assert_eq!(result.unwrap_err().kind, ErrorKind::Cancelled);
            assert_eq!(observer.visits, 1);
        }
    }
}
