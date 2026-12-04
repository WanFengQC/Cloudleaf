use cloudleaf_input::{LanguageSnapshot, SearchSnapshot};
use cloudleaf_user::UserDictionary;
use std::{
    fmt::Write,
    sync::{Arc, OnceLock},
};

/// 原生宿主使用同一套生产输入预算。
pub fn product_search_config() -> cloudleaf_search::Config {
    cloudleaf_search::Config {
        method: cloudleaf_search::Method::PositionDag,
        ranker: cloudleaf_search::Ranker::Structural,
        output_k: cloudleaf_input::MAX_CANDIDATES,
        context_pool: cloudleaf_input::MAX_CANDIDATES,
        max_input_bytes: 64,
        max_letters: 64,
        ..cloudleaf_search::Config::default()
    }
}

pub fn startup_snapshot() -> &'static Arc<SearchSnapshot> {
    static STARTUP: OnceLock<Arc<SearchSnapshot>> = OnceLock::new();
    STARTUP.get_or_init(|| {
        let prototype = cloudleaf_dictionary::PROTOTYPE_TSV;
        let mut tsv = String::from(
            "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n",
        );
        // 使用已有捆绑原型的词频，标明其手工性质。生产词库通过后台校验替换。
        for row in prototype.lines().skip(2) {
            let fields: Vec<_> = row.split('\t').collect();
            let [id, pinyin, text, frequency, annotation, source] = fields.as_slice() else {
                unreachable!("嵌入的原型词条格式变更需要复核");
            };
            writeln!(
                tsv,
                "{id}\t{pinyin}\t{text}\t{frequency}\tmanual\t{annotation}\t{source}\t{id}\tMIT"
            )
            .expect("写入内存字符串");
        }
        Arc::new(
            SearchSnapshot::from_verified_tsv(
                &tsv,
                "1bd4e4fcdd0930041bde7a9fb6cfdafe2a3809a45e48fc0c8468e23c2e1c57de",
            )
            .expect("嵌入的原型词条身份已经核对"),
        )
    })
}

/// 校验并绑定持久用户词条与选择指纹。调用者负责后台执行及容量预留。
pub fn prepare_user_layer(
    base: &Arc<SearchSnapshot>,
    language: Option<&Arc<LanguageSnapshot>>,
    dictionary: &UserDictionary,
) -> Result<(Arc<SearchSnapshot>, Option<Arc<LanguageSnapshot>>), &'static str> {
    let mut tsv = String::from(
        "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n",
    );
    for entry in dictionary.entries().values().filter(|e| e.enabled) {
        tsv.push_str(&format!(
            "{}\t{}\t{}\t\tunknown\t\tuser\t{}\tLicenseRef-User-Private\n",
            entry.id, entry.pinyin, entry.text, entry.id
        ));
    }
    let mut preferences = std::collections::BTreeMap::new();
    for ((id, fingerprint), count) in dictionary.preferences() {
        let actual = if id.starts_with("user:") {
            dictionary
                .get(id)
                .filter(|e| e.enabled)
                .map(|e| cloudleaf_user::fingerprint(&e.text, &e.pinyin))
        } else {
            base.entry_fingerprint(id)
        };
        let units = u32::from(cloudleaf_user::choice_units(*count));
        if units > 0 && actual.as_ref() == Some(fingerprint) {
            preferences.insert(id.clone(), units);
        }
    }
    let mut snapshot = base
        .with_user_layer(&tsv, &preferences)
        .map_err(|_| "用户层组合索引失败")?;
    snapshot
        .bind_user_state(&dictionary.to_bytes())
        .map_err(|_| "用户状态身份失败")?;
    let snapshot = Arc::new(snapshot);
    let language = language
        .map(|l| l.for_user_layer(base, &snapshot).map(Arc::new))
        .transpose()
        .map_err(|_| "模型用户层绑定失败")?;
    Ok((snapshot, language))
}
