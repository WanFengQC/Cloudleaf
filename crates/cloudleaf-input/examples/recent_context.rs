//! 使用固定研发素材比较上一段可信提交对下一次组合的影响。

use cloudleaf_input::{InputConfig, InputEngine, ResearchLocalInput, SearchSnapshot};
use cloudleaf_search::{
    Cancellation, Config, LanguageModelSnapshot, Lattice, Lexicon, research_character_pool,
};
use cloudleaf_types::{CommitOutcome, InputEvent, Key};
use ring::digest::{SHA256, digest};
use std::error::Error;
use std::sync::Arc;

fn main() -> Result<(), Box<dyn Error>> {
    let [dictionary, dictionary_sha, character_model, character_sha]: [String; 4] =
        std::env::args()
            .skip(1)
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| "缺少固定资源")?;
    let data = std::fs::read_to_string(dictionary)?;
    let model = std::fs::read_to_string(character_model)?;
    let observed = digest(&SHA256, model.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if observed != character_sha {
        return Err("字符模型校验失败".into());
    }
    let snapshot = Arc::new(SearchSnapshot::from_verified_tsv(&data, &dictionary_sha)?);
    let lexicon = Lexicon::from_tsv(&data)?;
    let character = LanguageModelSnapshot::from_tsv(&model, &lexicon, &dictionary_sha)?;
    let cfg = Config {
        output_k: 10,
        beam_width: 64,
        ..Config::default()
    };
    let mut first = ResearchLocalInput::new(InputEngine::with_search(
        snapshot.clone(),
        cfg.clone(),
        InputConfig::default(),
    )?);
    let mut second = ResearchLocalInput::new(InputEngine::with_search(
        snapshot,
        cfg.clone(),
        InputConfig::default(),
    )?);
    let cancel = Cancellation::default();
    for (id, probe, prior_keys, prior_text, next, target) in [
        ("seat", &mut first, "xuanze", "选择", "zuowei", "座位"),
        ("role", &mut second, "shenfen", "身份", "zuowei", "作为"),
    ] {
        probe.handle(InputEvent::Activate);
        probe.bind_target(1, true);
        for c in prior_keys.chars() {
            probe.handle(InputEvent::Key(Key::Char(c)));
        }
        let frame = probe.engine().frame();
        let selected = frame
            .candidates
            .iter()
            .find(|c| c.text == prior_text)
            .ok_or("前文未出现")?;
        let request = probe
            .select_candidate(frame.revision, &selected.id)
            .commit
            .ok_or("前文未产生提交")?;
        let ack = probe
            .acknowledge(1, request.id, CommitOutcome::Applied)
            .ok_or("缺当前回执")?;
        assert!(ack.error.is_none() && ack.frame.preedit.is_empty());
        let before = probe.previous_character();
        let graph = Lattice::build_with_scheme(&lexicon, next, &cfg, &Default::default())?;
        for (variant, previous) in [
            ("confirmed", before),
            ("absent", None),
            ("other", Some('请')),
        ] {
            let result =
                research_character_pool(&graph, &cfg, character.model(), previous, &cancel)?;
            let rank = result
                .candidates
                .iter()
                .position(|item| item.text == target)
                .map(|i| i + 1);
            println!(
                "RANK\t{id}\t{variant}\t{previous:?}\t{rank:?}\t{:?}\t{:?}",
                result.candidates.first().map(|item| &item.text),
                result.work.budget
            );
        }
        probe.invalidate();
        assert_eq!(probe.previous_character(), None);
    }
    Ok(())
}
