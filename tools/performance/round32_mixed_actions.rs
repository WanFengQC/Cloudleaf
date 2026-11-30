//! 公开开发样例重放；只读固定词典与 lexical，记录候选、提交和解释。
use cloudleaf_input::{
    CorrectionConfig, FuzzyDirection, FuzzyPair, FuzzyRule, InputConfig, InputEngine,
    LanguageSnapshot, SchemeConfig, SearchSnapshot,
};
use cloudleaf_search::{
    Config, LanguageModelSnapshot, Lattice, Lexicon, Method, Ranker, search_graph,
};
use cloudleaf_types::{ErrorCode, InputEvent, Key, KeyDisposition};
use std::{error::Error, fs, sync::Arc};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [runtime, runtime_sha, lexical, lexical_sha, fixture] = args.as_slice() else {
        return Err("用法：round32_mixed_actions RUNTIME SHA LEXICAL SHA FIXTURE".into());
    };
    let dict_text = fs::read_to_string(runtime)?;
    let lexical_text = fs::read_to_string(lexical)?;
    let snapshot = Arc::new(SearchSnapshot::from_verified_tsv(&dict_text, runtime_sha)?);
    let language = Arc::new(LanguageSnapshot::from_verified_tsv(
        &lexical_text,
        lexical_sha,
        &snapshot,
    )?);
    let lexicon = Lexicon::from_tsv(&dict_text)?;
    let model = LanguageModelSnapshot::from_tsv(&lexical_text, &lexicon, runtime_sha)?;
    let config = Config {
        method: Method::PositionDag,
        ranker: Ranker::Lexical,
        output_k: 10,
        max_input_bytes: 64,
        max_letters: 64,
        ..Config::default()
    };
    let mut engine = InputEngine::with_language(
        snapshot,
        config.clone(),
        language,
        None,
        InputConfig::default(),
    )?;
    engine.handle(InputEvent::Activate);
    println!(
        "META\t{runtime_sha}\t{lexical_sha}\t{}\t{}\t{}",
        config.max_edges, config.max_expansions, config.max_resident_paths
    );

    let cases = fs::read_to_string(fixture)?;
    for line in cases.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [id, mode, raw, target] = fields.as_slice() else {
            return Err("要求四列：标识、方案、按键、比较文字".into());
        };
        let mut scheme = SchemeConfig::default();
        match *mode {
            "correction" => scheme.correction = Some(CorrectionConfig::default()),
            "fuzzy-nl" => scheme.fuzzy.push(FuzzyRule {
                pair: FuzzyPair::NL,
                direction: FuzzyDirection::Both,
            }),
            "mixed" | "full" => {}
            _ => return Err("未知开发比较配置".into()),
        }
        engine.handle(InputEvent::FocusLost);
        engine.reconfigure_scheme(scheme.clone())?;
        engine.reconfigure_mixed_input(*mode == "mixed")?;
        type_case(&mut engine, raw);
        let frame = engine.frame();
        let rank = frame
            .candidates
            .iter()
            .position(|c| c.text == *target)
            .map(|index| index + 1);
        println!(
            "CASE\t{id}\t{mode}\t{raw}\t{target}\t{rank:?}\t{}",
            frame.candidates.len()
        );
        for (index, candidate) in frame.candidates.iter().enumerate() {
            println!(
                "CANDIDATE\t{id}\t{}\t{}\t{:?}\t{}",
                index + 1,
                candidate.text,
                candidate.match_kind,
                candidate.id
            );
        }
        if *mode != "mixed" {
            let graph = Lattice::build_with_scheme(&lexicon, raw, &config, &scheme)?;
            let pool = Config {
                output_k: 50,
                context_pool: 50,
                ..config.clone()
            };
            let result = search_graph(&lexicon, &graph, &pool, Some(model.model()), None)?;
            let exact_targets = graph
                .edges()
                .iter()
                .enumerate()
                .filter(|(_, edge)| {
                    edge.start == 0
                        && edge.end == graph.letters().len()
                        && lexicon.entries()[edge.entry].text == *target
                })
                .map(|(index, _)| graph.interpretation(index))
                .collect::<Vec<_>>();
            let pool_rank = result
                .candidates
                .iter()
                .position(|c| c.text == *target)
                .map(|i| i + 1);
            println!(
                "POOL\t{id}\t{pool_rank:?}\t{}\t{:?}\t{exact_targets:?}",
                result.candidates.len(),
                result.statistics.budget
            );
        }
        let actions: &[&str] = if *id == "review-23" {
            &[
                "enter",
                "literal",
                "navigate-literal",
                "space",
                "numeric-fifth",
                "navigate-fifth",
                "stale",
                "escape",
            ]
        } else if matches!(*id, "review-05" | "review-06" | "review-07" | "review-08") {
            &["enter", "select-target", "literal"]
        } else {
            &["enter", "literal"]
        };
        for action in actions {
            engine.handle(InputEvent::FocusLost);
            type_case(&mut engine, raw);
            record_action(&mut engine, id, action, target);
        }
    }
    Ok(())
}

