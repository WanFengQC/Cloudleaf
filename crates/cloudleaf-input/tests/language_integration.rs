use cloudleaf_input::{InputConfig, InputEngine, LanguageSnapshot, SearchSnapshot};
use cloudleaf_search::{Config, Method, Ranker};
use cloudleaf_types::{ErrorCode, InputEvent, Key};
use ring::digest::{SHA256, digest};
use std::sync::Arc;

fn hash(text: &str) -> String {
    digest(&SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const WORDS: &str = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\na\tma\t甲\t\tunknown\t\tfixture\ta\tMIT\nb\tma\t乙\t\tunknown\t\tfixture\tb\tMIT\nc\tna\t丙\t\tunknown\t\tfixture\tc\tMIT\n";

fn cfg() -> Config {
    Config {
        method: Method::PositionDag,
        ranker: Ranker::Lexical,
        ..Config::default()
    }
}

fn fixtures(prefer_b: bool) -> (Arc<SearchSnapshot>, Arc<LanguageSnapshot>) {
    let snapshot = Arc::new(SearchSnapshot::from_verified_tsv(WORDS, &hash(WORDS)).unwrap());
    let rows = if prefer_b {
        "<lexical>\ta\t1\n<lexical>\tb\t100\n"
    } else {
        "<lexical>\ta\t100\n<lexical>\tb\t1\n"
    };
    let text = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tstable-ids\nusage\tmechanical\nkind\tlexical\ntraining_split\ttrain\nprevious\tnext\tcount\n{rows}",
        hash(WORDS),
        "a".repeat(64)
    );
    let language =
        Arc::new(LanguageSnapshot::from_verified_tsv(&text, &hash(&text), &snapshot).unwrap());
    (snapshot, language)
}

#[test]
fn model_switch_invalidates_old_candidates_and_preserves_transaction_guards() {
    let (snapshot, model_a) = fixtures(false);
    let (_, model_b) = fixtures(true);
    let mut engine = InputEngine::with_language(
        snapshot.clone(),
        cfg(),
        model_a,
        None,
        InputConfig::default(),
    )
    .unwrap();
    engine.handle(InputEvent::Activate);
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    let old = engine.frame();
    assert_eq!(old.candidates[0].text, "甲");
    engine
        .reconfigure_search(cfg(), Some(model_b.clone()), None)
        .unwrap();
    let new = engine.frame();
    assert_eq!(new.preedit, old.preedit);
    assert_eq!(new.candidates[0].text, "乙");
    assert!(new.revision > old.revision);
    assert_eq!(
        engine
            .select_candidate(old.revision, &old.candidates[0].id)
            .error
            .unwrap()
            .code,
        ErrorCode::StaleCandidate
    );
    assert_eq!(
        engine.search_diagnostic().unwrap().model_version.as_deref(),
        Some(model_b.version())
    );
    assert!(new.candidates.iter().all(|c| c.frequency.is_none()));
    let commit = engine.handle(InputEvent::Key(Key::Space)).commit.unwrap();
    assert_eq!(commit.text, "乙");
    assert!(
        engine
            .reconfigure_search(cfg(), Some(model_b.clone()), None)
            .is_err()
    );
    engine.handle(InputEvent::CommitFailed { id: commit.id });
    assert!(
        engine
            .reconfigure_search(cfg(), Some(model_b), None)
            .is_err()
    );
    assert!(engine.replace_search_snapshot(snapshot).is_err());
}

#[test]
fn no_model_and_wrong_dictionary_or_hash_are_rejected_before_queries() {
    let (snapshot, language) = fixtures(true);
    assert!(InputEngine::with_search(snapshot.clone(), cfg(), InputConfig::default()).is_err());
    assert!(LanguageSnapshot::from_verified_tsv("wrong", &"0".repeat(64), &snapshot).is_err());
    let changed = WORDS.replace("fixture", "different");
    let next = Arc::new(SearchSnapshot::from_verified_tsv(&changed, &hash(&changed)).unwrap());
    assert!(
        InputEngine::with_language(
            next.clone(),
            cfg(),
            language.clone(),
            None,
            InputConfig::default()
        )
        .is_err()
    );
    let mut engine =
        InputEngine::with_language(snapshot, cfg(), language, None, InputConfig::default())
            .unwrap();
    assert!(engine.replace_search_snapshot(next).is_err());
}

#[test]
fn explicit_left_context_changes_only_the_finite_bigram_pool() {
    let (snapshot, _) = fixtures(false);
    let text = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tstable-ids\nusage\tmechanical\nkind\tbigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\ta\t1\n<bos>\tb\t20\n<bos>\tc\t11\na\t<eos>\t11\nb\t<eos>\t21\nc\ta\t10\nc\tb\t1\n",
        hash(WORDS),
        "a".repeat(64)
    );
    let language =
        Arc::new(LanguageSnapshot::from_verified_tsv(&text, &hash(&text), &snapshot).unwrap());
    let config = Config {
        method: Method::ExactDag,
        ranker: Ranker::ContextRerank,
        ..Config::default()
    };
    let mut engine = InputEngine::with_language(
        snapshot,
        config.clone(),
        language.clone(),
        None,
        InputConfig::default(),
    )
    .unwrap();
    engine.handle(InputEvent::Activate);
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    assert_eq!(engine.frame().candidates[0].text, "乙");
    engine
        .reconfigure_search(config, Some(language), Some("c".into()))
        .unwrap();
    assert_eq!(engine.frame().candidates[0].text, "甲");
    let diagnostic = engine.search_diagnostic().unwrap();
    assert!(diagnostic.finite_pool_only);
    assert_ne!(diagnostic.paths[0].features.context_units, 0);
}

