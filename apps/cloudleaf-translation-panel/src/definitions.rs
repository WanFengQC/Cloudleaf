use cloudleaf_settings::{CANDIDATE_DEFINITIONS_FILE, read_bounded, write_atomic};
use cloudleaf_translation::{ReadPolicy, SemanticDictionary, TranslationError};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinitionDirection {
    ChineseHeadword,
    EnglishGloss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefinitionTask {
    pub id: u64,
    pub input_revision: u64,
}

#[derive(Debug, Default)]
pub struct DefinitionView {
    pub task: Option<DefinitionTask>,
    pub pending: bool,
    pub matches: usize,
    pub notice: String,
    pub contents: String,
}

pub(crate) struct DefinitionRequest {
    pub task: DefinitionTask,
    pub path: PathBuf,
    pub sha256: String,
    pub text: String,
    pub direction: DefinitionDirection,
}

pub struct DefinitionLookup {
    pub total: usize,
    pub text: String,
}

const MAX_SOURCE_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateDefinitionSource {
    path: PathBuf,
    sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CandidateDefinitionConfig {
    version: u32,
    source: Option<CandidateDefinitionSource>,
}

impl CandidateDefinitionSource {
    pub fn new(path: PathBuf, sha256: String) -> Result<Self, TranslationError> {
        #[cfg(windows)]
        let local = matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(prefix)) if matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            )
        );
        #[cfg(not(windows))]
        let local = true;
        if !local
            || !path.is_absolute()
            || sha256.len() != 64
            || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(TranslationError::InvalidConfig);
        }
        Ok(Self {
            path,
            sha256: sha256.to_ascii_lowercase(),
        })
    }

    #[cfg(unix)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(unix)]
    pub(crate) fn sha256(&self) -> &str {
        &self.sha256
    }
}

pub fn save_candidate_definition_source(
    directory: &Path,
    source: Option<CandidateDefinitionSource>,
) -> Result<(), TranslationError> {
    let object = CandidateDefinitionConfig { version: 1, source };
    let bytes = serde_json::to_vec(&object).map_err(|_| TranslationError::InvalidConfig)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(TranslationError::InvalidConfig);
    }
    std::fs::create_dir_all(directory).map_err(|_| TranslationError::ProviderUnavailable)?;
    write_atomic(&directory.join(CANDIDATE_DEFINITIONS_FILE), &bytes)
        .map_err(|_| TranslationError::ProviderUnavailable)
}

pub(crate) fn load_candidate_definition_source(
    directory: &Path,
) -> Result<Option<CandidateDefinitionSource>, TranslationError> {
    let bytes = match read_bounded(
        &directory.join(CANDIDATE_DEFINITIONS_FILE),
        MAX_SOURCE_BYTES,
    ) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(TranslationError::InvalidConfig),
    };
    let config: CandidateDefinitionConfig =
        serde_json::from_slice(&bytes).map_err(|_| TranslationError::InvalidConfig)?;
    if config.version != 1 {
        return Err(TranslationError::InvalidConfig);
    }
    config
        .source
        .map(|source| CandidateDefinitionSource::new(source.path, source.sha256))
        .transpose()
}

/// 供用户显式触发的后台查询，沿用研究索引的来源和格式。
pub(crate) fn lookup_native_definition(
    directory: &Path,
    text: &str,
    direction: DefinitionDirection,
) -> Result<Option<DefinitionLookup>, TranslationError> {
    let Some(source) = load_candidate_definition_source(directory)? else {
        return Ok(None);
    };
    let mut cache = DictionaryCache::default();
    let result = cache.lookup_at(source.path.clone(), source.sha256.clone(), text, direction)?;
    if load_candidate_definition_source(directory)?.as_ref() != Some(&source) {
        return Ok(None);
    }
    Ok(Some(result))
}

#[derive(Default)]
pub(crate) struct DictionaryCache {
    current: Option<(PathBuf, String, SemanticDictionary)>,
}

impl DictionaryCache {
    pub fn lookup(
        &mut self,
        request: DefinitionRequest,
    ) -> Result<DefinitionLookup, TranslationError> {
        self.lookup_at(
            request.path,
            request.sha256,
            &request.text,
            request.direction,
        )
    }

    fn lookup_at(
        &mut self,
        path: PathBuf,
        sha256: String,
        text: &str,
        direction: DefinitionDirection,
    ) -> Result<DefinitionLookup, TranslationError> {
        if self
            .current
            .as_ref()
            .is_none_or(|(current_path, sha, _)| current_path != &path || sha != &sha256)
        {
            let dictionary = SemanticDictionary::load(&path, &sha256, ReadPolicy::Research)?;
            self.current = Some((path, sha256, dictionary));
        }
        let (_, _, dictionary) = self.current.as_ref().unwrap();
        let hits = match direction {
            DefinitionDirection::ChineseHeadword => dictionary.headword("zh", text),
            DefinitionDirection::EnglishGloss => dictionary.english_gloss_exact(text),
        };
        let mut text = format!(
            "ResearchOnly · {} 条义项\n语义索引 SHA-256：{}\n",
            hits.total,
            dictionary.lookup_index_sha256()
        );
        let mut shown = 0;
        for hit in hits.hits {
            let mut item = String::new();
            let _ = write!(
                item,
                "\n{}\n词条：{} · {}\n义项：{}\n词性：{}\n{}\n",
                hit.entry.headword,
                hit.entry.namespace,
                hit.entry.entry_id,
                hit.sense.id,
                hit.sense
                    .part_of_speech
                    .as_ref()
                    .map_or("来源未提供", |pos| pos.tag.as_str()),
                hit.sense.definition
            );
            for source in &hit.sense.assertions {
                let _ = writeln!(
                    item,
                    "来源：{} · {} · {}",
                    source.source_id, source.unit_id, source.pointer
                );
            }
            if text.len() + item.len() > 112 * 1024 {
                break;
            }
            shown += 1;
            text.push_str(&item);
        }
        if shown < hits.total {
            let _ = writeln!(text, "\n已显示 {shown} / {} 条义项。", hits.total);
        }
        Ok(DefinitionLookup {
            total: hits.total,
            text,
        })
    }
}
