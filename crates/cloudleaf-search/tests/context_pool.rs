use cloudleaf_pinyin::SchemeConfig;
use cloudleaf_search::{
    Budget, Cancellation, Config, ErrorKind, LanguageModelSnapshot, Lattice, Lexicon, Method,
    Ranker, research_character_pool, research_fused_pool, search_graph,
};

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn lexicon() -> Lexicon {
    Lexicon::from_tsv(
        "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n\
         a\tma\t甲\t\tunknown\t\tfixture\ta\tMIT\n\
         b\tma\t乙\t\tunknown\t\tfixture\tb\tMIT\n\
         c\tna\t丁\t\tunknown\t\tfixture\tc\tMIT\n\
         d\tma ma\t甲乙\t\tunknown\t\tfixture\td\tMIT\n",
    ).unwrap()
}

fn characters(lex: &Lexicon) -> LanguageModelSnapshot {
    let header = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{SHA}\nsource_sha256\t{SHA}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n"
    );
    let mut sequences = vec![vec!["丁".into(), "乙".into(), "甲".into()]; 20];
    sequences.extend(vec![vec!["甲".into(), "甲".into(), "乙".into()]; 30]);
    LanguageModelSnapshot::train(&header, lex, SHA, &sequences).unwrap()
}

fn lexical(lex: &Lexicon) -> LanguageModelSnapshot {
    let text = format!(
        "# cloudleaf-language-v1\nlexicon_sha256\t{SHA}\nsource_sha256\t{SHA}\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tstable-entry-ids\nusage\tmechanical\nkind\tlexical\ntraining_split\ttrain\nprevious\tnext\tcount\n\
         <lexical>\ta\t10\n<lexical>\tb\t4\n"
    );
    LanguageModelSnapshot::from_tsv(&text, lex, SHA).unwrap()
}

#[test]
fn narrow_dag_matches_independent_reference_with_same_text_merges() {
    let lex = lexicon();
    let model = characters(&lex);
    let mut merges = 0;
    for k in [1, 2, 5] {
        for input in [
            "ma", "mama", "mamana", "mamamana", "manamama", "ma'na", "qz",
        ] {
            let cfg = Config {
                output_k: k,
                ranker: Ranker::CharacterBigram,
                method: Method::Reference,
                ..Config::default()
            };
            for graph in [
                Lattice::build(&lex, input, &cfg).unwrap(),
                Lattice::build_with_scheme(&lex, input, &cfg, &SchemeConfig::default()).unwrap(),
            ] {
                let expected = search_graph(&lex, &graph, &cfg, Some(model.model()), None).unwrap();
                let got = research_character_pool(
                    &graph,
                    &cfg,
                    model.model(),
                    None,
                    &Cancellation::default(),
                )
                .unwrap();
                assert!(expected.guaranteed && got.complete_for_score, "{input}");
                assert_eq!(got.candidates, expected.candidates, "{input} k={k}");
                assert_eq!(got.raw_fallback, input);
                merges += got.prefix_merges;
            }
        }
    }
    assert!(merges > 0);
}

#[test]
fn previous_character_changes_start_term_while_fusion_keeps_normal_first() {
    let lex = lexicon();
    let character = characters(&lex);
    let lexical = lexical(&lex);
    let cfg = Config::default();
    let graph = Lattice::build_with_scheme(&lex, "ma", &cfg, &SchemeConfig::default()).unwrap();
    let cancel = Cancellation::default();
    let started = research_character_pool(&graph, &cfg, character.model(), None, &cancel).unwrap();
    let preceded =
        research_character_pool(&graph, &cfg, character.model(), Some('丁'), &cancel).unwrap();
    assert_eq!(started.candidates[0].text, "甲");
    assert_eq!(preceded.candidates[0].text, "乙");
    let ordered = research_fused_pool(
        &graph,
        &cfg,
        character.model(),
        lexical.model(),
        Some('丁'),
        &cancel,
    )
    .unwrap();
    let titles: Vec<_> = ordered
        .display
        .iter()
        .map(|row| ordered.candidate(*row).unwrap().text.as_str())
        .collect();
    assert_eq!(titles, ["甲", "乙"]);
    assert_eq!(ordered.display[0].character_rank, Some(2));
    assert_eq!(ordered.display[1].lexical_rank, Some(2));
    assert_eq!(ordered.union_size, 2);
    assert!(
        ordered.lexical.statistics.expansions + ordered.character.work.expansions
            <= cfg.max_expansions
    );
    assert!(
        ordered.lexical.candidates.len() + ordered.character.work.resident_high_water
            <= cfg.max_resident_paths
    );
}