#[test]
fn character_model_switch_preserves_raw_revision_and_commit_guards() {
    let (snapshot, lexical) = fixtures(true);
    let text = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t甲\t100\n<bos>\t乙\t1\n甲\t<eos>\t100\n乙\t<eos>\t1\n",
        snapshot.version(),
        "a".repeat(64)
    );
    let language =
        Arc::new(LanguageSnapshot::from_verified_tsv(&text, &hash(&text), &snapshot).unwrap());
    let character = Config {
        method: Method::ExactDag,
        ranker: Ranker::CharacterBigram,
        ..cfg()
    };
    assert!(
        InputEngine::with_search(snapshot.clone(), character.clone(), InputConfig::default())
            .is_err()
    );
    assert!(
        InputEngine::with_language(
            snapshot.clone(),
            character.clone(),
            lexical.clone(),
            None,
            InputConfig::default()
        )
        .is_err()
    );
    assert!(
        InputEngine::with_language(
            snapshot.clone(),
            cfg(),
            language.clone(),
            None,
            InputConfig::default()
        )
        .is_err()
    );
    let mut engine = InputEngine::with_language(
        snapshot.clone(),
        cfg(),
        lexical.clone(),
        None,
        InputConfig::default(),
    )
    .unwrap();
    engine.handle(InputEvent::Activate);
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    let old = engine.frame();
    assert_eq!(old.candidates[0].text, "乙");
    engine
        .reconfigure_search(character.clone(), Some(language.clone()), None)
        .unwrap();
    let new = engine.frame();
    assert_eq!(new.preedit, old.preedit);
    assert_eq!(new.candidates[0].text, "甲");
    assert!(new.revision > old.revision);
    assert_eq!(
        engine
            .select_candidate(old.revision, &old.candidates[0].id)
            .error
            .unwrap()
            .code,
        ErrorCode::StaleCandidate
    );
    let diagnostic = engine.search_diagnostic().unwrap();
    assert_eq!(
        diagnostic.paths[0].score,
        diagnostic.paths[0].features.character_units
    );
    assert_eq!(
        diagnostic.model_version.as_deref(),
        Some(language.version())
    );
    let commit = engine.handle(InputEvent::Key(Key::Space)).commit.unwrap();
    assert_eq!(commit.text, "甲");
    assert!(
        engine
            .reconfigure_search(cfg(), Some(lexical.clone()), None)
            .is_err()
    );
    engine.handle(InputEvent::CommitFailed { id: commit.id });
    assert!(
        engine
            .reconfigure_search(cfg(), Some(lexical), None)
            .is_err()
    );
    assert!(engine.replace_search_snapshot(snapshot).is_err());
    assert!(
        InputEngine::with_language(
            fixtures(false).0,
            character.clone(),
            language.clone(),
            None,
            InputConfig::default()
        )
        .is_err()
    );
    let snapshot = engine.search_diagnostic().unwrap().snapshot_version.clone();
    assert_eq!(snapshot, language.metadata().lexicon_sha256);
    let snapshot = fixtures(false).0;
    let language =
        Arc::new(LanguageSnapshot::from_verified_tsv(&text, &hash(&text), &snapshot).unwrap());
    let mut engine =
        InputEngine::with_language(snapshot, character, language, None, InputConfig::default())
            .unwrap();
    engine.handle(InputEvent::Activate);
    for ch in "qz".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    assert!(engine.frame().candidates.is_empty());
    assert_eq!(
        engine
            .handle(InputEvent::Key(Key::Enter))
            .commit
            .unwrap()
            .text,
        "qz"
    );
}

