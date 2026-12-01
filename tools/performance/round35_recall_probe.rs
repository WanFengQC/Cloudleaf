//! 固定长句救援取证，使用原解释器和实际准入后的救援图。
use cloudleaf_pinyin::{
    ChangeKind, CorrectionConfig, FuzzyDirection, FuzzyPair, FuzzyRule, SchemeConfig,
};
use cloudleaf_search::augmentation::{AugmentationMode, augment_candidates};
use cloudleaf_search::rescue::build_rescue_graph;
use cloudleaf_search::{
    Cancellation, Config, Edge, LanguageModelSnapshot, Lattice, Lexicon, Method, Ranker,
    expected_reachability, search_graph,
};
use ring::digest::{SHA256, digest};
use std::{collections::BTreeMap, error::Error, fs, time::Instant};

const RAW: &str = "mingzaojidedaifna";
const TARGET: &str = "明早记得带饭";

fn checked(path: &str, expected: &str) -> Result<String, Box<dyn Error>> {
    let text = fs::read_to_string(path)?;
    let actual = digest(&SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if actual != expected {
        return Err("固定长句救援资源 SHA-256 不匹配".into());
    }
    Ok(text)
}

fn target_witness(
    graph: &Lattice<'_>,
    lexicon: &Lexicon,
    require_one_swap: bool,
) -> Option<Vec<usize>> {
    let mut starts: Vec<Vec<(usize, &Edge)>> = vec![Vec::new(); graph.letters().len()];
    for (index, edge) in graph.edges().iter().enumerate() {
        starts[edge.start].push((index, edge));
    }
    // 只遍历能组成预设正文的边，不排序候选。位置、目标偏移及纠错余量决定后续合法性。
    let mut paths: Vec<BTreeMap<(usize, u16), Vec<usize>>> =
        vec![BTreeMap::new(); starts.len() + 1];
    paths[0].insert((0, 0), Vec::new());
    for (position, edges) in starts.into_iter().enumerate() {
        for ((offset, used), prefix) in std::mem::take(&mut paths[position]) {
            for (index, edge) in &edges {
                let text = &lexicon.entries()[edge.entry].text;
                if !TARGET[offset..].starts_with(text) {
                    continue;
                }
                let cost = graph.interpretation_cost(*index);
                if require_one_swap
                    && (cost.fuzzy != 0
                        || cost.prefixes != 0
                        || cost.abbreviations != 0
                        || (cost.edits > 0
                            && !graph.interpretation(*index).is_some_and(|item| {
                                item.arcs
                                    .iter()
                                    .flat_map(|arc| &arc.changes)
                                    .any(|change| change.kind == ChangeKind::Transpose)
                            })))
                {
                    continue;
                }
                let new_used = used + cost.edits;
                if new_used <= graph.max_edit_cost() {
                    paths[edge.end]
                        .entry((offset + text.len(), new_used))
                        .or_insert_with(|| {
                            let mut value = prefix.clone();
                            value.push(*index);
                            value
                        });
                }
            }
        }
    }
    let mut completed = paths.pop()?;
    if require_one_swap {
        completed.remove(&(TARGET.len(), 1))
    } else {
        completed
            .into_iter()
            .find_map(|((offset, _), row)| (offset == TARGET.len()).then_some(row))
    }
}

fn show_graph(label: &str, graph: &Lattice<'_>, lexicon: &Lexicon, require_one_swap: bool) {
    let witness = target_witness(graph, lexicon, require_one_swap);
    println!(
        "GRAPH\t{label}\t{}\t{:?}\t{:?}\t{}",
        graph.edges().len(),
        graph.budget(),
        expected_reachability(graph, TARGET, 200_000),
        witness.is_some(),
    );
    if let Some(witness) = witness {
        for index in witness {
            let edge = &graph.edges()[index];
            let entry = &lexicon.entries()[edge.entry];
            println!(
                "EDGE\t{label}\t{}\t{}\t{}\t{}\t{:?}\t{:?}",
                entry.id,
                entry.text,
                edge.raw_start,
                edge.raw_end,
                edge.kind,
                graph.interpretation(index)
            );
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [runtime, runtime_sha, model, model_sha] = args.as_slice() else {
        return Err("需要已验证词典和 lexical 模型路径及 SHA".into());
    };
    let lexicon = Lexicon::from_tsv(&checked(runtime, runtime_sha)?)?;
    let lexical =
        LanguageModelSnapshot::from_tsv(&checked(model, model_sha)?, &lexicon, runtime_sha)?;
    let scheme = SchemeConfig {
        correction: Some(CorrectionConfig {
            omission: false,
            extra: false,
            adjacent_key: false,
            ..Default::default()
        }),
        fuzzy: vec![FuzzyRule {
            pair: FuzzyPair::NL,
            direction: FuzzyDirection::Reverse,
        }],
        ..Default::default()
    };
    let config = Config {
        method: Method::PositionDag,
        ranker: Ranker::Lexical,
        output_k: 10,
        max_input_bytes: 64,
        max_letters: 64,
        ..Default::default()
    };
    println!("BIND\t{runtime_sha}\t{model_sha}\t{RAW}\t{TARGET}");
    let normal_start = Instant::now();
    let graph = Lattice::build_with_scheme(&lexicon, RAW, &config, &scheme)?;
    let ordinary = search_graph(&lexicon, &graph, &config, Some(lexical.model()), None)?;
    println!(
        "ORDINARY\t{}\t{:?}\t{}\t{:?}",
        normal_start.elapsed().as_nanos(),
        ordinary.statistics.budget,
        ordinary.guaranteed,
        ordinary
            .candidates
            .iter()
            .position(|c| c.text == TARGET)
            .map(|pos| pos + 1)
    );
    show_graph("ordinary", &graph, &lexicon, false);
    let started = Instant::now();
    let result = augment_candidates(
        &graph,
        &ordinary,
        &config,
        &scheme,
        Some(lexical.model()),
        None,
        AugmentationMode::Assisted,
        &Cancellation::default(),
    );
    println!(
        "ASSISTED\t{}\t{:?}\t{:?}\t{:?}",
        started.elapsed().as_nanos(),
        result.assisted,
        result.assisted_work,
        result
            .candidates
            .iter()
            .position(|c| c.candidate.text == TARGET)
            .map(|pos| pos + 1)
    );
    for (rank, row) in result.candidates.iter().enumerate() {
        println!(
            "DISPLAY\t{}\t{}\t{:?}\t{:?}",
            rank + 1,
            row.candidate.text,
            row.source,
            row.sources
        );
    }
    // 使用与救援通道相同的 8192 边和 30000 工作上限，并核对实际归档结果。
    let exploratory = Config {
        max_edges: config
            .max_edges
            .saturating_sub(graph.edges().len())
            .min(8192),
        ..config
    };
    let mut rescue_scheme = scheme.clone();
    rescue_scheme.limits.max_work = rescue_scheme.limits.max_work.min(30_000);
    let rescued = build_rescue_graph(&lexicon, RAW, &exploratory, &rescue_scheme, true)?;
    if rescued.edges().len() != result.assisted_work.graph_edges
        || rescued
            .scheme_statistics()
            .map(|stats| stats.interpreter_work)
            != Some(result.assisted_interpreter_work)
    {
        return Err("长句见证构建容量与实际救援通道不一致".into());
    }
    show_graph("one-transposition", &rescued, &lexicon, true);
    Ok(())
}