#[test]
fn exhausted_search_keeps_completed_valid_paths_without_claiming_completeness() {
    let lex = lexicon();
    let model = characters(&lex);
    let cfg = Config {
        max_expansions: 2,
        ..Config::default()
    };
    let graph = Lattice::build_with_scheme(&lex, "ma", &cfg, &SchemeConfig::default()).unwrap();
    let result =
        research_character_pool(&graph, &cfg, model.model(), None, &Cancellation::default())
            .unwrap();
    assert_eq!(result.work.budget, Some(Budget::Expansions));
    assert_eq!(result.work.expansions, 2);
    assert!(!result.complete_for_score);
    assert_eq!(result.raw_fallback, "ma");
    assert_eq!(result.candidates.len(), 1);
    let narrow = Config {
        beam_width: 1,
        ..Config::default()
    };
    let graph =
        Lattice::build_with_scheme(&lex, "mama", &narrow, &SchemeConfig::default()).unwrap();
    let limited = research_character_pool(
        &graph,
        &narrow,
        model.model(),
        None,
        &Cancellation::default(),
    )
    .unwrap();
    assert!(limited.work.beam_pruned > 0);
    assert!(!limited.complete_for_score);
    assert!(
        limited
            .candidates
            .iter()
            .all(|path| path.text.chars().count() == 2)
    );
}

#[test]
fn cancellation_and_mismatched_model_are_rejected() {
    let lex = lexicon();
    let another_lex = lexicon();
    let model = characters(&lex);
    let cfg = Config::default();
    let graph = Lattice::build(&another_lex, "ma", &cfg).unwrap();
    let cancel = Cancellation::default();
    assert_eq!(
        research_character_pool(&graph, &cfg, model.model(), None, &cancel)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidModel
    );
    cancel.cancel();
    assert_eq!(
        research_character_pool(&graph, &cfg, model.model(), None, &cancel)
            .unwrap_err()
            .kind,
        ErrorKind::Cancelled
    );
}