#[test]
fn resource_switch_keeps_complete_provenance_and_rejects_old_transactions() {
    let (base, model) = fixtures(true);
    let rows = concat!(
        "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n",
        "a\tma\t甲\t\tunknown\t\tfixture\ta\tMIT\n",
        "other\tma\t甲\t\tunknown\t\talternate\tone\tMIT\n",
        "different\tmai\t甲\t\tunknown\t\talternate\ttwo\tMIT\n"
    );
    let supplement = SearchSnapshot::from_verified_tsv(rows, &hash(rows)).unwrap();
    let stack = Arc::new(base.with_supplement(&supplement).unwrap());
    assert_eq!(stack.entries().len(), 5);
    assert_eq!(
        stack
            .entries()
            .iter()
            .filter(|row| row.text == "甲")
            .count(),
        3
    );
    let corrupt = rows.replace("a\tma\t甲", "a\tma\t丁");
    let conflicting = SearchSnapshot::from_verified_tsv(&corrupt, &hash(&corrupt)).unwrap();
    assert!(base.with_supplement(&conflicting).is_err());

    let mut engine = InputEngine::with_language(
        base.clone(),
        cfg(),
        model.clone(),
        None,
        InputConfig::default(),
    )
    .unwrap();
    engine.handle(InputEvent::Activate);
    assert!(
        engine
            .prepare_idle_resources(stack.clone(), Some(model.clone()))
            .is_err()
    );
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    engine.handle(InputEvent::Key(Key::Left));
    let previous = engine.frame();
    assert!(engine.prepare_idle_resources(stack.clone(), None).is_err());
    assert_eq!(previous, engine.frame());
    let request = engine.handle(InputEvent::Key(Key::Space)).commit.unwrap();
    assert!(engine.prepare_idle_resources(stack.clone(), None).is_err());
    engine.handle(InputEvent::CommitFailed { id: request.id });
    assert!(engine.prepare_idle_resources(stack.clone(), None).is_err());
    engine.handle(InputEvent::Key(Key::Escape));

    let revision = engine.frame().revision;
    engine
        .prepare_idle_resources(stack.clone(), None)
        .unwrap()
        .apply();
    assert!(engine.frame().revision > revision);
    assert_eq!(engine.search_snapshot_version(), Some(stack.version()));
    assert!(
        engine
            .translation_source_identity(None)
            .input_model
            .is_none()
    );
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    assert_eq!(
        engine
            .frame()
            .candidates
            .iter()
            .filter(|candidate| candidate.text == "甲")
            .count(),
        1
    );
    assert_eq!(
        engine
            .select_candidate(previous.revision, &previous.candidates[0].id)
            .error
            .unwrap()
            .code,
        ErrorCode::StaleCandidate,
    );
    engine.handle(InputEvent::Key(Key::Escape));
    engine
        .prepare_idle_resources(base.clone(), Some(model.clone()))
        .unwrap()
        .apply();
    assert_eq!(
        engine
            .translation_source_identity(None)
            .input_model
            .as_deref(),
        Some(model.version())
    );
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    assert_eq!(engine.frame().candidates[0].text, "乙");
}

