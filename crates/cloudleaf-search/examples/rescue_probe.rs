use cloudleaf_pinyin::{CorrectionConfig, FuzzyDirection, FuzzyPair, FuzzyRule, SchemeConfig};
use cloudleaf_search::rescue::{RESCUE_VERSION, RescueOptions, search_rescue};
use cloudleaf_search::{Config, LanguageModelSnapshot, Lexicon, Method, Ranker};
use std::error::Error;
use std::time::Instant;

const CASES: &str = include_str!("../../../docs/acceptance/round33-rescue-cases.tsv");

fn main() -> Result<(), Box<dyn Error>> {
    let [runtime, runtime_sha, lexical]: [String; 3] = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "需要固定词典路径、词典 SHA 和 lexical 路径")?;
    let lexicon = Lexicon::from_tsv(&std::fs::read_to_string(runtime)?)?;
    let model = LanguageModelSnapshot::from_tsv(
        &std::fs::read_to_string(lexical)?,
        &lexicon,
        &runtime_sha,
    )?;
    let config = Config {
        method: Method::PositionDag,
        ranker: Ranker::Lexical,
        output_k: 10,
        ..Config::default()
    };
    println!(
        "BIND\t{RESCUE_VERSION}\t{runtime_sha}\t{}",
        lexicon.entries().len()
    );
    for line in CASES.lines().skip(1) {
        let [id, group, mode, raw, target]: [&str; 5] = line
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| "开发夹具列数无效")?;
        let mut scheme = SchemeConfig::default();
        let mut active = RescueOptions::default();
        if matches!(mode, "transpose" | "combined") {
            scheme.correction = Some(CorrectionConfig::default());
            active.transpose = true;
        }
        if matches!(mode, "fuzzy" | "combined") {
            scheme.fuzzy = vec![FuzzyRule {
                pair: FuzzyPair::NL,
                direction: FuzzyDirection::Both,
            }];
            active.fuzzy = true;
        }
        let mut last = None;
        for round in 0..8 {
            let forecasts = if round % 2 == 0 {
                [RescueOptions::default(), active]
            } else {
                [active, RescueOptions::default()]
            };
            for option in forecasts {
                let enabled = option == active;
                let start = Instant::now();
                let result =
                    search_rescue(&lexicon, raw, &config, &scheme, Some(model.model()), option)?;
                let nanos = start.elapsed().as_nanos();
                let measurement = last.get_or_insert_with(|| {
                    (result.ordinary.clone(), result.ordinary.raw_fallback == raw)
                });
                assert_eq!(result.ordinary, measurement.0);
                assert!(measurement.1);
                if let Some(first) = result.ordinary.candidates.first() {
                    assert_eq!(result.preview().next(), Some(first.text.as_str()));
                }
                println!(
                    "CASE\t{id}\t{group}\t{mode}\t{round}\t{enabled}\t{nanos}\t{}\t{}\t{}\t{}\t{:?}\t{}\t{}\t{}\t{}",
                    rank(
                        result
                            .ordinary
                            .candidates
                            .iter()
                            .map(|row| row.text.as_str()),
                        target
                    ),
                    rank(result.preview(), target),
                    result
                        .ordinary
                        .candidates
                        .first()
                        .map_or("", |row| row.text.as_str()),
                    result.supplemental.len(),
                    result.state,
                    result.experimental_graph_edges,
                    result.experimental_interpreter_work,
                    result.supplemental_expansions,
                    result.supplemental_resident_peak,
                );
                for (position, row) in result.supplemental.iter().enumerate() {
                    println!(
                        "ADD\t{id}\t{round}\t{}\t{}\t{}\t{:?}\t{}\t{}\t{}",
                        position + 1,
                        row.text,
                        row.entry_id,
                        row.origin,
                        row.interpretation.cost.edits,
                        row.interpretation.cost.fuzzy,
                        row.interpretation
                            .arcs
                            .iter()
                            .flat_map(|arc| &arc.changes)
                            .map(|change| change.rule_id)
                            .collect::<Vec<_>>()
                            .join(",")
                    );
                }
            }
        }
    }
    Ok(())
}

fn rank<'a>(mut rows: impl Iterator<Item = &'a str>, expected: &str) -> usize {
    rows.position(|row| row == expected)
        .map_or(0, |index| index + 1)
}