fn type_case(engine: &mut InputEngine, raw: &str) {
    for ch in raw.chars() {
        let key = Key::Char(ch);
        assert_eq!(engine.key_disposition(key), KeyDisposition::Handle);
        let result = engine.handle(InputEvent::Key(key));
        assert!(result.handled && result.error.is_none() && result.commit.is_none());
    }
    assert_eq!(engine.frame().preedit, raw);
}

fn record_action(engine: &mut InputEngine, id: &str, action: &str, target: &str) {
    let frame = engine.frame();
    let result = match action {
        "enter" => engine.handle(InputEvent::Key(Key::Enter)),
        "space" => engine.handle(InputEvent::Key(Key::Space)),
        "literal" => engine.confirm_literal(frame.revision, ""),
        "select-target" => {
            let Some(candidate) = frame
                .candidates
                .iter()
                .find(|candidate| candidate.text == target)
            else {
                println!("ACTION\t{id}\t{action}\tNotInFrame\t{}\t0", frame.preedit);
                return;
            };
            engine.select_candidate(frame.revision, &candidate.id)
        }
        "numeric-fifth" => {
            assert!(frame.candidates.len() >= 5);
            engine.handle(InputEvent::Key(Key::Down));
            engine.handle(InputEvent::Key(Key::Char('5')))
        }
        "navigate-literal" => {
            let Some(index) = frame
                .candidates
                .iter()
                .position(|candidate| candidate.text == frame.preedit)
            else {
                println!("ACTION\t{id}\t{action}\tNotInFrame\t{}\t0", frame.preedit);
                return;
            };
            for _ in 0..index {
                engine.handle(InputEvent::Key(Key::Down));
            }
            engine.handle(InputEvent::Key(Key::Enter))
        }
        "navigate-fifth" => {
            assert!(frame.candidates.len() >= 5);
            for _ in 0..4 {
                engine.handle(InputEvent::Key(Key::Down));
            }
            engine.handle(InputEvent::Key(Key::Enter))
        }
        "stale" => {
            engine.handle(InputEvent::Key(Key::Backspace));
            let edited = engine.frame();
            let result = engine.select_candidate(frame.revision, &frame.candidates[4].id);
            assert_eq!(
                result.error.as_ref().map(|error| error.code),
                Some(ErrorCode::StaleCandidate)
            );
            assert_eq!(engine.frame(), edited);
            result
        }
        "escape" => {
            let result = engine.handle(InputEvent::Key(Key::Escape));
            assert!(result.frame.preedit.is_empty());
            result
        }
        _ => unreachable!(),
    };
    if let Some(commit) = result.commit {
        let selected = engine
            .pending_selection()
            .map_or(0, |proposal| proposal.entries.len());
        let acknowledged = engine.handle(InputEvent::CommitSucceeded { id: commit.id });
        assert!(acknowledged.error.is_none() && acknowledged.frame.preedit.is_empty());
        println!(
            "ACTION\t{id}\t{action}\tApplied\t{}\t{selected}",
            commit.text
        );
    } else {
        println!(
            "ACTION\t{id}\t{action}\t{:?}\t{}\t0",
            result.error.map(|error| error.code),
            result.frame.preedit
        );
    }
}
