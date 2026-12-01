//! 使用固定开发轨迹重放实际选词与回执，不读取应用窗口。
use cloudleaf_input::{
    CorrectionConfig, ExperimentalStrategy, FuzzyDirection, FuzzyPair, FuzzyRule, InputConfig,
    InputEngine, LanguageSnapshot, PinyinScheme, SchemeConfig, SearchSnapshot,
};
use cloudleaf_search::{Config, Method, Ranker};
use cloudleaf_types::{InputEvent, Key};
use std::time::Instant;
use std::{error::Error, sync::Arc};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [
        runtime,
        runtime_sha,
        lexical,
        lexical_sha,
        character,
        character_sha,
        fixture,
    ] = args.as_slice()
    else {
        return Err(
            "用法: round34_candidate_replay RUNTIME SHA LEXICAL SHA CHARACTER SHA FIXTURE".into(),
        );
    };
    let started = Instant::now();
    let snapshot = Arc::new(SearchSnapshot::from_verified_tsv(
        &std::fs::read_to_string(runtime)?,
        runtime_sha,
    )?);
    let lexical = Arc::new(LanguageSnapshot::from_verified_tsv(
        &std::fs::read_to_string(lexical)?,
        lexical_sha,
        &snapshot,
    )?);
    let character = Arc::new(LanguageSnapshot::from_verified_tsv(
        &std::fs::read_to_string(character)?,
        character_sha,
        &snapshot,
    )?);
    println!(
        "READY\t{runtime_sha}\t{lexical_sha}\t{character_sha}\t{}\t{}\t{}\t{}",
        started.elapsed().as_nanos(),
        snapshot.estimated_bytes(),
        lexical.estimated_bytes(),
        character.estimated_bytes(),
    );
    for line in std::fs::read_to_string(fixture)?.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [id, _, scheme, raw, target, ..] = fields.as_slice() else {
            return Err("开发用例需包含 id/group/scheme/raw/target".into());
        };
        for (label, strategy) in [
            ("stable", ExperimentalStrategy::Stable),
            (
                "context",
                ExperimentalStrategy::Context {
                    character: character.clone(),
                    promote: false,
                },
            ),
            (
                "confidence",
                ExperimentalStrategy::Context {
                    character: character.clone(),
                    promote: true,
                },
            ),
            ("assisted", ExperimentalStrategy::Assisted),
            (
                "combined",
                ExperimentalStrategy::Combined {
                    character: character.clone(),
                },
            ),
        ] {
            let config = Config {
                method: Method::PositionDag,
                ranker: Ranker::Lexical,
                output_k: 10,
                max_input_bytes: 64,
                max_letters: 64,
                ..Config::default()
            };
            let mut engine = InputEngine::with_language(
                snapshot.clone(),
                config,
                lexical.clone(),
                None,
                InputConfig::default(),
            )?;
            let settings = match *scheme {
                "full" => SchemeConfig::default(),
                "abbreviated" => SchemeConfig {
                    scheme: PinyinScheme::AbbreviatedPinyin,
                    ..Default::default()
                },
                // 所有策略使用同一开关；只有研究策略能进入救援通道。
                "assisted" => SchemeConfig {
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
                },
                _ => return Err("未知输入方案".into()),
            };
            engine.reconfigure_scheme(settings)?;
            engine.configure_experimental_strategy(strategy)?;
            engine.handle(InputEvent::Activate);
            for (offset, key) in raw.chars().enumerate() {
                let start = Instant::now();
                let result = engine.handle(InputEvent::Key(Key::Char(key)));
                let elapsed = start.elapsed().as_nanos();
                let diag = engine
                    .search_diagnostic()
                    .filter(|d| d.revision == result.frame.revision);
                if let Some(d) = diag {
                    let stats = d.experiment.as_ref().map_or(&d.statistics, |row| &row.work);
                    println!(
                        "KEY\t{id}\t{label}\t{offset}\t{elapsed}\t{}\t{}\t{}\t{:?}\t{}\t{}",
                        stats.graph_edges,
                        stats.expansions,
                        stats.resident_high_water,
                        stats.budget,
                        d.experiment
                            .as_ref()
                            .map_or(0, |v| v.width_cutoff_rejections),
                        d.experiment.as_ref().map_or(0, |v| v.prefix_merges),
                    );
                } else {
                    println!("KEY\t{id}\t{label}\t{offset}\t{elapsed}\t0\t0\t0\tNone\t0\t0");
                }
            }
            let frame = engine.frame();
            if let Some(d) = engine.search_diagnostic() {
                if let Some(row) = &d.experiment {
                    println!(
                        "LANES\t{id}\t{label}\t{:?}\t{:?}\t{}\t{:?}\t{:?}",
                        row.context,
                        row.assisted,
                        row.promoted,
                        row.confidence,
                        row.displaced_ordinary
                    );
                }
                for (rank, candidate) in frame.candidates.iter().enumerate() {
                    let path = d.paths.iter().find(|p| p.candidate_id == candidate.id);
                    println!(
                        "CANDIDATE\t{id}\t{label}\t{}\t{}\t{}\t{:?}",
                        rank + 1,
                        candidate.text,
                        candidate.id,
                        path
                    );
                }
            }
            let choice = frame
                .candidates
                .iter()
                .position(|candidate| candidate.text.as_str() == *target);
            let Some(rank) = choice else {
                continue;
            };
            let start = Instant::now();
            let selected = engine.select_candidate(frame.revision, &frame.candidates[rank].id);
            let select_elapsed = start.elapsed().as_nanos();
            let request = selected.commit.ok_or("固定候选应该生成提交请求")?;
            let learning = engine.pending_selection().is_some();
            let start = Instant::now();
            let result = engine.handle(InputEvent::CommitSucceeded { id: request.id });
            let applied = start.elapsed().as_nanos();
            assert!(result.error.is_none());
            println!(
                "APPLIED\t{id}\t{label}\t{}\t{}\t{select_elapsed}\t{applied}\t{learning}",
                rank + 1,
                request.text
            );
        }
    }
    Ok(())
}
