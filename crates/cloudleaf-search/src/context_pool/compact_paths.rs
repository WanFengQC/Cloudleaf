use super::{
    CharacterPool, CharacterTransitions, Fingerprint, MAX_INPUT, Path, Scorer, apply_word_features,
    expand_allowed, resident_allowed,
};
use crate::profiling::{Observer, Phase, SearchOperation};
use crate::search::{PathBuffers, PathScore};
use crate::{Config, Features, Lattice};
use std::{cmp::Ordering, collections::HashMap};

const HASH_BASE: u64 = 0x9e37_79b9_7f4a_7c15;

#[derive(Clone, Copy, Default)]
struct BodyKey {
    hash: u64,
    bytes: usize,
}

impl BodyKey {
    fn append(self, block: WordKey) -> Self {
        Self {
            hash: self
                .hash
                .wrapping_mul(block.factor)
                .wrapping_add(block.key.hash),
            bytes: self.bytes + block.key.bytes,
        }
    }

    fn with_edits(self, edits: u16) -> Fingerprint {
        (edits, self.hash)
    }
}

#[derive(Clone, Copy)]
struct WordKey {
    key: BodyKey,
    factor: u64,
}

fn word_key(text: &str) -> WordKey {
    let mut hash = 0u64;
    let mut factor = 1u64;
    for byte in text.bytes() {
        factor = factor.wrapping_mul(HASH_BASE);
        hash = hash
            .wrapping_mul(HASH_BASE)
            .wrapping_add(u64::from(byte) + 1);
    }
    WordKey {
        key: BodyKey {
            hash,
            bytes: text.len(),
        },
        factor,
    }
}

fn edge_text<'a>(graph: &'a Lattice<'_>, edge: usize) -> &'a str {
    &graph.lexicon.entries[graph.edges()[edge].entry].text
}

trait Body: Sized + Default {
    const EAGER: bool;
    fn child<O: Observer>(&self, graph: &Lattice<'_>, edge: usize, observer: &mut O) -> Self;
    fn ids<'a>(&'a self, graph: &'a Lattice<'_>) -> impl Iterator<Item = usize> + 'a;
    fn edges(&self) -> impl Iterator<Item = usize> + '_;
    fn same_extension(
        &self,
        graph: &Lattice<'_>,
        prefix: &Self,
        edge: usize,
        eager: Option<&Self>,
    ) -> bool;
    fn materialize<O: Observer>(
        self,
        graph: &Lattice<'_>,
        bytes: usize,
        observer: &mut O,
    ) -> PathBuffers;
}

impl Body for PathBuffers {
    const EAGER: bool = true;

    fn child<O: Observer>(&self, graph: &Lattice<'_>, edge: usize, observer: &mut O) -> Self {
        let word = edge_text(graph, edge);
        let stamp = observer.start(Phase::PathMaterialize);
        observer.count(SearchOperation::ConstructedPaths, 1);
        observer.count(
            SearchOperation::CopiedTextBytes,
            self.text.len() + word.len(),
        );
        observer.count(SearchOperation::CopiedEntryIndices, self.ids.len());
        observer.count(SearchOperation::CopiedEdgeIndices, self.edges.len());
        observer.count(SearchOperation::PathTextReservations, 1);
        observer.count(SearchOperation::PathEntryReservations, 1);
        observer.count(SearchOperation::PathEdgeReservations, 1);
        let mut text = String::with_capacity(self.text.len() + word.len());
        text.push_str(&self.text);
        text.push_str(word);
        let mut ids = Vec::with_capacity(self.ids.len() + 1);
        ids.extend_from_slice(&self.ids);
        ids.push(graph.edges()[edge].entry);
        let mut edges = Vec::with_capacity(self.edges.len() + 1);
        edges.extend_from_slice(&self.edges);
        edges.push(edge);
        observer.stop(Phase::PathMaterialize, stamp);
        Self { text, ids, edges }
    }

    fn ids<'a>(&'a self, _: &'a Lattice<'_>) -> impl Iterator<Item = usize> + 'a {
        self.ids.iter().copied()
    }

    fn edges(&self) -> impl Iterator<Item = usize> + '_ {
        self.edges.iter().copied()
    }

    fn same_extension(&self, _: &Lattice<'_>, _: &Self, _: usize, eager: Option<&Self>) -> bool {
        self.text == eager.expect("直接索引对照仍完整构造路径").text
    }

    fn materialize<O: Observer>(self, _: &Lattice<'_>, _: usize, _: &mut O) -> PathBuffers {
        self
    }
}

