//! 独立的词条级纠错与模糊音救援，不接入输入帧或持久化配置。
use crate::profiling::{Noop, Observer, Phase};
use crate::{
    BigramModel, Budget, Candidate, Config, EdgeInterpretation, ErrorKind, Lattice, Lexicon,
    Method, SchemeAdmission, SearchError, SearchResult, search_graph,
};
use cloudleaf_pinyin::{
    BaseMatch, ChangeKind, PinyinScheme, SchemeConfig, interpret,
    interpret_with_transposition_rescue,
};

pub const RESCUE_VERSION: &str = "round33-whole-reading-rescue-v1";
const RESERVE: usize = 2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RescueOptions {
    pub transpose: bool,
    pub fuzzy: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RescueOrigin {
    Transposition,
    Fuzzy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RescueState {
    NotRequested,
    OrdinaryBudget(Budget),
    ExperimentalGraphBudget(Budget),
    SupplementalSearchBudget(Budget),
    Complete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupplementalCandidate {
    pub text: String,
    pub entry_id: String,
    pub score: i64,
    pub origin: RescueOrigin,
    pub interpretation: EdgeInterpretation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RescueReport {
    pub ordinary: SearchResult,
    pub supplemental: Vec<SupplementalCandidate>,
    pub state: RescueState,
    pub experimental_graph_edges: usize,
    pub experimental_interpreter_work: usize,
    pub supplemental_expansions: usize,
    pub supplemental_resident_peak: usize,
    slots: usize,
}

impl RescueReport {
    /// 研究投影只替换尾部不超过两个位置。实际普通候选帧始终完整保存。
    pub fn preview(&self) -> impl Iterator<Item = &str> {
        self.ordinary
            .candidates
            .iter()
            .take(self.slots - self.supplemental.len())
            .map(|candidate| candidate.text.as_str())
            .chain(
                self.supplemental
                    .iter()
                    .map(|candidate| candidate.text.as_str()),
            )
    }
}

pub fn search_rescue(
    lexicon: &Lexicon,
    raw: &str,
    config: &Config,
    scheme: &SchemeConfig,
    model: Option<&BigramModel>,
    options: RescueOptions,
) -> Result<RescueReport, SearchError> {
    let mut graph = Lattice::build_with_scheme(lexicon, raw, config, scheme)?;
    let ordinary = search_graph(lexicon, &graph, config, model, None)?;
    let mut report = RescueReport {
        ordinary,
        supplemental: Vec::new(),
        state: RescueState::NotRequested,
        experimental_graph_edges: 0,
        experimental_interpreter_work: 0,
        supplemental_expansions: 0,
        supplemental_resident_peak: 0,
        slots: config.output_k,
    };
    let transpose = options.transpose
        && scheme.scheme == PinyinScheme::FullPinyin
        && scheme
            .correction
            .as_ref()
            .is_some_and(|item| item.transpose);
    let fuzzy = options.fuzzy && !scheme.fuzzy.is_empty();
    let reserve = RESERVE.min(config.output_k - 1);

    if (!transpose && !fuzzy) || reserve == 0 || graph.waiting() || graph.letters.is_empty() {
        return Ok(report);
    }
    if let Some(budget) = report.ordinary.statistics.budget {
        report.state = RescueState::OrdinaryBudget(budget);
        return Ok(report);
    }
    graph = build_rescue_graph(lexicon, raw, config, scheme, transpose)?;
    report.experimental_graph_edges = graph.edges.len();
    report.experimental_interpreter_work = graph
        .scheme_statistics()
        .map_or(0, |stats| stats.interpreter_work);
    if let Some(budget) = graph.budget() {
        report.state = RescueState::ExperimentalGraphBudget(budget);
        return Ok(report);
    }

    let mut reserve_edges = [Vec::new(), Vec::new()];
    for &edge_index in &graph.outgoing[0] {
        let edge = &graph.edges[edge_index];
        if edge.end != graph.letters.len() {
            continue;
        }
        let cost = graph.interpretation_cost(edge_index);
        if cost.abbreviations != 0 || cost.prefixes != 0 {
            continue;
        }
        let text = &lexicon.entries[edge.entry].text;
        if report
            .ordinary
            .candidates
            .iter()
            .any(|candidate| &candidate.text == text)
        {
            continue;
        }
        if fuzzy && cost.edits == 0 && cost.fuzzy == 1 {
            reserve_edges[1].push(edge_index);
        } else if transpose
            && cost.edits == 1
            && cost.fuzzy == 0
            && graph
                .interpretation(edge_index)
                .unwrap()
                .arcs
                .iter()
                .flat_map(|arc| &arc.changes)
                .any(|change| change.kind == ChangeKind::Transpose)
        {
            reserve_edges[0].push(edge_index);
        }
    }
    graph.outgoing.iter_mut().skip(1).for_each(Vec::clear);
    let mut config = Config {
        method: Method::ExactDag,
        output_k: reserve,
        ..config.clone()
    };
    let expansion_limit = config.max_expansions;
    let mut ranked = [Vec::new(), Vec::new()];
    for (index, edges) in reserve_edges.into_iter().enumerate() {
        if edges.is_empty() {
            continue;
        }
        config.max_expansions = expansion_limit - report.supplemental_expansions;
        if config.max_expansions == 0 {
            report.state = RescueState::SupplementalSearchBudget(Budget::Expansions);
            return Ok(report);
        }
        graph.outgoing[0] = edges;
        let lane = search_graph(lexicon, &graph, &config, model, None)?;
        report.supplemental_expansions += lane.statistics.expansions;
        report.supplemental_resident_peak = report
            .supplemental_resident_peak
            .max(lane.statistics.resident_high_water);
        if let Some(budget) = lane.statistics.budget {
            report.state = RescueState::SupplementalSearchBudget(budget);
            return Ok(report);
        }
        ranked[index] = lane.candidates;
    }
    for rank in 0..reserve {
        let sources = [RescueOrigin::Transposition, RescueOrigin::Fuzzy];
        for (origin, entries) in sources.into_iter().zip(&ranked) {
            if let Some(candidate) = entries.get(rank)
                && !report
                    .supplemental
                    .iter()
                    .any(|row| row.text == candidate.text)
            {
                report
                    .supplemental
                    .push(with_origin(&graph, candidate, origin));
            }
            if report.supplemental.len() == reserve {
                break;
            }
        }
        if report.supplemental.len() == reserve {
            break;
        }
    }
    report.state = RescueState::Complete;
    Ok(report)
}

/// 供固定输入诊断复核救援路径，与实际候选使用相同解释器和词格限制。
pub fn build_rescue_graph<'a>(
    lexicon: &'a Lexicon,
    raw: &str,
    config: &Config,
    scheme: &SchemeConfig,
    transpose: bool,
) -> Result<Lattice<'a>, SearchError> {
    build_rescue_graph_observed(lexicon, raw, config, scheme, transpose, &mut Noop)
}

pub(crate) fn build_rescue_graph_observed<'a, O: Observer>(
    lexicon: &'a Lexicon,
    raw: &str,
    config: &Config,
    scheme: &SchemeConfig,
    transpose: bool,
    observer: &mut O,
) -> Result<Lattice<'a>, SearchError> {
    let mut controls = scheme.clone();
    if let Some(correction) = &mut controls.correction {
        correction.max_candidates = correction.max_candidates.min(128);
    }
    let stamp = observer.start(Phase::SchemeInterpret);
    let hypotheses = if transpose {
        interpret_with_transposition_rescue(raw, &controls)
    } else {
        interpret(raw, &controls)
    };
    observer.stop(Phase::SchemeInterpret, stamp);
    let mut hypotheses = hypotheses
        .map_err(|_| SearchError::new(ErrorKind::InvalidInput, "救援的解释配置或按键无效"))?;
    // 普通的末尾前缀不得遮蔽同词条的模糊边。
    hypotheses.arcs.retain(|arc| arc.base == BaseMatch::Exact);
    let stamp = observer.start(Phase::SchemeIntersection);
    let graph = Lattice::from_phonetic(
        lexicon,
        raw,
        config,
        &controls,
        hypotheses,
        SchemeAdmission::for_scheme(&controls),
    );
    observer.stop(Phase::SchemeIntersection, stamp);
    graph
}

fn with_origin(
    graph: &Lattice<'_>,
    candidate: &Candidate,
    origin: RescueOrigin,
) -> SupplementalCandidate {
    SupplementalCandidate {
        text: candidate.text.clone(),
        entry_id: candidate.entry_ids[0].clone(),
        score: candidate.score,
        origin,
        interpretation: graph
            .interpretation(candidate.edge_indices[0])
            .unwrap()
            .clone(),
    }
}