#[test]
fn optional_candidates_reuse_frame_selection_without_learning_or_stale_replay() {
    use cloudleaf_input::ExperimentalStrategy;
    use cloudleaf_search::augmentation::{CandidateSource, LaneStatus};

    let (snapshot, lexical) = fixtures(true);
    let text = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t甲\t100\n<bos>\t乙\t1\n甲\t<eos>\t100\n乙\t<eos>\t1\n",
        snapshot.version(),
        "a".repeat(64)
    );
    let character =
        Arc::new(LanguageSnapshot::from_verified_tsv(&text, &hash(&text), &snapshot).unwrap());
    let mut engine = InputEngine::with_language(
        snapshot.clone(),
        cfg(),
        lexical.clone(),
        None,
        InputConfig::default(),
    )
    .unwrap();
    engine.handle(InputEvent::Activate);
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    let stable = engine.frame();
    assert_eq!(stable.candidates[0].text, "乙");
    assert!(
        engine
            .configure_experimental_strategy(ExperimentalStrategy::Context {
                character: lexical.clone(),
                promote: false,
            })
            .is_err()
    );
    assert_eq!(engine.frame(), stable);
    let strategy = ExperimentalStrategy::Context {
        character,
        promote: false,
    };
    engine
        .configure_experimental_strategy(strategy.clone())
        .unwrap();
    let experimental = engine.frame();
    let diagnostic = engine.search_diagnostic().unwrap();
    let experiment = diagnostic.experiment.as_ref().unwrap();
    assert!(matches!(
        experiment.context,
        LaneStatus::Complete | LaneStatus::Approximate
    ));
    assert!(!experiment.promoted);
    assert_ne!(experimental.candidates[0].id, stable.candidates[0].id);
    let target = experimental
        .candidates
        .iter()
        .find(|row| row.text == "甲")
        .unwrap();
    let index = experimental
        .candidates
        .iter()
        .position(|row| row.id == target.id)
        .unwrap();
    let evidence = diagnostic
        .paths
        .iter()
        .find(|row| row.candidate_id == target.id)
        .unwrap();
    assert_eq!(evidence.edges[0].entry_id, "a");
    assert!(
        evidence
            .provenance
            .as_ref()
            .unwrap()
            .sources
            .contains(&CandidateSource::Character)
    );
    assert_eq!(
        engine
            .select_candidate(stable.revision, &stable.candidates[0].id)
            .error
            .unwrap()
            .code,
        ErrorCode::StaleCandidate,
    );
    let digit = char::from_digit((index + 1) as u32, 10).unwrap();
    let request = engine
        .handle(InputEvent::Key(Key::Char(digit)))
        .commit
        .unwrap();
    assert_eq!(request.text, "甲");
    assert!(engine.pending_selection().is_none());
    assert_eq!(
        engine
            .configure_experimental_strategy(ExperimentalStrategy::Stable)
            .unwrap_err()
            .code,
        ErrorCode::CommitPending
    );
    assert_eq!(
        engine.handle(InputEvent::RetryCommit).error.unwrap().code,
        ErrorCode::CommitPending
    );
    assert!(
        engine
            .handle(InputEvent::CommitSucceeded { id: request.id })
            .error
            .is_none()
    );
    assert_eq!(
        engine
            .handle(InputEvent::CommitSucceeded { id: request.id })
            .error
            .unwrap()
            .code,
        ErrorCode::StaleCommit
    );
    for ch in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(ch)));
    }
    assert!(engine.search_diagnostic().unwrap().experiment.is_some());
    let old = engine.frame();
    engine
        .replace_search_resources(snapshot, Some(lexical))
        .unwrap();
    assert_eq!(engine.frame().candidates, stable.candidates);
    assert!(engine.search_diagnostic().unwrap().experiment.is_none());
    assert!(
        engine
            .select_candidate(old.revision, &old.candidates[0].id)
            .commit
            .is_none()
    );
}