struct EdgeSteps {
    count: usize,
    values: [u16; MAX_INPUT],
}

impl Default for EdgeSteps {
    fn default() -> Self {
        Self {
            count: 0,
            values: [0; MAX_INPUT],
        }
    }
}

impl Body for EdgeSteps {
    const EAGER: bool = false;

    fn child<O: Observer>(&self, _: &Lattice<'_>, edge: usize, observer: &mut O) -> Self {
        let count = self.count + 1;
        // 已校验的词格至多 16,384 条边。每步消耗至少一个输入位置，故链长不超过 64。
        let mut values = self.values;
        values[self.count] = edge as u16;
        observer.count(SearchOperation::CompactRetainedSteps, 1);
        observer.count(SearchOperation::CompactCopiedEdgeSlots, values.len());
        Self { count, values }
    }

    fn ids<'a>(&'a self, graph: &'a Lattice<'_>) -> impl Iterator<Item = usize> + 'a {
        self.edges().map(|edge| graph.edges()[edge].entry)
    }

    fn edges(&self) -> impl Iterator<Item = usize> + '_ {
        self.values[..self.count].iter().copied().map(usize::from)
    }

    fn same_extension(
        &self,
        graph: &Lattice<'_>,
        prefix: &Self,
        edge: usize,
        _: Option<&Self>,
    ) -> bool {
        let mut a = self.edges().map(|edge| edge_text(graph, edge).as_bytes());
        let mut b = prefix
            .edges()
            .chain([edge])
            .map(|edge| edge_text(graph, edge).as_bytes());
        let (mut left, mut right): (&[u8], &[u8]) = (&[], &[]);
        // UTF-8 正文相同的路径可以有不同词界，按当前两块的公共长度进行校验。
        loop {
            if left.is_empty() {
                left = a.next().unwrap_or(&[]);
            }
            if right.is_empty() {
                right = b.next().unwrap_or(&[]);
            }
            let size = left.len().min(right.len());
            if size == 0 {
                return left.is_empty() && right.is_empty();
            }
            if left[..size] != right[..size] {
                return false;
            }
            left = &left[size..];
            right = &right[size..];
        }
    }

    fn materialize<O: Observer>(
        self,
        graph: &Lattice<'_>,
        bytes: usize,
        observer: &mut O,
    ) -> PathBuffers {
        let stamp = observer.start(Phase::PathMaterialize);
        observer.count(SearchOperation::ConstructedPaths, 1);
        observer.count(SearchOperation::CopiedTextBytes, bytes);
        observer.count(SearchOperation::PathTextReservations, 1);
        observer.count(SearchOperation::PathEntryReservations, 1);
        observer.count(SearchOperation::PathEdgeReservations, 1);
        let mut text = String::with_capacity(bytes);
        let mut ids = Vec::with_capacity(self.count);
        let mut edges = Vec::with_capacity(self.count);
        for edge in self.edges() {
            text.push_str(edge_text(graph, edge));
            ids.push(graph.edges()[edge].entry);
            edges.push(edge);
        }
        observer.stop(Phase::PathMaterialize, stamp);
        PathBuffers { text, ids, edges }
    }
}

struct Retained<B> {
    score: PathScore,
    key: BodyKey,
    body: B,
}

struct Draft<'a, B> {
    parent: &'a B,
    edge: usize,
    score: PathScore,
    key: BodyKey,
    eager: Option<B>,
}

fn rank(a: &PathScore, b: &PathScore) -> Ordering {
    a.features
        .interpretation_cost
        .cmp(&b.features.interpretation_cost)
        .then_with(|| {
            b.features
                .user_preference_units
                .cmp(&a.features.user_preference_units)
        })
        .then_with(|| b.score.cmp(&a.score))
        .then_with(|| b.features.lexical_units.cmp(&a.features.lexical_units))
}

