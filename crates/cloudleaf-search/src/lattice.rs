use crate::profiling::{Noop, Observer, Phase};
use crate::{Budget, Cancellation, Config, ErrorKind, Lexicon, SearchError};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatchKind {
    Exact,
    Prefix,
    Abbreviation,
    Fuzzy,
    Correction,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edge {
    pub start: usize,
    pub end: usize,
    pub raw_start: usize,
    pub raw_end: usize,
    pub entry: usize,
    pub kind: MatchKind,
}

#[derive(Clone, Debug)]
pub struct Lattice<'a> {
    pub(crate) lexicon: &'a Lexicon,
    pub(crate) raw: String,
    pub(crate) letters: String,
    pub(crate) raw_offsets: Vec<usize>,
    pub(crate) waiting: bool,
    pub(crate) edges: Vec<Edge>,
    pub(crate) outgoing: Vec<Vec<usize>>,
    pub(crate) budget: Option<Budget>,
    pub(crate) interpreted: Option<crate::schemes::Interpreted>,
}

/// 词格转移到后台前的有界拥有态；快照与创建它的词典实例绑定。
#[derive(Debug)]
pub struct LatticeSnapshot {
    identity: std::sync::Arc<()>,
    raw: String,
    letters: String,
    raw_offsets: Vec<usize>,
    waiting: bool,
    edges: Vec<Edge>,
    outgoing: Vec<Vec<usize>>,
    budget: Option<Budget>,
    interpreted: Option<crate::schemes::Interpreted>,
}

impl LatticeSnapshot {
    pub fn attach(self, lexicon: &Lexicon) -> Result<Lattice<'_>, SearchError> {
        if !std::sync::Arc::ptr_eq(&self.identity, &lexicon.identity) {
            return Err(SearchError::new(
                ErrorKind::InvalidLexicon,
                "词格快照与活动词典不匹配",
            ));
        }
        Ok(Lattice {
            lexicon,
            raw: self.raw,
            letters: self.letters,
            raw_offsets: self.raw_offsets,
            waiting: self.waiting,
            edges: self.edges,
            outgoing: self.outgoing,
            budget: self.budget,
            interpreted: self.interpreted,
        })
    }

    /// 快照的容量和已物化解释，不含共享词典、模型和分配器开销。
    pub fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.raw.capacity()
            + self.letters.capacity()
            + self.raw_offsets.capacity() * std::mem::size_of::<usize>()
            + self.edges.capacity() * std::mem::size_of::<Edge>()
            + self.outgoing.capacity() * std::mem::size_of::<Vec<usize>>()
            + self
                .outgoing
                .iter()
                .map(|edges| edges.capacity() * std::mem::size_of::<usize>())
                .sum::<usize>()
            + self
                .interpreted
                .as_ref()
                .map_or(0, |value| value.allocated_bytes())
    }
}

impl<'a> Lattice<'a> {
    pub fn detach(self) -> LatticeSnapshot {
        LatticeSnapshot {
            identity: self.lexicon.identity.clone(),
            raw: self.raw,
            letters: self.letters,
            raw_offsets: self.raw_offsets,
            waiting: self.waiting,
            edges: self.edges,
            outgoing: self.outgoing,
            budget: self.budget,
            interpreted: self.interpreted,
        }
    }

    pub fn build(lexicon: &'a Lexicon, input: &str, config: &Config) -> Result<Self, SearchError> {
        Self::build_observed(lexicon, input, config, &mut Noop)
    }

    pub fn build_cancellable(
        lexicon: &'a Lexicon,
        input: &str,
        config: &Config,
        cancellation: &Cancellation,
    ) -> Result<Self, SearchError> {
        Self::build_controlled_observed(lexicon, input, config, Some(cancellation), &mut Noop)
    }

    pub(crate) fn build_observed<O: Observer>(
        lexicon: &'a Lexicon,
        input: &str,
        config: &Config,
        observer: &mut O,
    ) -> Result<Self, SearchError> {
        Self::build_controlled_observed(lexicon, input, config, None, observer)
    }

    pub(crate) fn build_controlled_observed<O: Observer>(
        lexicon: &'a Lexicon,
        input: &str,
        config: &Config,
        cancellation: Option<&Cancellation>,
        observer: &mut O,
    ) -> Result<Self, SearchError> {
        let stamp = observer.start(Phase::Normalize);
        let normalized = normalize(input, config, cancellation);
        observer.stop(Phase::Normalize, stamp);
        let normalized = normalized?;
        let stamp = observer.start(Phase::Lattice);
        let graph = Self::from_normalized(lexicon, input, config, normalized, cancellation);
        observer.stop(Phase::Lattice, stamp);
        if let Some(control) = cancellation {
            control.check()?;
        }
        graph
    }