#[test]
fn realtime_deep_is_single_use_cancelled_and_explicitly_published() {
    use cloudleaf_input::{ExperimentalStrategy, LightweightRerank, MAX_DEEP_SNAPSHOT_BYTES};
    use cloudleaf_search::{Cancellation, augmentation::LaneStatus};

    let (snapshot, lexical) = fixtures(true);
    let text = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t甲\t100\n<bos>\t乙\t1\n甲\t<eos>\t100\n乙\t<eos>\t1\n",
        snapshot.version(),
        "a".repeat(64)
    );
    let character =
        Arc::new(LanguageSnapshot::from_verified_tsv(&text, &hash(&text), &snapshot).unwrap());
    let mut engine =
        InputEngine::with_language(snapshot, cfg(), lexical, None, InputConfig::default()).unwrap();
    let strategy = ExperimentalStrategy::Realtime {
        character,
        rerank: LightweightRerank::Confidence,
    };
    engine.configure_experimental_strategy(strategy).unwrap();
    engine.handle(InputEvent::Activate);
    for key in "ma".chars() {
        engine.handle(InputEvent::Key(Key::Char(key)));
    }
    let fast = engine.frame();
    let diagnostic = engine.search_diagnostic().unwrap();
    assert!(diagnostic.experiment.is_none());
    assert!(diagnostic.realtime.as_ref().unwrap().scored > 0);
    let request = engine.prepare_deep_candidates().unwrap();
    assert!(request.estimated_bytes() <= MAX_DEEP_SNAPSHOT_BYTES);
    assert!(engine.prepare_deep_candidates().is_err());
    assert_eq!(engine.frame(), fast);
    let token = Cancellation::default();
    let ready = request.compute(&token).unwrap();
    assert!(ready.is_publishable());
    assert!(matches!(
        ready.diagnostic().context,
        LaneStatus::Complete | LaneStatus::Approximate
    ));
    assert_eq!(engine.frame(), fast);
    engine.handle(InputEvent::Key(Key::Down));
    assert_eq!(
        engine
            .publish_deep_candidates(fast.revision, &ready)
            .unwrap_err()
            .code,
        ErrorCode::StaleCandidate
    );

    engine.handle(InputEvent::Key(Key::Backspace));
    engine.handle(InputEvent::Key(Key::Char('a')));
    let frame = engine.frame();
    assert_eq!(
        engine
            .publish_deep_candidates(frame.revision, &ready)
            .unwrap_err()
            .code,
        ErrorCode::StaleCandidate
    );
    let request = engine.prepare_deep_candidates().unwrap();
    token.cancel();
    assert_eq!(
        request.compute(&token).err().unwrap().code,
        ErrorCode::StaleCandidate
    );
    assert_eq!(engine.frame(), frame);
    engine.handle(InputEvent::Key(Key::Backspace));
    engine.handle(InputEvent::Key(Key::Char('a')));
    let frame = engine.frame();
    let token = Cancellation::default();
    let ready = engine
        .prepare_deep_candidates()
        .unwrap()
        .compute(&token)
        .unwrap();
    assert_eq!(engine.frame(), frame);
    let published = engine
        .publish_deep_candidates(frame.revision, &ready)
        .unwrap();
    assert!(published.revision > frame.revision);
    assert_eq!(published.preedit, frame.preedit);
    assert_ne!(published.candidates[0].id, frame.candidates[0].id);
    assert!(
        engine
            .select_candidate(frame.revision, &frame.candidates[0].id)
            .commit
            .is_none()
    );
    let request = engine.handle(InputEvent::Key(Key::Enter)).commit.unwrap();
    assert_eq!(request.text, published.candidates[0].text);
    assert!(engine.pending_selection().is_none());
    assert!(
        engine
            .handle(InputEvent::CommitSucceeded { id: request.id })
            .error
            .is_none()
    );
    assert!(engine.prepare_deep_candidates().is_err());
}

