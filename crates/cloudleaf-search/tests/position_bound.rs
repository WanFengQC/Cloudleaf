use cloudleaf_search::{Config, Lattice, Lexicon, Method, Ranker, search_graph};

#[test]
fn position_bound_matches_reference_on_small_graph_subsets() {
    const HEADER: &str = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n";
    let variants = [
        "a\tni\t你\t7\tmanual\t\tfixture\ta\tMIT\n",
        "b\tni\t尼\t\tunknown\t\tfixture\tb\tMIT\n",
        "c\thao\t好\t15\tmanual\t\tfixture\tc\tMIT\n",
        "d\thao\t号\t15\tmanual\t\tfixture\td\tMIT\n",
        "e\tni hao\t你好\t31\tmanual\t\tfixture\te\tMIT\n",
        "f\tni hao\t尼号\t\tunknown\t\tfixture\tf\tMIT\n",
    ];
    for dictionary_bits in 1..1usize << variants.len() {
        let mut tsv = HEADER.to_owned();
        for (index, line) in variants.iter().enumerate() {
            if dictionary_bits & (1 << index) != 0 {
                tsv.push_str(line);
            }
        }
        let lexicon = Lexicon::from_tsv(&tsv).unwrap();
        for syllables in 1..=3 {
            for keys in 0..1usize << syllables {
                let input: String = (0..syllables)
                    .map(|index| {
                        if keys & (1 << index) == 0 {
                            "ni"
                        } else {
                            "hao"
                        }
                    })
                    .collect();
                for ranker in [Ranker::Structural, Ranker::Weighted] {
                    for output_k in [1, 3] {
                        let config = Config {
                            method: Method::PositionDag,
                            ranker,
                            output_k,
                            ..Config::default()
                        };
                        let graph = Lattice::build(&lexicon, &input, &config).unwrap();
                        let actual = search_graph(&lexicon, &graph, &config, None, None).unwrap();
                        let reference = search_graph(
                            &lexicon,
                            &graph,
                            &Config {
                                method: Method::Reference,
                                ..config
                            },
                            None,
                            None,
                        )
                        .unwrap();
                        assert!(actual.guaranteed && reference.guaranteed);
                        assert_eq!(
                            actual.candidates, reference.candidates,
                            "{dictionary_bits:b}/{input}/{ranker:?}/{output_k}"
                        );
                        assert_eq!(actual.raw_fallback, reference.raw_fallback);
                    }
                }
            }
        }
    }
}
