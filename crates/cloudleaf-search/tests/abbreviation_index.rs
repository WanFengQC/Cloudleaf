use cloudleaf_pinyin::{PinyinScheme, SchemeConfig};
use cloudleaf_search::{Config, Lexicon, Method, Ranker, profile_scheme_query};

const HEADER: &str = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n";

#[test]
fn prepared_index_preserves_every_edge_and_candidate_with_layered_readings() {
    let groups = [
        ("ni", "你"),
        ("hao", "好"),
        ("ni hao", "你好"),
        ("ni hai", "尼海"),
        ("zhong guo", "中国"),
        ("zong guo", "总果"),
        ("xing", "行"),
        ("hang", "行"),
    ];
    let mut text = HEADER.to_owned();
    for (id, (pinyin, hanzi)) in groups.iter().enumerate() {
        text.push_str(&format!(
            "r{id}\t{pinyin}\t{hanzi}\t\tunknown\t\tbase\tr{id}\tMIT\n"
        ));
    }
    let plain = Lexicon::from_tsv(&text).unwrap();
    let mut prepared = plain.clone();
    prepared.prepare_abbreviation_index(64 * 1024 * 1024);
    let user = format!(
        "{HEADER}user:u0\tni hua\t你画\t\tunknown\t\tuser\tuser:u0\tLicenseRef-User-Private\n"
    );
    let base_layer = plain.with_user_layer(&user, &Default::default()).unwrap();
    let indexed_layer = prepared
        .with_user_layer(&user, &Default::default())
        .unwrap();
    let scheme = SchemeConfig {
        scheme: PinyinScheme::AbbreviatedPinyin,
        ..SchemeConfig::default()
    };
    let mut cases = ["nh", "nihao", "ni'h", "nhua", "zhg", "h", "x", "zgnh"]
        .map(String::from)
        .to_vec();
    for seed in 0..32_u64 {
        let mut x = seed + 123;
        let mut token = String::new();
        for _ in 0..=seed % 8 {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            token.push(char::from(b"nhzxgao"[(x >> 32) as usize % 7]));
        }
        cases.push(token);
    }
    let mut indexed_probes = 0;
    for (baseline, candidate) in [(&plain, &prepared), (&base_layer, &indexed_layer)] {
        for input in &cases {
            for max_edges in [1, 16_384] {
                let config = Config {
                    max_edges,
                    method: Method::PositionDag,
                    ranker: Ranker::Weighted,
                    ..Config::default()
                };
                let (base, _, _) = profile_scheme_query(baseline, input, &config, &scheme, None);
                let (next, _, _) = profile_scheme_query(candidate, input, &config, &scheme, None);
                let (old_graph, old) = base.unwrap();
                let (new_graph, new) = next.unwrap();
                assert_eq!(old_graph.edges(), new_graph.edges(), "{input}");
                for edge in 0..old_graph.edges().len() {
                    assert_eq!(
                        old_graph.interpretation(edge),
                        new_graph.interpretation(edge),
                        "{input}"
                    );
                }
                assert_eq!(old, new, "{input}");
                let stats = new_graph.scheme_graph_diagnostics().unwrap();
                indexed_probes += stats.indexed_arc_probes;
                if input.contains('\'') {
                    assert_eq!(stats.indexed_arc_probes, 0);
                }
            }
        }
    }
    assert!(indexed_probes > 0);
}