impl<B: Body> Draft<'_, B> {
    fn compare(&self, graph: &Lattice<'_>, retained: &Retained<B>) -> Ordering {
        rank(&self.score, &retained.score)
            .then_with(|| {
                self.parent
                    .ids(graph)
                    .chain([graph.edges()[self.edge].entry])
                    .cmp(retained.body.ids(graph))
            })
            .then_with(|| {
                if graph.is_interpreted() {
                    self.parent
                        .edges()
                        .chain([self.edge])
                        .cmp(retained.body.edges())
                } else {
                    Ordering::Equal
                }
            })
    }

    fn matches(&self, graph: &Lattice<'_>, retained: &Retained<B>) -> bool {
        self.key.bytes == retained.key.bytes
            && retained
                .body
                .same_extension(graph, self.parent, self.edge, self.eager.as_ref())
    }

    fn store<O: Observer>(self, graph: &Lattice<'_>, observer: &mut O) -> Retained<B> {
        let body = self
            .eager
            .unwrap_or_else(|| self.parent.child(graph, self.edge, observer));
        Retained {
            score: self.score,
            key: self.key,
            body,
        }
    }
}

struct Slot<B> {
    path: Retained<B>,
    key: Fingerprint,
    next_match: Option<u16>,
}

struct Bucket<B> {
    // 槽身份固定，排序位置移动时无需重建正文索引。每桶最多配置宽度个槽。
    slots: Vec<Slot<B>>,
    ordered: Vec<u16>,
    first: HashMap<Fingerprint, u16>,
}

impl<B> Default for Bucket<B> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            ordered: Vec::new(),
            first: HashMap::new(),
        }
    }
}

impl<B: Body> Bucket<B> {
    fn last(&self) -> &Retained<B> {
        &self.slots[usize::from(*self.ordered.last().expect("满桶非空"))].path
    }

    fn find<O: Observer>(
        &self,
        graph: &Lattice<'_>,
        trial: &Draft<'_, B>,
        key: Fingerprint,
        observer: &mut O,
    ) -> Option<u16> {
        let mut next = self.first.get(&key).copied();
        while let Some(id) = next {
            let slot = &self.slots[usize::from(id)];
            observer.count(SearchOperation::BucketTextComparisons, 1);
            if trial.matches(graph, &slot.path) {
                return Some(id);
            }
            next = slot.next_match;
        }
        None
    }

