//! 显式只读研发入口；不获取TSF manager，不启动平台资源，也不注册服务。
use super::*;
use cloudleaf_input::{ExperimentalStrategy, LanguageSnapshot, LightweightRerank};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CandidateExperiment<'a> {
    Context {
        path: &'a str,
        sha: &'a str,
        promote: bool,
    },
    Realtime {
        path: &'a str,
        sha: &'a str,
    },
}

const APPROVED_CHARACTER_SHAS: [&str; 2] = [
    "5f28834165fcf83b22458e701b3608b403cb9bf7a9be8ba3c686fd158c53d6b9",
    "516d78a23786470c5ba7c1c7ee45e82c80eaaccd7eb1e3b541faf55d8f93b44b",
];

pub(crate) fn run(runtime: &str, expected_sha256: &str) -> Result<()> {
    run_options(runtime, expected_sha256, None)
}

pub(crate) fn run_with_language(
    runtime: &str,
    expected_sha256: &str,
    model: &str,
    model_sha: &str,
) -> Result<()> {
    run_options(runtime, expected_sha256, Some((model, model_sha)))
}

fn run_options(runtime: &str, expected_sha256: &str, model: Option<(&str, &str)>) -> Result<()> {
    let (host, version, entries) = load_host(runtime, expected_sha256, model)?;
    if !host.reserve_epoch() {
        return Err(Error::new(E_FAIL, "当前模块容量不足，未启动研发输入"));
    }
    println!("review=input-host experimental=true snapshot={version} entries={entries}");
    println!(
        "host_charge={:?} epoch_cost={:?}",
        host.recovery_budget.charge(),
        host.epoch_cost
    );
    println!("platform_context=none TSF_registered=false native_commit=not-run formal_gold=absent");
    let actual = host.engine.borrow_mut().handle(InputEvent::Activate);
    let projected = host.projection.borrow_mut().handle(InputEvent::Activate);
    if !same_semantics(&actual, &projected) {
        return Err(Error::new(E_FAIL, "激活时双引擎语义不一致"));
    }
    for input in ["nihao", "wozhengzaikaifayikuanzhongwenshurufa"] {
        for key in std::iter::once(Key::Escape).chain(input.chars().map(Key::Char)) {
            let actual = host.engine.borrow_mut().handle(InputEvent::Key(key));
            let projected = host.projection.borrow_mut().handle(InputEvent::Key(key));
            if !same_semantics(&actual, &projected) {
                return Err(Error::new(E_FAIL, "实际输入与投影候选不一致"));
            }
        }
        let frame = host.engine.borrow().frame();
        println!(
            "input={input:?} revision={} preedit={:?} candidates={} page_start={} page_size={} paired=true",
            frame.revision,
            frame.preedit,
            frame.candidates.len(),
            frame.page_start,
            frame.page_size
        );
        for (index, candidate) in frame.candidates.iter().enumerate() {
            println!(
                "candidate={} id={:?} text={:?} source={:?} frequency={:?}",
                index + 1,
                candidate.id,
                candidate.text,
                candidate.source,
                candidate.frequency
            );
        }
        if let Some(diagnostic) = host.engine.borrow().search_diagnostic() {
            println!(
                "method={:?} ranker={:?} complete={} waiting={} budget={:?}",
                diagnostic.method,
                diagnostic.ranker,
                diagnostic.guaranteed,
                diagnostic.waiting,
                diagnostic.statistics.budget
            );
            for path in &diagnostic.paths {
                println!(
                    "path={:?} score={} features={:?} edges={:?}",
                    path.candidate_id, path.score, path.features, path.edges
                );
            }
        }
    }
    println!("result=paired-core-only host_selection=not-run real_application_acceptance=false");
    Ok(())
}

pub(super) fn load_host(
    runtime: &str,
    expected_sha256: &str,
    model: Option<(&str, &str)>,
) -> Result<(Shared, String, usize)> {
    load_host_k(runtime, expected_sha256, model, 5)
}

