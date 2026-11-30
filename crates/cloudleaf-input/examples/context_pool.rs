//! 显式离线研究探针，仅读取固定研发输入。
use cloudleaf_input::{
    CorrectionConfig, DoublePinyinLayout, FuzzyDirection, FuzzyPair, FuzzyRule, PinyinScheme,
    SchemeConfig,
};
use cloudleaf_search::{
    Cancellation, CharacterPool, Config, LanguageModelSnapshot, Lattice, Lexicon, Method, Ranker,
    SearchResult, Statistics, WordContextModel, expected_reachability, recall_context,
    research_character_pool, research_fused_pool, search_graph,
};
use ring::digest::{SHA256, digest};
use std::error::Error;
use std::fs;
use std::time::Instant;

type Outcome<T> = Result<T, Box<dyn Error>>;

fn verified(path: &str, expected: &str) -> Outcome<String> {
    let text = fs::read_to_string(path)?;
    let sha: String = digest(&SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if sha != expected {
        return Err("固定研发资源 SHA-256 不匹配".into());
    }
    Ok(text)
}

fn scheme(kind: &str) -> Outcome<SchemeConfig> {
    let mut value = SchemeConfig::default();
    match kind {
        "full" => {}
        "abbreviated" => value.scheme = PinyinScheme::AbbreviatedPinyin,
        "xiaohe" => value.scheme = PinyinScheme::DoublePinyin(DoublePinyinLayout::Xiaohe),
        "fuzzy-nl" => value.fuzzy.push(FuzzyRule {
            pair: FuzzyPair::NL,
            direction: FuzzyDirection::Both,
        }),
        "correction" => value.correction = Some(CorrectionConfig::default()),
        _ => return Err("无效输入方案".into()),
    }
    Ok(value)
}

fn print_result(id: &str, mode: &str, run: &SearchResult, nanos: u128) {
    print_work(
        id,
        mode,
        nanos,
        &run.statistics,
        run.guaranteed,
        run.candidates.len(),
    );
    for (rank, path) in run.candidates.iter().enumerate() {
        println!(
            "CAND\t{id}\t{mode}\t{}\t{}\t{}\t{:?}\t{:?}\t{:?}",
            rank + 1,
            path.text,
            path.score,
            path.entry_ids,
            path.edge_indices,
            path.features
        );
    }
}

fn print_work(id: &str, mode: &str, nanos: u128, stats: &Statistics, complete: bool, n: usize) {
    println!(
        "WORK\t{id}\t{mode}\t{nanos}\t{:?}\t{complete}\t{}\t{}\t{}\t{}\t{n}",
        stats.budget,
        stats.graph_edges,
        stats.expansions,
        stats.resident_high_water,
        stats.beam_pruned,
    );
}

fn print_character(id: &str, mode: &str, result: &CharacterPool, nanos: u128) {
    print_work(
        id,
        mode,
        nanos,
        &result.work,
        result.complete_for_score,
        result.candidates.len(),
    );
    println!(
        "STATE\t{id}\t{mode}\t{}\t{}\t{:?}\t{}",
        result.prefix_merges, result.unreachable_extensions, result.graph_budget, result.waiting
    );
    for (rank, path) in result.candidates.iter().enumerate() {
        println!(
            "CAND\t{id}\t{mode}\t{}\t{}\t{}\t{:?}\t{:?}\t{:?}",
            rank + 1,
            path.text,
            path.score,
            path.entry_ids,
            path.edge_indices,
            path.features
        );
    }
}

fn main() -> Outcome<()> {
    let values: Vec<_> = std::env::args().skip(1).collect();
    let [
        runtime,
        runtime_sha,
        lexical,
        lexical_sha,
        characters,
        character_sha,
        words,
        word_sha,
        fixture,
        fixture_sha,
    ] = values.as_slice()
    else {
        return Err("需要词典、lexical、字符、词语模型和研发夹具的路径和SHA".into());
    };
    let args = verified(fixture, fixture_sha)?;
    let init = Instant::now();
    let dictionary = Lexicon::from_tsv(&verified(runtime, runtime_sha)?)?;
    let char_model = LanguageModelSnapshot::from_tsv(
        &verified(characters, character_sha)?,
        &dictionary,
        runtime_sha,
    )?;
    let lex_model = LanguageModelSnapshot::from_tsv(
        &verified(lexical, lexical_sha)?,
        &dictionary,
        runtime_sha,
    )?;
    let word_model =
        WordContextModel::from_tsv(&verified(words, word_sha)?, &dictionary, runtime_sha)?;
    println!(
        "IDENTITY\t{runtime_sha}\t{lexical_sha}\t{character_sha}\t{word_sha}\t{fixture_sha}\t{}",
        init.elapsed().as_nanos()
    );
    let cancel = Cancellation::default();
    let mut lines = args.lines();
    if lines.next() != Some("id\tgroup\tscheme\traw\ttarget\tprevious") {
        return Err("研发夹具表头未知".into());
    }
    for row in lines {
        let columns: Vec<_> = row.split('\t').collect();
        let [id, group, scheme_id, raw, targets, previous] = columns.as_slice() else {
            return Err("研发夹具行无效".into());
        };
        let start = Instant::now();
        let cfg = Config {
            max_input_bytes: 64,
            max_letters: 64,
            output_k: 10,
            context_pool: 50,
            beam_width: 64,
            ..Config::default()
        };
        let graph = Lattice::build_with_scheme(&dictionary, raw, &cfg, &scheme(scheme_id)?)?;
        let graph_time = start.elapsed().as_nanos();
        let mut previous = previous.chars();
        let prior = previous.next();
        if previous.next().is_some() {
            return Err("研发上下文最多一个字符".into());
        }
        println!(
            "CASE\t{id}\t{group}\t{scheme_id}\t{raw}\t{targets}\t{}\t{graph_time}",
            prior.unwrap_or('-')
        );
        for target in targets.split('|').filter(|value| !value.is_empty()) {
            println!(
                "REACH\t{id}\t{target}\t{:?}",
                expected_reachability(&graph, target, 200_000)
            );
        }

        for (label, k, ranker, method, language) in [
            (
                "lexical10",
                10,
                Ranker::Lexical,
                Method::PositionDag,
                lex_model.model(),
            ),
            (
                "character-exact",
                50,
                Ranker::CharacterBigram,
                Method::ExactDag,
                char_model.model(),
            ),
        ] {
            let probe = Config {
                ranker,
                method,
                output_k: k,
                ..cfg.clone()
            };
            let start = Instant::now();
            let result = search_graph(&dictionary, &graph, &probe, Some(language), None)?;
            print_result(id, label, &result, start.elapsed().as_nanos());
        }

        let research = Config {
            output_k: 50,
            ..cfg.clone()
        };
        let start = Instant::now();
        let old = recall_context(&graph, &research, char_model.model(), &word_model, &cancel)?;
        print_work(
            id,
            "old-context",
            start.elapsed().as_nanos(),
            &old.work,
            old.exhaustive_for_score,
            old.candidates.len(),
        );
        for (rank, item) in old.candidates.iter().enumerate() {
            println!(
                "CAND\t{id}\told-context\t{}\t{}\t{}\t{:?}\t{:?}\t{:?}",
                rank + 1,
                item.path.text,
                item.path.score,
                item.path.entry_ids,
                item.path.edge_indices,
                item.path.features
            );
        }

        let start = Instant::now();
        let pool = research_character_pool(&graph, &research, char_model.model(), prior, &cancel)?;
        print_character(id, "character-distinct", &pool, start.elapsed().as_nanos());
        let start = Instant::now();
        let fused = research_fused_pool(
            &graph,
            &cfg,
            char_model.model(),
            lex_model.model(),
            prior,
            &cancel,
        )?;
        let nanos = start.elapsed().as_nanos();
        println!(
            "FUSION\t{id}\t{nanos}\t{}\t{}\t{}\t{}\t{}\t{}",
            fused.lexical.statistics.expansions,
            fused.character.work.expansions,
            fused.lexical.statistics.resident_high_water,
            fused.character.work.resident_high_water,
            fused.lexical.candidates.len(),
            fused.union_size
        );
        print_character(id, "fusion-char", &fused.character, 0);
        for (rank, entry) in fused.display.iter().enumerate() {
            let path = fused.candidate(*entry).unwrap();
            println!(
                "DISPLAY\t{id}\t{}\t{}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}",
                rank + 1,
                path.text,
                entry.source,
                entry.lexical_rank,
                entry.character_rank,
                path.entry_ids,
                path.edge_indices
            );
        }
    }
    Ok(())
}
