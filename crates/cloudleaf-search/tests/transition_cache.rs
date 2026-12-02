use cloudleaf_pinyin::{CorrectionConfig, PinyinScheme, SchemeConfig};
use cloudleaf_search::{Config, Lattice, Lexicon, TransitionCache, search_graph};
use cloudleaf_search::{IntersectionCache, IntersectionMode, Method, Ranker};

fn lexicon(text: &str) -> Lexicon {
    Lexicon::from_tsv(&format!(
        "# cloudleaf-dictionary-v1\nid\tpinyin\ttext\tfrequency\tannotation\tsource\na\tni\t{text}\t1\t\tfixture\nb\thao\t好\t1\t\tfixture\nc\tni hao\t你好\t1\t\tfixture\n"
    )).unwrap()
}

#[test]
fn memoized_transitions_preserve_complete_search_and_reset_identity() {
    let lex = lexicon("你");
    let other = lexicon("泥");
    let config = Config::default();
    let scheme = SchemeConfig {
        scheme: PinyinScheme::AbbreviatedPinyin,
        ..SchemeConfig::default()
    };
    let mut cache = TransitionCache::default();
    for raw in ["n", "nh", "nhi", "nh", "n", "nihao", "niha", "nihao"] {
        let cached =
            Lattice::build_with_scheme_cached(&lex, raw, &config, &scheme, &mut cache).unwrap();
        let cold = Lattice::build_with_scheme(&lex, raw, &config, &scheme).unwrap();
        assert_eq!(cached.edges(), cold.edges());
        assert_eq!(cached.scheme_statistics(), cold.scheme_statistics());
        for index in 0..cached.edges().len() {
            assert_eq!(cached.interpretation(index), cold.interpretation(index));
        }
        assert_eq!(
            search_graph(&lex, &cached, &config, None, None).unwrap(),
            search_graph(&lex, &cold, &config, None, None).unwrap()
        );
    }
    assert!(cache.statistics().hits > 0);
    assert!(cache.statistics().misses > 0);
    assert!(cache.estimated_bytes() <= TransitionCache::capacity_bytes());
    let cached =
        Lattice::build_with_scheme_cached(&other, "nh", &config, &scheme, &mut cache).unwrap();
    let cold = Lattice::build_with_scheme(&other, "nh", &config, &scheme).unwrap();
    assert_eq!(
        search_graph(&other, &cached, &config, None, None).unwrap(),
        search_graph(&other, &cold, &config, None, None).unwrap()
    );
    assert_eq!(cache.statistics().invalidations, 1);
}

#[test]
fn default_full_path_never_allocates_cache() {
    let lex = lexicon("你");
    let mut cache = TransitionCache::default();
    let graph = Lattice::build_with_scheme_cached(
        &lex,
        "nihao",
        &Config::default(),
        &SchemeConfig::default(),
        &mut cache,
    )
    .unwrap();
    assert!(!graph.edges().is_empty());
    assert_eq!(cache.statistics().lookups, 0);
    assert_eq!(cache.statistics().resident_entries, 0);
    assert!(cache.estimated_bytes() < 1024);
}

#[test]
fn suffix_intersection_replays_proposals_through_current_admission_and_work_limits() {
    let scheme = SchemeConfig {
        scheme: PinyinScheme::AbbreviatedPinyin,
        ..SchemeConfig::default()
    };
    let lex = lexicon("你");
    let other = lexicon("尼");
    for mode in [IntersectionMode::Transitions, IntersectionMode::Incremental] {
        let mut cache = IntersectionCache::try_new(mode).unwrap();
        for (limit, work) in [(16_384, 200_000), (4, 200_000), (4, 3_500), (4, 38)] {
            let cfg = Config {
                max_edges: limit,
                max_expansions: work,
                method: Method::PositionDag,
                ranker: Ranker::Weighted,
                ..Config::default()
            };
            for raw in [
                "nihaonihaon",
                "nihaonihaoni",
                "nihaonihaon",
                "nihaonihaoni",
                "nihaonihaonih",
                "nihaonihaoniha",
                "nihaonihaonihao",
                "nihaonihaoniao",
                "nihaonihao'niao",
                "nihaonihao'ni",
                "nihaonihaoniaoo",
            ] {
                let cold = Lattice::build_with_scheme(&lex, raw, &cfg, &scheme).unwrap();
                let hot = Lattice::build_with_scheme_intersection_profiled(
                    &lex, raw, &cfg, &scheme, &mut cache,
                )
                .unwrap();
                assert_same(&lex, &cfg, &cold, &hot);
                let d = hot.scheme_graph_diagnostics().unwrap();
                assert_eq!(
                    hot.scheme_statistics().unwrap().intersection_states,
                    d.state_pops + d.arc_attempts + d.replayed_work
                );
            }
        }
        assert!(cache.statistics().physical.negative_hits > 0);
        assert!(
            cache.statistics().transitions.lookups > cache.statistics().physical.trie_byte_probes
        );
        if mode == IntersectionMode::Incremental {
            assert!(cache.statistics().replayed_starts > 0);
            assert!(cache.statistics().replayed_work > 0);
            assert!(cache.statistics().replayed_proposals > 0);
        } else {
            assert_eq!(cache.statistics().replayed_starts, 0);
        }
        assert!(cache.statistics().retained_bytes <= IntersectionCache::capacity_bytes());
        let previous = cache.statistics().transitions.invalidations;
        let cfg = Config::default();
        let cold = Lattice::build_with_scheme(&other, "nihaonihaoni", &cfg, &scheme).unwrap();
        let hot = Lattice::build_with_scheme_intersection(
            &other,
            "nihaonihaoni",
            &cfg,
            &scheme,
            &mut cache,
            None,
        )
        .unwrap();
        assert_same(&other, &cfg, &cold, &hot);
        assert_eq!(cache.statistics().transitions.invalidations, previous + 1);
        cache.clear();
        assert_eq!(cache.statistics().transitions.resident_entries, 0);
        assert!(cache.statistics().retained_bytes < 8 * 1024);
    }
}

#[test]
fn correction_falls_back_before_reusing_intersection_coverage() {
    let lex = lexicon("你");
    let scheme = SchemeConfig {
        scheme: PinyinScheme::AbbreviatedPinyin,
        correction: Some(CorrectionConfig::default()),
        ..SchemeConfig::default()
    };
    let config = Config::default();
    let mut cache = IntersectionCache::try_new(IntersectionMode::Incremental).unwrap();
    for raw in ["nihaonihaon", "nihaonihaoni", "nihaonihaon"] {
        let cold = Lattice::build_with_scheme(&lex, raw, &config, &scheme).unwrap();
        let hot =
            Lattice::build_with_scheme_intersection(&lex, raw, &config, &scheme, &mut cache, None)
                .unwrap();
        assert_same(&lex, &config, &cold, &hot);
    }
    assert_eq!(cache.statistics().replayed_starts, 0);
    assert!(cache.statistics().transitions.hits > 0);
}

fn assert_same(lex: &Lexicon, cfg: &Config, cold: &Lattice<'_>, hot: &Lattice<'_>) {
    assert_eq!(cold.edges(), hot.edges());
    assert_eq!(cold.budget(), hot.budget());
    assert_eq!(cold.scheme_statistics(), hot.scheme_statistics());
    for index in 0..cold.edges().len() {
        assert_eq!(cold.interpretation(index), hot.interpretation(index));
    }
    assert_eq!(
        search_graph(lex, cold, cfg, None, None).unwrap(),
        search_graph(lex, hot, cfg, None, None).unwrap(),
    );
}