#[test]
fn shared_augmentation_respects_same_width_reference_and_budget() {
    use cloudleaf_search::augmentation::{
        AugmentationMode, CandidateSource, LaneStatus, augment_candidates,
    };

    let lex = lexicon();
    let model = characters(&lex);
    let lexical = lexical(&lex);
    let scheme = SchemeConfig::default();
    let cancel = Cancellation::default();
    let mut skipped = 0;
    for input in [
        "ma",
        "mama",
        "mamana",
        "mamamamama",
        "manamama",
        "ma'na",
        "qz",
    ] {
        for width in [2, 64] {
            let cfg = Config {
                method: Method::PositionDag,
                ranker: Ranker::Lexical,
                beam_width: width,
                ..Config::default()
            };
            let graph = Lattice::build_with_scheme(&lex, input, &cfg, &scheme).unwrap();
            let normal = search_graph(&lex, &graph, &cfg, Some(lexical.model()), None).unwrap();
            let expected = research_character_pool(
                &graph,
                &Config {
                    output_k: cfg.context_pool,
                    ..cfg.clone()
                },
                model.model(),
                None,
                &cancel,
            )
            .unwrap();
            let display = augment_candidates(
                &graph,
                &normal,
                &cfg,
                &scheme,
                Some(lexical.model()),
                Some(model.model()),
                AugmentationMode::Context,
                &cancel,
            );
            assert!(display.work.graph_edges <= cfg.max_edges);
            assert!(display.work.expansions <= cfg.max_expansions);
            assert!(display.work.resident_high_water <= cfg.max_resident_paths);
            skipped += display.width_cutoff_rejections;
            if let (Some(first), Some(ordinary)) =
                (display.candidates.first(), normal.candidates.first())
            {
                assert_eq!(first.candidate.text, ordinary.text);
            }
            for candidate in &display.candidates {
                if candidate.sources.contains(&CandidateSource::Character) {
                    assert!(
                        expected
                            .candidates
                            .iter()
                            .any(|path| path.text == candidate.candidate.text)
                    );
                }
                if candidate.source == CandidateSource::Character {
                    let reference = expected
                        .candidates
                        .iter()
                        .find(|row| row.text == candidate.candidate.text)
                        .unwrap();
                    assert_eq!(candidate.candidate, *reference);
                }
            }
            if display.width_cutoff_rejections > 0 {
                assert_eq!(display.context, LaneStatus::Approximate);
            }
        }
    }
    assert!(skipped > 0);
    let cfg = Config {
        method: Method::PositionDag,
        ranker: Ranker::Lexical,
        max_expansions: 50,
        ..Config::default()
    };
    let graph = Lattice::build_with_scheme(&lex, "ma", &cfg, &scheme).unwrap();
    let normal = search_graph(&lex, &graph, &cfg, Some(lexical.model()), None).unwrap();
    let exhausted = augment_candidates(
        &graph,
        &normal,
        &cfg,
        &scheme,
        Some(lexical.model()),
        Some(model.model()),
        AugmentationMode::Combined,
        &cancel,
    );
    assert!(exhausted.candidates.is_empty());
    assert_eq!(
        exhausted.context,
        LaneStatus::BudgetExhausted(Budget::Expansions)
    );
    assert!(exhausted.work.expansions <= cfg.max_expansions);
    cancel.cancel();
    let cancelled = augment_candidates(
        &graph,
        &normal,
        &cfg,
        &scheme,
        Some(lexical.model()),
        Some(model.model()),
        AugmentationMode::Context,
        &cancel,
    );
    assert_eq!(cancelled.context, LaneStatus::Cancelled);
    assert!(cancelled.candidates.is_empty());
}

#[test]
fn retained_lattice_moves_with_its_dictionary_and_preserves_interpreted_edges() {
    let lex = lexicon();
    let cfg = Config::default();
    let scheme = SchemeConfig {
        scheme: cloudleaf_pinyin::PinyinScheme::AbbreviatedPinyin,
        ..SchemeConfig::default()
    };
    let original = Lattice::build_with_scheme(&lex, "mm", &cfg, &scheme).unwrap();
    let original_bytes = original.clone().detach().estimated_bytes();
    let expected = search_graph(&lex, &original, &cfg, None, None).unwrap();
    assert!(!expected.candidates.is_empty());
    for index in 0..original.edges().len() {
        assert!(original.interpretation(index).is_some());
    }
    let frozen = original.clone().detach();
    assert!(frozen.estimated_bytes() > original_bytes);
    let another_dictionary = lexicon();
    assert_eq!(
        original
            .clone()
            .detach()
            .attach(&another_dictionary)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidLexicon
    );
    let attached = frozen.attach(&lex).unwrap();
    assert_eq!(original.raw(), attached.raw());
    assert_eq!(original.scheme_version(), attached.scheme_version());
    assert_eq!(original.edges(), attached.edges());
    assert_eq!(
        expected,
        search_graph(&lex, &attached, &cfg, None, None).unwrap()
    );
    for index in 0..original.edges().len() {
        assert_eq!(
            original.interpretation(index),
            attached.interpretation(index)
        );
    }
}

