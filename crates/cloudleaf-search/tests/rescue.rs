use cloudleaf_pinyin::{
    ChangeKind, CorrectionConfig, FuzzyDirection, FuzzyPair, FuzzyRule, InterpretationBudget,
    SchemeConfig, interpret, interpret_with_transposition_rescue,
};
use cloudleaf_search::rescue::{RescueOptions, RescueOrigin, RescueState, search_rescue};
use cloudleaf_search::{Budget, Config, Lattice, Lexicon, search_graph};

fn dictionary(entries: &[(&str, &str)]) -> Lexicon {
    let mut tsv = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n".to_owned();
    for (index, (pinyin, text)) in entries.iter().enumerate() {
        tsv.push_str(&format!(
            "id{index}\t{pinyin}\t{text}\t\tunknown\t\tfixture\t{index}\tMIT\n"
        ));
    }
    Lexicon::from_tsv(&tsv).unwrap()
}

#[test]
fn transpose_rescue_keeps_exact_split_and_returns_traced_whole_reading() {
    let pairs = [("paio", "票"), ("paiohao", "票号")];
    let lexicon = dictionary(&[
        ("piao", "票"),
        ("pai", "派"),
        ("o", "哦"),
        ("hao", "号"),
        ("piao hao", "票号"),
    ]);
    let config = Config::default();
    let scheme = SchemeConfig {
        correction: Some(CorrectionConfig::default()),
        ..SchemeConfig::default()
    };
    for (raw, expected) in pairs {
        let baseline_graph = Lattice::build_with_scheme(&lexicon, raw, &config, &scheme).unwrap();
        let baseline = search_graph(&lexicon, &baseline_graph, &config, None, None).unwrap();
        let off = search_rescue(
            &lexicon,
            raw,
            &config,
            &scheme,
            None,
            RescueOptions::default(),
        )
        .unwrap();
        assert_eq!(off.ordinary, baseline);
        assert_eq!(off.state, RescueState::NotRequested);
        assert!(off.supplemental.is_empty());

        let enabled = search_rescue(
            &lexicon,
            raw,
            &config,
            &scheme,
            None,
            RescueOptions {
                transpose: true,
                fuzzy: false,
            },
        )
        .unwrap();
        assert_eq!(enabled.state, RescueState::Complete);
        assert_eq!(enabled.ordinary, baseline);
        assert_eq!(enabled.ordinary.raw_fallback, raw);
        assert!(!enabled.ordinary.candidates.is_empty());
        assert_eq!(
            enabled.preview().next().unwrap(),
            enabled.ordinary.candidates[0].text
        );
        let recovered = enabled
            .supplemental
            .iter()
            .find(|entry| entry.text == expected)
            .unwrap();
        assert_eq!(recovered.origin, RescueOrigin::Transposition);
        assert_eq!(recovered.interpretation.cost.edits, 1);
        assert_eq!(recovered.interpretation.cost.fuzzy, 0);
        let changes: Vec<_> = recovered
            .interpretation
            .arcs
            .iter()
            .flat_map(|edge| &edge.changes)
            .collect();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ChangeKind::Transpose);
        assert_eq!(changes[0].raw_end - changes[0].raw_start, 2);
    }
}

#[test]
fn all_fuzzy_pairs_use_configured_direction_and_preserve_exact_first_choice() {
    let readings = [
        (FuzzyPair::ZhZ, "zhang", "zang"),
        (FuzzyPair::ChC, "chang", "cang"),
        (FuzzyPair::ShS, "shang", "sang"),
        (FuzzyPair::NL, "na", "la"),
        (FuzzyPair::InIng, "lin", "ling"),
        (FuzzyPair::EnEng, "ben", "beng"),
        (FuzzyPair::AnAng, "lan", "lang"),
    ];
    let config = Config {
        output_k: 2,
        ..Config::default()
    };
    for (pair, from, to) in readings {
        let lexicon = dictionary(&[(from, "甲"), (from, "乙"), (to, "丙"), (to, "丁")]);
        for (raw, text) in [(from, "丙"), (to, "甲")] {
            for direction in [
                FuzzyDirection::Forward,
                FuzzyDirection::Reverse,
                FuzzyDirection::Both,
            ] {
                let scheme = SchemeConfig {
                    fuzzy: vec![FuzzyRule { pair, direction }],
                    ..SchemeConfig::default()
                };
                let control = search_rescue(
                    &lexicon,
                    raw,
                    &config,
                    &scheme,
                    None,
                    RescueOptions::default(),
                )
                .unwrap();
                let with_rescue = search_rescue(
                    &lexicon,
                    raw,
                    &config,
                    &scheme,
                    None,
                    RescueOptions {
                        fuzzy: true,
                        transpose: false,
                    },
                )
                .unwrap();
                assert_eq!(with_rescue.state, RescueState::Complete);
                assert_eq!(control.ordinary, with_rescue.ordinary);
                assert_eq!(control.preview().next(), with_rescue.preview().next());
                let allowed = direction == FuzzyDirection::Both
                    || direction == FuzzyDirection::Forward && raw == from
                    || direction == FuzzyDirection::Reverse && raw == to;
                assert_eq!(
                    with_rescue.supplemental.iter().any(|row| row.text == text
                        && row.origin == RescueOrigin::Fuzzy
                        && row.interpretation.cost.fuzzy == 1
                        && row.interpretation.cost.edits == 0),
                    allowed,
                    "{pair:?}/{direction:?}/{raw}",
                );
            }
        }
    }
}