    fn unlink(&mut self, removed: u16) {
        let slot = &self.slots[usize::from(removed)];
        let key = slot.key;
        let following = slot.next_match;
        let first = self.first.get_mut(&key).expect("槽的指纹必须可访问");
        if *first == removed {
            if let Some(id) = following {
                *first = id;
            } else {
                self.first.remove(&key);
            }
            return;
        }
        let mut id = *first;
        loop {
            let next = &mut self.slots[usize::from(id)].next_match;
            if *next == Some(removed) {
                *next = following;
                return;
            }
            id = next.expect("碰撞链必须包含被替换的槽");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn retain<O: Observer>(
        &mut self,
        graph: &Lattice<'_>,
        draft: Draft<'_, B>,
        width: usize,
        complete: bool,
        result: &mut CharacterPool,
        observer: &mut O,
    ) {
        let sort = observer.start(Phase::BucketSortDedup);
        let edits = if complete {
            0
        } else {
            draft.score.features.interpretation_cost.edits
        };
        let key = draft.key.with_edits(edits);
        let text = observer.start(Phase::TextDedup);
        let duplicate = self.find(graph, &draft, key, observer);
        observer.stop(Phase::TextDedup, text);
        if let Some(id) = duplicate {
            if !complete {
                result.prefix_merges += 1;
                observer.count(SearchOperation::CharacterPrefixMerges, 1);
            }
            observer.count(SearchOperation::RankComparisons, 1);
            if !draft
                .compare(graph, &self.slots[usize::from(id)].path)
                .is_lt()
            {
                observer.stop(Phase::BucketSortDedup, sort);
                return;
            }
            let index = self
                .ordered
                .iter()
                .position(|old| *old == id)
                .expect("索引槽必有名次");
            self.ordered.remove(index);
        } else if !complete && self.ordered.len() == width {
            result.work.beam_pruned += 1;
        }
        let position = self.ordered.partition_point(|id| {
            observer.count(SearchOperation::RankComparisons, 1);
            !draft
                .compare(graph, &self.slots[usize::from(*id)].path)
                .is_lt()
        });
        if position < width {
            let reused = duplicate.or_else(|| {
                (self.ordered.len() == width).then(|| self.ordered.pop().expect("满桶非空"))
            });
            if let Some(id) = reused {
                self.unlink(id);
            }
            let id = reused.unwrap_or(self.slots.len() as u16);
            let next_match = self.first.insert(key, id);
            let slot = Slot {
                path: draft.store(graph, observer),
                key,
                next_match,
            };
            if reused.is_some() {
                self.slots[usize::from(id)] = slot;
            } else {
                self.slots.push(slot);
            }
            self.ordered.insert(position, id);
        }
        observer.stop(Phase::BucketSortDedup, sort);
    }

    fn finish<O: Observer>(self, graph: &Lattice<'_>, observer: &mut O) -> Vec<Path> {
        let mut slots = self.slots.into_iter().map(Some).collect::<Vec<_>>();
        self.ordered
            .into_iter()
            .map(|id| {
                let retained = slots[usize::from(id)].take().expect("排序槽身份唯一").path;
                let PathBuffers { text, ids, edges } =
                    retained
                        .body
                        .materialize(graph, retained.key.bytes, observer);
                Path {
                    text,
                    ids,
                    edges,
                    score: retained.score.score,
                    features: retained.score.features,
                    last_character: retained.score.last_character,
                    interpreted: graph.is_interpreted(),
                }
            })
            .collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn direct_paths<B: Body, O: Observer>(
    scorer: &Scorer<'_>,
    config: &Config,
    previous: u32,
    reachable: &[bool],
    reject_before_materializing: bool,
    result: &mut CharacterPool,
    observer: &mut O,
    mut transitions: Option<&mut CharacterTransitions>,
    word_evidence: &[Option<i64>],
) -> Vec<Path> {
    let graph = scorer.graph;
    let end = graph.letters().len();
    let mut buckets: Vec<Bucket<B>> = (0..=end).map(|_| Bucket::default()).collect();
    let keys = (0..graph.edges().len())
        .map(|edge| word_key(edge_text(graph, edge)))
        .collect::<Vec<_>>();
    let mut resident = 1;
    result.work.resident_high_water = 1;
    let empty = Retained {
        score: PathScore {
            score: 0,
            features: Features::default(),
            last_character: Some(previous),
        },
        key: BodyKey::default(),
        body: B::default(),
    };
    buckets[0] = Bucket {
        slots: vec![Slot {
            path: empty,
            key: (0, 0),
            next_match: None,
        }],
        ordered: vec![0],
        first: HashMap::new(),
    };
    'traverse: for pos in 0..end {
        let layer = std::mem::take(&mut buckets[pos]);
        let Bucket { slots, ordered, .. } = layer;
        for id in ordered {
            let prefix = &slots[usize::from(id)].path;
            for &edge in &graph.outgoing[pos] {
                if scorer.cancelled() || !expand_allowed(&mut result.work, config) {
                    break 'traverse;
                }
                observer.count(SearchOperation::CharacterEdgeVisits, 1);
                let target = graph.edges()[edge].end;
                if !reachable[target] {
                    result.unreachable_extensions += 1;
                    continue;
                }
                if !resident_allowed(&mut result.work, resident + 1, config) {
                    break 'traverse;
                }
                let Some(score) = scorer.score_extension(
                    prefix.score.score,
                    &prefix.score.features,
                    None,
                    prefix.score.last_character,
                    edge,
                    observer,
                    transitions.as_deref_mut(),
                ) else {
                    continue;
                };
                let mut trial = Draft {
                    parent: &prefix.body,
                    edge,
                    score,
                    key: prefix.key.append(keys[edge]),
                    eager: None,
                };
                let bucket = &mut buckets[target];
                let before = bucket.ordered.len();
                let complete = target == end;
                if word_evidence.is_empty()
                    && reject_before_materializing
                    && !complete
                    && before == config.beam_width
                {
                    let admit = observer.start(Phase::BucketAdmission);
                    observer.count(SearchOperation::RankComparisons, 1);
                    let rejected = trial.compare(graph, bucket.last()).is_gt();
                    observer.stop(Phase::BucketAdmission, admit);
                    if rejected {
                        result.width_cutoff_rejections += 1;
                        observer.count(SearchOperation::CharacterWidthRejections, 1);
                        continue;
                    }
                }
                if B::EAGER {
                    trial.eager = Some(prefix.body.child(graph, edge, observer));
                }
                if let Some(evidence) = word_evidence.get(edge) {
                    apply_word_features(
                        &mut trial.score.features,
                        &mut trial.score.score,
                        *evidence,
                    );
                }
                let width = if complete {
                    scorer.finish_score(
                        &mut trial.score.score,
                        &mut trial.score.features,
                        None,
                        trial.score.last_character,
                        observer,
                    );
                    config.output_k
                } else {
                    config.beam_width
                };
                bucket.retain(graph, trial, width, complete, result, observer);
                resident = resident - before + bucket.ordered.len();
            }
            resident -= 1;
        }
    }
    buckets
        .pop()
        .expect("词格包含结尾桶")
        .finish(graph, observer)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn character_paths<O: Observer>(
    scorer: &Scorer<'_>,
    config: &Config,
    previous: u32,
    reachable: &[bool],
    reject_before_materializing: bool,
    result: &mut CharacterPool,
    observer: &mut O,
    transitions: Option<&mut CharacterTransitions>,
    word_evidence: &[Option<i64>],
    compact: bool,
) -> Vec<Path> {
    if compact {
        direct_paths::<EdgeSteps, O>(
            scorer,
            config,
            previous,
            reachable,
            reject_before_materializing,
            result,
            observer,
            transitions,
            word_evidence,
        )
    } else {
        direct_paths::<PathBuffers, O>(
            scorer,
            config,
            previous,
            reachable,
            reject_before_materializing,
            result,
            observer,
            transitions,
            word_evidence,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Lexicon;
    use crate::profiling::Noop;

    #[test]
    fn split_word_bodies_share_the_same_incremental_key() {
        let key = |a: &str, b: &str| BodyKey::default().append(word_key(a)).append(word_key(b));
        let whole = key("", "明早");
        let segmented = key("明", "早");
        assert_eq!((whole.hash, whole.bytes), (segmented.hash, segmented.bytes));
        assert_ne!(whole.hash, key("早", "明").hash);
    }

    #[test]
    fn stable_slots_verify_collisions_and_keep_edit_identity_until_finalization() {
        let lexicon = Lexicon::from_tsv(concat!(
            "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n",
            "a\tma\t妈\t\tunknown\t\tfixture\ta\tMIT\n",
            "b\tma\t马\t\tunknown\t\tfixture\tb\tMIT\n",
            "c\tma\t麻\t\tunknown\t\tfixture\tc\tMIT\n",
        )).unwrap();
        let graph = Lattice::build(&lexicon, "ma", &Config::default()).unwrap();
        let mut result = super::super::prepared(&graph);
        let empty = EdgeSteps::default();
        let draft = |text: &str, score, edits| {
            let edge = (0..graph.edges().len())
                .find(|&edge| edge_text(&graph, edge) == text)
                .unwrap();
            let mut features = Features::default();
            features.interpretation_cost.edits = edits;
            Draft {
                parent: &empty,
                edge,
                score: PathScore {
                    score,
                    features,
                    last_character: None,
                },
                key: BodyKey {
                    hash: 7,
                    bytes: text.len(),
                },
                eager: None,
            }
        };
        let mut bucket = Bucket::default();
        for row in [
            draft("妈", 2, 0),
            draft("马", 1, 0),
            draft("麻", 3, 0),
            draft("妈", 4, 0),
        ] {
            bucket.retain(&graph, row, 2, false, &mut result, &mut Noop);
        }
        assert_eq!(result.prefix_merges, 1);
        assert_eq!(result.work.beam_pruned, 1);
        assert_eq!(bucket.first.len(), 1);
        assert_eq!(
            bucket
                .finish(&graph, &mut Noop)
                .into_iter()
                .map(|path| (path.text, path.score))
                .collect::<Vec<_>>(),
            [("妈".to_owned(), 4), ("麻".to_owned(), 3)],
        );
        for complete in [false, true] {
            let mut bucket = Bucket::default();
            for row in [draft("妈", 2, 1), draft("妈", 1, 0)] {
                bucket.retain(&graph, row, 2, complete, &mut result, &mut Noop);
            }
            let paths = bucket.finish(&graph, &mut Noop);
            assert_eq!(paths.len(), if complete { 1 } else { 2 });
            assert_eq!(paths[0].features.interpretation_cost.edits, 0);
        }
    }
}