#[test]
fn timed_and_uninstrumented_augmentation_preserve_paths_across_transition_reuse() {
    use cloudleaf_search::augmentation::{
        AugmentationMode, augment_candidates, augment_candidates_realtime, profile_augmentation,
    };
    use cloudleaf_search::{Phase, SearchOperation};
    let lex = lexicon();
    let character = characters(&lex);
    let lexical = lexical(&lex);
    let scheme = SchemeConfig::default();
    let cancel = Cancellation::default();
    let mut avoided = 0;
    for (max_expansions, width) in [(120_000, 64), (1_000, 3), (120_000, 1), (4, 1)] {
        let cfg = Config {
            max_expansions,
            beam_width: width,
            method: Method::PositionDag,
            ranker: Ranker::Lexical,
            ..Config::default()
        };
        for input in ["mama", "mamana", "mamananamama", "ma'na"] {
            let graph = Lattice::build_with_scheme(&lex, input, &cfg, &scheme).unwrap();
            let ordinary = search_graph(&lex, &graph, &cfg, Some(lexical.model()), None).unwrap();
            let query = |reused| {
                profile_augmentation(
                    &graph,
                    &ordinary,
                    &cfg,
                    &scheme,
                    Some(lexical.model()),
                    Some(character.model()),
                    AugmentationMode::Context,
                    &cancel,
                    reused,
                )
            };
            let (before, base) = query(false);
            let (after, reuse) = query(true);
            for f in [augment_candidates, augment_candidates_realtime] {
                let plain = f(
                    &graph,
                    &ordinary,
                    &cfg,
                    &scheme,
                    Some(lexical.model()),
                    Some(character.model()),
                    AugmentationMode::Context,
                    &cancel,
                );
                assert_eq!(after, plain, "{input}");
            }
            assert_eq!(before, after, "{input}");
            let hits = reuse.context.operation(SearchOperation::CharacterMemoHits);
            let before_lookups = base
                .context
                .operation(SearchOperation::CharacterModelLookups);
            assert_eq!(
                before_lookups,
                reuse
                    .context
                    .operation(SearchOperation::CharacterModelLookups)
                    + hits
            );
            assert_eq!(
                base.context.operation(SearchOperation::RankComparisons),
                reuse.context.operation(SearchOperation::RankComparisons)
            );
            assert_eq!(
                base.context.operation(SearchOperation::ConstructedPaths),
                reuse.context.operation(SearchOperation::ConstructedPaths)
            );
            if before_lookups > 0 {
                assert!(reuse.context.phase(Phase::CharacterTraversal).is_some());
                assert!(reuse.context.phase(Phase::CharacterScoring).is_some());
                assert!(reuse.context.phase(Phase::PathMaterialize).is_some());
            }
            avoided += hits;
        }
    }
    assert!(avoided > 0);
}

#[test]
fn lightweight_rerank_only_reorders_original_paths_and_obeys_preference() {
    use cloudleaf_search::augmentation::{LightweightRerank, rerank_ordinary};
    let lex = lexicon();
    let character = characters(&lex);
    let lexical = lexical(&lex);
    let cfg = Config {
        output_k: 10,
        ranker: Ranker::Lexical,
        method: Method::PositionDag,
        ..Config::default()
    };
    let graph = Lattice::build(&lex, "mamama", &cfg).unwrap();
    let mut ordinary = search_graph(&lex, &graph, &cfg, Some(lexical.model()), None)
        .unwrap()
        .candidates;
    let confidence = rerank_ordinary(&ordinary, character.model(), LightweightRerank::Confidence);
    assert_eq!(confidence.order, (0..ordinary.len()).collect::<Vec<_>>());
    assert!(!confidence.promoted);
    ordinary[0].features.user_preference_units = u32::MAX;
    let ranked = rerank_ordinary(&ordinary, character.model(), LightweightRerank::Character);
    assert_eq!(ranked.order[0], 0);
    assert_eq!(ranked.scored, ordinary.len());
    let mut check = ranked.order;
    check.sort_unstable();
    assert_eq!(check, (0..ordinary.len()).collect::<Vec<_>>());
}
