//! 使用固定开发轨迹重放实际选词与回执，不读取应用窗口。
use cloudleaf_input::{
    CorrectionConfig, ExperimentalStrategy, FuzzyDirection, FuzzyPair, FuzzyRule, InputConfig,
    InputEngine, LanguageSnapshot, LightweightRerank, PinyinScheme, ResearchLanguageSnapshot,
    SchemeConfig, SearchSnapshot, WordResearchPolicy,
};
use cloudleaf_search::{
    Cancellation, Config, Method, Ranker, ResearchRanker,
    augmentation::{DeepFusion, LanguageOrder},
};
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
        ..,
    ] = args.as_slice()
    else {
        return Err(
            "用法: round34_candidate_replay RUNTIME SHA LEXICAL SHA CHARACTER SHA FIXTURE [MODE]"
                .into(),
        );
    };
    let selector = args.get(7).map(String::as_str);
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
    let language_order = match selector {
        Some("word-unigram") => Some(LanguageOrder::Unigram),
        Some("word-bigram") => Some(LanguageOrder::Bigram),
        Some("word-character") => Some(LanguageOrder::Character),
        Some("word-joint") => Some(LanguageOrder::Joint),
        Some("word-conditional" | "word-selective") => Some(LanguageOrder::Conditional),
        _ => None,
    };
    let words = if language_order.is_some() {
        let [artifact, sha] = &args[8..] else {
            return Err("词级回放需要固定模型路径与 SHA".into());
        };
        let words = ResearchLanguageSnapshot::from_verified_tsv(
            &std::fs::read_to_string(artifact)?,
            sha,
            &snapshot,
            Some(character.clone()),
            ResearchRanker::Word,
            50,
        )?;
        println!(
            "WORD_MODEL\t{sha}\t{}\t{}",
            words.version(),
            words.estimated_bytes()
        );
        Some(words)
    } else {
        None
    };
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
        let interactive = || ExperimentalStrategy::Realtime {
            character: character.clone(),
            rerank: LightweightRerank::Confidence,
        };
        for (label, strategy) in [
            ("stable", ExperimentalStrategy::Stable),
            (
                "fast-character",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Character,
                },
            ),
            (
                "fast-confidence",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            (
                "deep",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            (
                "deep-protected",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            (
                "deep-evidence",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            (
                "deep-adaptive",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            (
                "deep-unified",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            (
                "deep-unified-frontier",
                ExperimentalStrategy::Realtime {
                    character: character.clone(),
                    rerank: LightweightRerank::Confidence,
                },
            ),
            ("deep-selective", interactive()),
            ("word-unigram", interactive()),
            ("word-bigram", interactive()),
            ("word-character", interactive()),
            ("word-joint", interactive()),
            ("word-conditional", interactive()),
            ("word-selective", interactive()),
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
            let policy = match label {
                "deep-protected" => Some(DeepFusion::Protected),
                "deep-evidence" => Some(DeepFusion::Evidence),
                "deep-adaptive" => Some(DeepFusion::Adaptive),
                "deep-unified" => Some(DeepFusion::Unified),
                "deep-unified-frontier" => Some(DeepFusion::UnifiedFrontier),
                "deep-selective" => Some(DeepFusion::SelectiveFrontier),
                _ => None,
            };
            let round38 = label == "deep-selective" || label.starts_with("word-");
            if round38 && selector != Some(label) {
                continue;
            }
            if match selector {
                Some("all") => policy.is_some(),
                Some("round36") => !matches!(
                    label,
                    "stable" | "deep" | "deep-protected" | "deep-evidence" | "deep-adaptive"
                ),
                Some("round37") => policy.is_none() && !matches!(label, "stable" | "deep"),
                Some(mode) => mode != label,
                None => {
                    policy.is_some()
                        || matches!(label, "fast-character" | "fast-confidence" | "deep")
                }
            } {
                continue;
            }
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
            engine.set_candidate_profiling(
                std::env::var_os("CLOUDLEAF_PROFILE_CANDIDATES").is_some(),
            );
            engine.handle(InputEvent::Activate);
            for (offset, key) in raw.chars().enumerate() {
                let start = Instant::now();
                let result = engine.handle(InputEvent::Key(Key::Char(key)));
                let elapsed = start.elapsed().as_nanos();
                let diag = engine
                    .search_diagnostic()
                    .filter(|d| d.revision == result.frame.revision);
                if let Some(d) = diag {
                    if let Some(t) = &d.timings {
                        println!(
                            "TIMING\t{id}\t{label}\t{offset}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                            t.graph_ns,
                            t.lexical_ns,
                            t.augmentation_ns,
                            t.lightweight_ns,
                            t.projection_ns,
                            t.identity_ns,
                            t.publish_ns
                        );
                    }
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
            if label == "deep" || policy.is_some() || round38 {
                let before = engine.frame();
                let start = Instant::now();
                match engine.prepare_deep_candidates() {
                    Ok(request) => {
                        let prepared = start.elapsed().as_nanos();
                        let bytes = request.estimated_bytes();
                        let start = Instant::now();
                        let cancellation = Cancellation::default();
                        let output =
                            if let Some((snapshot, order)) = words.as_ref().zip(language_order) {
                                request.compute_with_words(
                                    &cancellation,
                                    snapshot,
                                    WordResearchPolicy {
                                        order,
                                        selective_frontier: label == "word-selective",
                                    },
                                )?
                            } else if let Some(policy) = policy {
                                request.compute_with_fusion(&cancellation, policy)?
                            } else {
                                request.compute(&cancellation)?
                            };
                        let finished = start.elapsed().as_nanos();
                        assert_eq!(engine.frame(), before);
                        let mark = output.diagnostic();
                        println!(
                            "DEEP\t{id}\t{prepared}\t{finished}\t{bytes}\t{:?}\t{}\t{}\t{}\t{}",
                            mark.context,
                            mark.work.graph_edges,
                            mark.work.expansions,
                            mark.work.resident_high_water,
                            output.is_publishable()
                        );
                        if let Some(trace) = output.fusion_diagnostic() {
                            println!(
                                "FUSION\t{id}\t{label}\t{}\t{:?}\t{}\t{}",
                                trace.protected,
                                trace.mixed,
                                trace.mixed_work.expansions,
                                trace.mixed_work.resident_high_water
                            );
                            if policy == Some(DeepFusion::UnifiedFrontier) || round38 {
                                println!(
                                    "FRONTIER\t{id}\t{label}\t{:?}\t{}\t{}",
                                    trace.frontier,
                                    trace.frontier_work.expansions,
                                    trace.frontier_work.resident_high_water
                                );
                            }
                            if round38 {
                                println!(
                                    "FRONTIER_SELECTIVE\t{id}\t{label}\t{}\t{}",
                                    trace.selective_supported, trace.selective_added
                                );
                            }
                        }
                        if let Some(trace) = output.word_ranking() {
                            println!(
                                "WORD\t{id}\t{label}\t{}\t{}\t{}\t{:?}\t{}\t{}\t{:?}\t{:?}",
                                trace.scored,
                                trace.unscored,
                                trace.comparisons,
                                trace.promoted_from,
                                trace.previous_observed,
                                trace.budget_refused,
                                trace.anchor,
                                trace.proposed
                            );
                        }
                        if output.is_publishable() {
                            let start = Instant::now();
                            let updated =
                                engine.publish_deep_candidates(before.revision, &output)?;
                            println!(
                                "PUBLISH\t{id}\t{}\t{}\t{}",
                                start.elapsed().as_nanos(),
                                before.revision,
                                updated.revision
                            );
                            assert!(
                                engine
                                    .select_candidate(before.revision, &before.candidates[0].id)
                                    .commit
                                    .is_none()
                            );
                        }
                    }
                    Err(error) => println!("DEEP_UNAVAILABLE\t{id}\t{:?}", error.code),
                }
            }
            let frame = engine.frame();
            if selector.is_some() {
                println!(
                    "FRAME\t{id}\t{label}\t{}\t{}",
                    frame.revision,
                    frame.candidates.len()
                );
            }
            if let Some(d) = engine.search_diagnostic() {
                if let Some(stats) = &d.realtime {
                    println!(
                        "FAST\t{id}\t{label}\t{}\t{}\t{}\t{}",
                        stats.scored,
                        stats.comparisons,
                        stats.character_transitions,
                        stats.promoted
                    );
                }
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
            }
            for (rank, candidate) in frame.candidates.iter().enumerate() {
                if selector.is_none() && engine.search_diagnostic().is_none() {
                    break;
                }
                let path = engine
                    .search_diagnostic()
                    .and_then(|d| d.paths.iter().find(|p| p.candidate_id == candidate.id));
                println!(
                    "CANDIDATE\t{id}\t{label}\t{}\t{}\t{}\t{:?}",
                    rank + 1,
                    candidate.text,
                    candidate.id,
                    path
                );
            }
            let choice = frame.candidates.iter().position(|candidate| {
                selector.is_some_and(|_| target.split('|').any(|item| candidate.text == item))
                    || candidate.text == *target
            });
            let Some(rank) = choice else {
                continue;
            };
            let candidate = &frame.candidates[rank];
            let mut selection = frame.clone();
            if policy.is_some() || round38 {
                while rank >= selection.page_start.saturating_add(selection.page_size) {
                    let previous = selection.page_start;
                    selection = engine.handle(InputEvent::Key(Key::PageDown)).frame;
                    assert!(selection.page_start > previous);
                }
                assert_eq!(selection.candidates[rank].id, candidate.id);
                println!(
                    "SELECT_PAGE\t{id}\t{label}\t{}\t{}",
                    rank + 1,
                    selection.page_start
                );
            }
            let start = Instant::now();
            let selected = engine.select_candidate(selection.revision, &candidate.id);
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