#[test]
fn researched_fusion_protects_ordinary_ids_by_revision_and_commits_later_page() {
    use cloudleaf_input::{ExperimentalStrategy, LightweightRerank};
    use cloudleaf_search::{Cancellation, augmentation::DeepFusion};
    let (snapshot, lexical) = fixtures(true);
    let source = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t甲\t100\n<bos>\t乙\t1\n甲\t<eos>\t100\n乙\t<eos>\t1\n",
        snapshot.version(),
        "a".repeat(64)
    );
    let character =
        Arc::new(LanguageSnapshot::from_verified_tsv(&source, &hash(&source), &snapshot).unwrap());
    for policy in [
        DeepFusion::Protected,
        DeepFusion::Evidence,
        DeepFusion::Adaptive,
        DeepFusion::Unified,
        DeepFusion::UnifiedFrontier,
        DeepFusion::SelectiveFrontier,
    ] {
        let mut engine = InputEngine::with_language(
            snapshot.clone(),
            Config {
                output_k: 1,
                ..cfg()
            },
            lexical.clone(),
            None,
            InputConfig {
                page_size: 1,
                max_candidates: 2,
            },
        )
        .unwrap();
        engine
            .configure_experimental_strategy(ExperimentalStrategy::Realtime {
                character: character.clone(),
                rerank: LightweightRerank::Confidence,
            })
            .unwrap();
        engine.handle(InputEvent::Activate);
        for ch in "ma".chars() {
            engine.handle(InputEvent::Key(Key::Char(ch)));
        }
        let ordinary = engine.frame();
        assert_eq!(ordinary.candidates[0].text, "乙");
        let cancellation = Cancellation::default();
        let ready = engine
            .prepare_deep_candidates()
            .unwrap()
            .compute_with_fusion(&cancellation, policy)
            .unwrap();
        assert_eq!(ready.fusion_diagnostic().unwrap().protected, 1);
        assert_eq!(engine.frame(), ordinary);
        let published = engine
            .publish_deep_candidates(ordinary.revision, &ready)
            .unwrap();
        assert_eq!(published.candidates.len(), 2);
        assert_eq!(published.candidates[0].text, "乙");
        assert_eq!(published.candidates[1].text, "甲");
        assert_ne!(published.candidates[0].id, ordinary.candidates[0].id);
        assert_eq!(
            engine
                .select_candidate(ordinary.revision, &ordinary.candidates[0].id)
                .error
                .unwrap()
                .code,
            ErrorCode::StaleCandidate
        );
        assert!(
            !engine
                .handle(InputEvent::Key(Key::PageDown))
                .frame
                .candidates
                .is_empty()
        );
        let page = engine.frame();
        assert_eq!(page.page_start, 1);
        let selected = engine
            .select_candidate(page.revision, &page.candidates[1].id)
            .commit
            .unwrap();
        assert_eq!(selected.text, "甲");
        assert!(engine.pending_selection().is_none());
        assert!(
            engine
                .handle(InputEvent::CommitSucceeded { id: selected.id })
                .error
                .is_none()
        );
    }
}