pub(super) fn load_host_k(
    runtime: &str,
    expected_sha256: &str,
    model: Option<(&str, &str)>,
    output_k: usize,
) -> Result<(Shared, String, usize)> {
    load_host_config(
        runtime,
        expected_sha256,
        model,
        output_k,
        InputConfig::default(),
        false,
        None,
    )
}

pub(super) fn load_host_config(
    runtime: &str,
    expected_sha256: &str,
    model: Option<(&str, &str)>,
    output_k: usize,
    input: InputConfig,
    managed_resources: bool,
    experiment: Option<CandidateExperiment<'_>>,
) -> Result<(Shared, String, usize)> {
    if model.is_none() && experiment.is_some() {
        return Err(Error::new(E_FAIL, "实验候选需要固定 lexical 模型"));
    }
    let text = std::fs::read_to_string(Path::new(runtime))
        .map_err(|_| Error::new(E_FAIL, "无法读取指定研发词典"))?;
    let snapshot = Arc::new(
        SearchSnapshot::from_verified_tsv(&text, expected_sha256)
            .map_err(|_| Error::new(E_FAIL, "研发词典快照校验失败"))?,
    );
    let version = snapshot.version().to_owned();
    let entries = snapshot.entries().len();
    let mut config = cloudleaf_search::Config {
        method: cloudleaf_search::Method::PositionDag,
        ranker: cloudleaf_search::Ranker::Structural,
        max_input_bytes: 64,
        max_letters: 64,
        output_k,
        context_pool: cloudleaf_search::Config::default()
            .context_pool
            .max(output_k),
        ..cloudleaf_search::Config::default()
    };
    let host = if let Some((path, expected)) = model {
        let language = load_language(path, expected, &snapshot)?;
        if language.metadata().kind == "lexical" {
            config.ranker = cloudleaf_search::Ranker::Lexical;
        } else if language.metadata().kind.starts_with("character_bigram") {
            config.ranker = cloudleaf_search::Ranker::CharacterBigram;
            config.method = cloudleaf_search::Method::ExactDag;
        } else {
            config.ranker = cloudleaf_search::Ranker::Bigram;
            config.method = cloudleaf_search::Method::ExactDag;
        }
        let experiment = experiment
            .map(|experiment| {
                let (path, sha) = match experiment {
                    CandidateExperiment::Context { path, sha, .. }
                    | CandidateExperiment::Realtime { path, sha } => (path, sha),
                };
                if language.metadata().kind != "lexical" || !APPROVED_CHARACTER_SHAS.contains(&sha)
                {
                    return Err(Error::new(
                        E_FAIL,
                        "实验候选需要 lexical 和已审核的字符模型",
                    ));
                }
                let character = load_language(path, sha, &snapshot)?;
                Ok(match experiment {
                    CandidateExperiment::Context { promote, .. } => {
                        ExperimentalStrategy::Context { character, promote }
                    }
                    CandidateExperiment::Realtime { .. } => ExperimentalStrategy::Realtime {
                        character,
                        rerank: LightweightRerank::Confidence,
                    },
                })
            })
            .transpose()?;
        match experiment {
            Some(experiment) => Host::with_experiment(
                snapshot,
                config,
                language,
                input,
                managed_resources,
                experiment,
            )?,
            None => Host::with_language(snapshot, config, language, input, managed_resources)?,
        }
    } else {
        Host::with_search(snapshot, config, input, managed_resources)?
    };
    Ok((host, version, entries))
}

fn load_language(
    path: &str,
    expected: &str,
    snapshot: &SearchSnapshot,
) -> Result<Arc<LanguageSnapshot>> {
    let text =
        std::fs::read_to_string(path).map_err(|_| Error::new(E_FAIL, "无法读取研发语言模型"))?;
    let language = Arc::new(
        LanguageSnapshot::from_verified_tsv(&text, expected, snapshot)
            .map_err(|_| Error::new(E_FAIL, "语言模型快照校验失败"))?,
    );
    println!(
        "model={} metadata={:?} estimated_bytes={}",
        language.version(),
        language.metadata(),
        language.estimated_bytes()
    );
    Ok(language)
}