    fn from_normalized(
        lexicon: &'a Lexicon,
        input: &str,
        config: &Config,
        normalized: Normalized,
        cancellation: Option<&Cancellation>,
    ) -> Result<Self, SearchError> {
        let (letters, raw_offsets, separators, waiting) = normalized;
        if let Some(control) = cancellation {
            control.check()?;
        }
        let mut graph = Self {
            lexicon,
            raw: input.into(),
            outgoing: vec![Vec::new(); letters.len() + 1],
            letters,
            raw_offsets,
            waiting,
            edges: Vec::new(),
            budget: None,
            interpreted: None,
        };
        if waiting {
            return Ok(graph);
        }
        'positions: for start in 0..graph.letters.len() {
            if let Some(control) = cancellation {
                control.check()?;
            }
            let mut node = 0;
            for end in start + 1..=graph.letters.len() {
                let byte = graph.letters.as_bytes()[end - 1];
                let Some(next) = lexicon.trie[node].next.get(&byte) else {
                    break;
                };
                node = *next;
                let exact = lexicon.trie[node]
                    .exact
                    .iter()
                    .map(|entry| (*entry, MatchKind::Exact));
                let prefix = lexicon.trie[node]
                    .prefix
                    .iter()
                    .filter(|_| end == graph.letters.len())
                    .map(|entry| (*entry, MatchKind::Prefix));
                for (entry_index, kind) in exact.chain(prefix) {
                    if let Some(control) = cancellation {
                        control.check()?;
                    }
                    let entry = &lexicon.entries[entry_index];
                    if separators
                        .range(start + 1..end)
                        .any(|boundary| !entry.boundaries.contains(boundary - start))
                    {
                        continue;
                    }
                    if graph.edges.len() == config.max_edges {
                        graph.budget = Some(Budget::GraphEdges);
                        break 'positions;
                    }
                    let edge_index = graph.edges.len();
                    graph.edges.push(Edge {
                        start,
                        end,
                        raw_start: graph.raw_offsets[start],
                        raw_end: graph.raw_offsets[end],
                        entry: entry_index,
                        kind,
                    });
                    graph.outgoing[start].push(edge_index);
                }
            }
        }
        if let Some(control) = cancellation {
            control.check()?;
        }
        Ok(graph)
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }
    pub fn letters(&self) -> &str {
        &self.letters
    }
    pub fn raw_offsets(&self) -> &[usize] {
        &self.raw_offsets
    }
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }
    pub fn waiting(&self) -> bool {
        self.waiting
    }
    pub fn budget(&self) -> Option<Budget> {
        self.budget
    }
}

type Normalized = (String, Vec<usize>, BTreeSet<usize>, bool);

fn normalize(
    input: &str,
    config: &Config,
    cancellation: Option<&Cancellation>,
) -> Result<Normalized, SearchError> {
    if let Some(control) = cancellation {
        control.check()?;
    }
    config.validate()?;
    let invalid = || SearchError::new(ErrorKind::InvalidInput, "输入字符或长度无效");
    if input.len() > config.max_input_bytes {
        return Err(invalid());
    }
    let mut letters = String::new();
    let mut raw_offsets = vec![0];
    let mut separators = BTreeSet::new();
    let mut waiting = false;
    for (offset, ch) in input.char_indices() {
        if let Some(control) = cancellation {
            control.check()?;
        }
        match ch {
            '\'' => {
                if letters.is_empty() || waiting {
                    return Err(invalid());
                }
                separators.insert(letters.len());
                waiting = true;
            }
            'a'..='z' | 'A'..='Z' | 'ü' | 'Ü' => {
                letters.push(if ch == 'ü' || ch == 'Ü' {
                    'v'
                } else {
                    ch.to_ascii_lowercase()
                });
                raw_offsets.push(offset + ch.len_utf8());
                waiting = false;
            }
            _ => return Err(invalid()),
        }
        if letters.len() > config.max_letters {
            return Err(invalid());
        }
    }
    Ok((letters, raw_offsets, separators, waiting))
}

#[cfg(test)]
mod cancellation_regression {
    use super::*;

    struct CancelAtBoundary<'a> {
        control: &'a Cancellation,
        phase: Phase,
    }

    impl Observer for CancelAtBoundary<'_> {
        type Stamp = ();
        fn start(&mut self, _: Phase) {}
        fn stop(&mut self, phase: Phase, _: ()) {
            if phase == self.phase {
                self.control.cancel();
            }
        }
    }

    #[test]
    fn cancelled_empty_or_waiting_graph_is_not_published_after_phase_boundary() {
        let lexicon = Lexicon::from_tsv("# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\na\ta\t甲\t\tunknown\t\tfixture\ta\tMIT\n").unwrap();
        for raw in ["", "a'", "a"] {
            for phase in [Phase::Normalize, Phase::Lattice] {
                let control = Cancellation::default();
                let mut observer = CancelAtBoundary {
                    control: &control,
                    phase,
                };
                assert_eq!(
                    Lattice::build_controlled_observed(
                        &lexicon,
                        raw,
                        &Config::default(),
                        Some(&control),
                        &mut observer
                    )
                    .unwrap_err()
                    .kind,
                    ErrorKind::Cancelled
                );
            }
        }
    }
}
