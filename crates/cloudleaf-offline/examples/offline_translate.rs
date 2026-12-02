use cloudleaf_offline::{MAX_OUTPUT_TOKENS, MarianDecoding, MarianProvider, MarianTokenizer};
use cloudleaf_translation::*;
use cloudleaf_translation_integrity::{
    Direction, FindingKind, FindingStatus, Glossary, IntegrityReport, check_translation,
};
use std::io::BufRead;
use std::path::Path;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|value| value == "tokenize") && args.len() == 5 {
        let prefix = (args[4] == "en-zh").then_some(">>cmn_Hans<<");
        let tokenizer = MarianTokenizer::from_files(
            Path::new(&args[1]),
            Path::new(&args[2]),
            Path::new(&args[3]),
            prefix,
        )?;
        for line in std::io::stdin().lock().lines() {
            let text: String = serde_json::from_str(&line?)?;
            let encoded = tokenizer.encode(&text)?;
            println!(
                "{}",
                serde_json::json!({"pieces":encoded.pieces,"ids":encoded.ids,"decoded_using_target":tokenizer.decode(&encoded.ids)?})
            );
        }
        return Ok(());
    }
    let (catalog, decoding, glossary) = match args.as_slice() {
        [catalog] => (catalog, MarianDecoding::Greedy, None),
        [catalog, experiment] if experiment == "--beam-2-length-v1" => {
            (catalog, MarianDecoding::BeamTwoLengthV1, None)
        }
        [catalog, experiment] if experiment == "--beam-2-length-bound-v2" => {
            (catalog, MarianDecoding::BeamTwoLengthBoundV2, None)
        }
        [catalog, experiment] if experiment == "--beam-2-length-full-budget-v2" => {
            (catalog, MarianDecoding::BeamTwoLengthFullBudgetV2, None)
        }
        [catalog, experiment, path] if experiment == "--audit-greedy" => (
            catalog,
            MarianDecoding::Greedy,
            Some(Glossary::parse_tsv(&std::fs::read_to_string(path)?)?),
        ),
        _ => return Err(concat!("usage: offline_translate CATALOG ",
            "[--beam-2-length-v1|--beam-2-length-bound-v2|--beam-2-length-full-budget-v2|--audit-greedy GLOSSARY] ",
            "< samples.jsonl; or tokenize SOURCE_SPM TARGET_SPM VOCAB DIRECTION").into()),
    };
    let start = Instant::now();
    let provider = MarianProvider::load(Path::new(catalog))?;
    println!(
        "{}",
        serde_json::json!({"event":"loaded","load_ms":start.elapsed().as_millis(),"version":provider.identity().version})
    );
    for (index, line) in std::io::stdin().lock().lines().enumerate() {
        let value: serde_json::Value = serde_json::from_str(&line?)?;
        let text = value["text"].as_str().ok_or("missing text")?;
        let direction = match value["direction"].as_str() {
            Some("zh-en") => TranslationDirection {
                source: Language::Chinese,
                target: Language::English,
            },
            Some("en-zh") => TranslationDirection {
                source: Language::English,
                target: Language::Chinese,
            },
            _ => return Err("unknown direction".into()),
        };
        let seconds = value["timeout_seconds"].as_u64().unwrap_or(120);
        let cancellation =
            TranslationCancellation::new(Duration::from_secs(if glossary.is_some() {
                seconds.min(8)
            } else {
                seconds
            }));
        if value["cancel"].as_bool().unwrap_or(false) {
            cancellation.cancel();
        }
        let request = TranslationRequest {
            text: text.into(),
            direction,
            kind: TranslationKind::Sentence,
            context: TranslationContext {
                session: 1,
                epoch: 1,
                input_revision: index as u64 + 1,
            },
            send_authorized_to: None,
            use_cache: false,
        };
        let start = Instant::now();
        let record = match provider.translate_research(
            &request,
            &cancellation,
            decoding,
            MAX_OUTPUT_TOKENS,
        ) {
            Ok((output, stats)) => {
                let mut observation = serde_json::json!({"index":index,"input":text,"direction":value["direction"],"output":output.translated_text,"quality":"Generated","stats":stats});
                if let Some(glossary) = &glossary {
                    observation["alternative"] = audit(
                        &provider,
                        &request,
                        &cancellation,
                        &output.translated_text,
                        glossary,
                    );
                }
                observation
            }
            Err(error) => {
                serde_json::json!({"index":index,"input":text,"direction":value["direction"],"error":error.to_string(),"elapsed_ms":start.elapsed().as_millis()})
            }
        };
        println!("{record}");
    }
    Ok(())
}

fn audit(
    provider: &MarianProvider,
    request: &TranslationRequest,
    cancellation: &TranslationCancellation,
    original: &str,
    glossary: &Glossary,
) -> serde_json::Value {
    let direction = match request.direction.source {
        Language::Chinese => Direction::ChineseToEnglish,
        Language::English => Direction::EnglishToChinese,
        _ => unreachable!("已验证研究语言方向"),
    };
    let baseline = check_translation(&request.text, original, direction, glossary);
    let before = concrete_risks(&baseline);
    if before.is_empty() {
        return serde_json::json!({"state":"no-concrete-trigger"});
    }
    if cancellation.remaining() < Duration::from_millis(250) {
        return serde_json::json!({"state":"insufficient-time"});
    }

    // 同一个取消令牌和截止时间覆盖两个译文。最多一个备用，宽 2、最多 96 个生成位置。
    let started = Instant::now();
    match provider.translate_research(
        request,
        cancellation,
        MarianDecoding::BeamTwoLengthBoundV2,
        96,
    ) {
        Ok((output, stats)) => {
            let checked =
                check_translation(&request.text, &output.translated_text, direction, glossary);
            let after = concrete_risks(&checked);
            let strict_subset =
                after.len() < before.len() && after.iter().all(|risk| before.contains(risk));
            serde_json::json!({
                "state": "generated",
                "output": output.translated_text,
                "stats": stats,
                "before": before.len(),
                "after": after.len(),
                "strict_structural_improvement": strict_subset,
                "baseline_retained": true,
            })
        }
        Err(error) => {
            serde_json::json!({"state":"attempt-failed","error":error.to_string(),
                               "elapsed_ms":started.elapsed().as_millis(),"baseline_retained":true})
        }
    }
}

fn concrete_risks(report: &IntegrityReport) -> Vec<(FindingKind, std::ops::Range<usize>)> {
    report
        .findings
        .iter()
        .filter_map(|finding| {
            let observable = matches!(
                finding.kind,
                FindingKind::Number
                    | FindingKind::Percentage
                    | FindingKind::Money
                    | FindingKind::Time
                    | FindingKind::Date
                    | FindingKind::Unit
                    | FindingKind::Term
                    | FindingKind::FileName
                    | FindingKind::Url
                    | FindingKind::Version
                    | FindingKind::ModelCode
                    | FindingKind::SwitchSetting
            );
            (observable
                && matches!(
                    finding.status,
                    FindingStatus::Missing | FindingStatus::Changed
                ))
            .then(|| finding.source.clone().map(|source| (finding.kind, source)))
            .flatten()
        })
        .collect()
}