#[test]
fn word_research_uses_only_confirmed_session_context_and_keeps_commit_contract() {
    use cloudleaf_input::{
        ExperimentalStrategy, LightweightRerank, ResearchLanguageSnapshot, ResearchLocalInput,
        WordResearchPolicy,
    };
    use cloudleaf_search::{Cancellation, ResearchRanker, augmentation::LanguageOrder};
    use cloudleaf_types::CommitOutcome;
    let (snapshot, lexical) = fixtures(true);
    let source = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{}\nsource_sha256\t{}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t丙\t10\n<bos>\t乙\t10\n<bos>\t甲\t10\n丙\t<eos>\t10\n乙\t<eos>\t10\n甲\t<eos>\t10\n",
        snapshot.version(),
        "a".repeat(64)
    );
    let character =
        Arc::new(LanguageSnapshot::from_verified_tsv(&source, &hash(&source), &snapshot).unwrap());
    let words = format!(
        "# cloudleaf-word-context-v2\nlexicon_sha256\t{}\ncorpus_sha256\t{}\nsource_policy_sha256\t{}\nusage\tresearch_only\nW\t</s>\t21\nW\t<s>\t21\nW\t丙\t20\nW\t乙\t20\nW\t甲\t1\nB\t<s>\t乙\t20\nB\t<s>\t甲\t1\nB\t丙\t</s>\t20\nB\t乙\t丙\t20\nB\t甲\t</s>\t1\n",
        snapshot.version(),
        "b".repeat(64),
        "a".repeat(64)
    );
    let model = ResearchLanguageSnapshot::from_verified_tsv(
        &words,
        &hash(&words),
        &snapshot,
        Some(character.clone()),
        ResearchRanker::Word,
        20,
    )
    .unwrap();
    let mut engine =
        InputEngine::with_language(snapshot, cfg(), lexical, None, InputConfig::default()).unwrap();
    engine
        .configure_experimental_strategy(ExperimentalStrategy::Realtime {
            character,
            rerank: LightweightRerank::Confidence,
        })
        .unwrap();
    let mut host = ResearchLocalInput::new(engine);
    host.bind_target(17, true);
    host.handle(InputEvent::Activate);
    for ch in "ma".chars() {
        host.handle(InputEvent::Key(Key::Char(ch)));
    }
    let selected = host.handle(InputEvent::Key(Key::Space)).commit.unwrap();
    assert_eq!(selected.text, "乙");
    assert!(
        host.acknowledge(18, selected.id, CommitOutcome::Applied)
            .is_none()
    );
    assert!(
        host.acknowledge(17, selected.id, CommitOutcome::Applied)
            .unwrap()
            .error
            .is_none()
    );
    for ch in "na".chars() {
        host.handle(InputEvent::Key(Key::Char(ch)));
    }
    let before = host.engine().frame();
    let request = host.prepare_deep_candidates().unwrap();
    let plan = WordResearchPolicy {
        order: LanguageOrder::Conditional,
        selective_frontier: true,
    };
    let result = request
        .compute_with_words(&Cancellation::default(), &model, plan)
        .unwrap();
    let trace = result.word_ranking().unwrap();
    assert!(trace.previous_observed && trace.scored >= 1);
    assert!(trace.anchor.unwrap().prior_context_observed);
    assert_eq!(host.engine().frame(), before);
    host.invalidate();
    assert!(
        host.publish_deep_candidates(before.revision, &result)
            .is_err()
    );
    host.bind_target(19, true);
    assert!(
        host.engine()
            .validate_deep_candidates(before.revision, &result)
            .is_err()
    );
    for ch in "na".chars() {
        host.handle(InputEvent::Key(Key::Char(ch)));
    }
    let request = host.prepare_deep_candidates().unwrap();
    let result = request
        .compute_with_words(&Cancellation::default(), &model, plan)
        .unwrap();
    assert!(!result.word_ranking().unwrap().previous_observed);
    let before = host.engine().frame();
    let published = host
        .publish_deep_candidates(before.revision, &result)
        .unwrap();
    let selected = host
        .select_candidate(published.revision, &published.candidates[0].id)
        .commit
        .unwrap();
    assert!(host.engine().pending_selection().is_none());
    assert!(
        host.acknowledge(19, selected.id, CommitOutcome::Unknown)
            .is_none()
    );
    assert!(host.prepare_deep_candidates().is_err());
    assert!(
        host.acknowledge(19, selected.id, CommitOutcome::NotApplied)
            .is_some()
    );
    assert!(
        host.acknowledge(19, selected.id, CommitOutcome::Applied)
            .is_none()
    );
}