#[test]
fn transpose_rescue_retains_original_input_and_never_crosses_separator_or_pads_budget() {
    let scheme = SchemeConfig {
        correction: Some(CorrectionConfig::default()),
        ..SchemeConfig::default()
    };
    for input in [
        "paio",
        "PaIo",
        "pai'o",
        "piao",
        "xiangfa",
        "woxiangmingtianzaoshangquzuoche",
    ] {
        let base = interpret(input, &scheme).unwrap();
        let trial = interpret_with_transposition_rescue(input, &scheme).unwrap();
        assert_eq!(trial.raw, input);
        assert!(base.arcs.iter().all(|arc| trial.arcs.contains(arc)));
        let added: Vec<_> = trial
            .arcs
            .iter()
            .filter(|arc| !base.arcs.contains(arc))
            .collect();
        assert!(added.len() <= 128);
        assert!(added.iter().all(|arc| {
            !input[arc.raw_start..arc.raw_end].contains('\'')
                && arc.changes.len() == 1
                && arc.changes[0].kind == ChangeKind::Transpose
                && arc.changes[0].cost == 1
        }));
        if matches!(input, "paio" | "PaIo") {
            assert!(added.iter().any(|arc| arc.syllable == "piao"));
        }
    }
    let base = interpret("paio", &scheme).unwrap();
    let mut capped = scheme.clone();
    capped.limits.max_work = base.work;
    let lexicon = dictionary(&[("pai", "派"), ("piao", "票"), ("o", "哦")]);
    let options = RescueOptions {
        transpose: true,
        fuzzy: false,
    };
    let report =
        search_rescue(&lexicon, "paio", &Config::default(), &capped, None, options).unwrap();
    assert_eq!(
        report.state,
        RescueState::ExperimentalGraphBudget(Budget::Interpretation)
    );
    assert_eq!(report.ordinary.candidates[0].text, "派哦");
    assert!(report.supplemental.is_empty());
    assert_eq!(
        interpret_with_transposition_rescue("paio", &capped)
            .unwrap()
            .budget,
        Some(InterpretationBudget::Work)
    );

    let long = format!("paio{}", "hao".repeat(10));
    assert!(long.len() > 32);
    assert_eq!(
        interpret(&long, &scheme).unwrap(),
        interpret_with_transposition_rescue(&long, &scheme).unwrap()
    );
    let disabled = SchemeConfig {
        correction: Some(CorrectionConfig {
            transpose: false,
            ..CorrectionConfig::default()
        }),
        ..SchemeConfig::default()
    };
    assert_eq!(
        interpret("paio", &disabled).unwrap(),
        interpret_with_transposition_rescue("paio", &disabled).unwrap()
    );
}

#[test]
fn coexisting_fuzzy_rules_offer_single_change_only_and_keep_preview_bounded() {
    let scheme = SchemeConfig {
        fuzzy: vec![
            FuzzyRule {
                pair: FuzzyPair::ZhZ,
                direction: FuzzyDirection::Both,
            },
            FuzzyRule {
                pair: FuzzyPair::AnAng,
                direction: FuzzyDirection::Both,
            },
        ],
        ..SchemeConfig::default()
    };
    let lexicon = dictionary(&[
        ("zhan", "占"),
        ("zhan", "站"),
        ("zhan", "展"),
        ("zan", "赞"),
        ("zhang", "张"),
        ("zang", "脏"),
    ]);
    let config = Config {
        output_k: 3,
        ..Config::default()
    };
    let report = search_rescue(
        &lexicon,
        "zhan",
        &config,
        &scheme,
        None,
        RescueOptions {
            transpose: false,
            fuzzy: true,
        },
    )
    .unwrap();
    assert_eq!(report.state, RescueState::Complete);
    assert_eq!(report.ordinary.candidates.len(), 3);
    assert_eq!(report.preview().count(), 3);
    assert_eq!(
        report.preview().next(),
        Some(report.ordinary.candidates[0].text.as_str())
    );
    assert!(
        report
            .supplemental
            .iter()
            .all(|row| row.interpretation.cost.fuzzy == 1)
    );
    assert!(report.supplemental.iter().any(|row| row.text == "赞"));
    assert!(report.supplemental.iter().any(|row| row.text == "张"));
    assert!(!report.supplemental.iter().any(|row| row.text == "脏"));
}
