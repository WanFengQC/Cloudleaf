use cloudleaf_settings::{
    InputPreferences, InputSettingsError, InputSettingsStatus, LoadedInputPreferences,
};
use cloudleaf_user::{Error, ErrorKind, ImportIssue, Store, UserEntry};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct InputSettingsView {
    pub settings: InputPreferences,
    pub working: bool,
    pub serial: u64,
    pub notice: String,
}

impl InputSettingsView {
    pub(crate) fn complete(
        &mut self,
        result: Result<LoadedInputPreferences, InputSettingsError>,
        saved: bool,
    ) {
        match result {
            Ok(loaded) => {
                self.settings = loaded.settings;
                self.notice = match loaded.status {
                    InputSettingsStatus::Current if saved => "已保存，运行状态见宿主回执",
                    InputSettingsStatus::Current => "已读取设置",
                    InputSettingsStatus::Backup => "已读取有效备份，原文件保留",
                    InputSettingsStatus::DefaultMissing => "首次启动，使用默认设置",
                    InputSettingsStatus::DefaultRecovered => "设置损坏，使用默认值，原文件保留",
                }
                .into();
                self.serial += 1;
            }
            Err(error) => self.notice = error.to_string(),
        }
        self.working = false;
    }
}

pub enum UserAction {
    Inspect,
    Add {
        text: String,
        pinyin: String,
    },
    Update {
        id: String,
        text: String,
        pinyin: String,
    },
    Remove(String),
    SetEnabled {
        id: String,
        enabled: bool,
    },
    Import(PathBuf),
    Export(PathBuf),
    Recover(u64),
    ChangeLearning(bool),
    ClearLearning,
}

#[derive(Debug, Default)]
pub struct UserDictionaryView {
    pub generation: Option<u64>,
    pub learning: bool,
    pub entries: Vec<UserEntry>,
    pub backups: Vec<u64>,
    pub recovery_required: bool,
}

const USER_PAGE_SIZE: usize = 48;

pub struct UserDictionaryPage<'a> {
    pub index: usize,
    pub pages: usize,
    pub matches: usize,
    pub entries: Vec<&'a UserEntry>,
}

impl UserDictionaryView {
    pub fn page(&self, query: &str, requested: usize) -> UserDictionaryPage<'_> {
        let query = query.trim();
        let pinyin_query = query
            .bytes()
            .filter(|b| !b.is_ascii_whitespace() && *b != b'\'')
            .map(|b| b.to_ascii_lowercase())
            .collect::<Vec<_>>();
        let is_pinyin = !pinyin_query.is_empty() && pinyin_query.iter().all(u8::is_ascii_lowercase);
        let mut matched = self
            .entries
            .iter()
            .filter(|entry| {
                entry.text.contains(query)
                    || (is_pinyin
                        && entry
                            .pinyin
                            .replace(' ', "")
                            .as_bytes()
                            .windows(pinyin_query.len())
                            .any(|letters| letters == pinyin_query))
            })
            .collect::<Vec<_>>();
        let matches = matched.len();
        let pages = matches.div_ceil(USER_PAGE_SIZE).max(1);
        let index = requested.min(pages - 1);
        matched.drain(..index * USER_PAGE_SIZE);
        matched.truncate(USER_PAGE_SIZE);
        UserDictionaryPage {
            index,
            pages,
            matches,
            entries: matched,
        }
    }
}

#[derive(Debug)]
pub(crate) enum UserActionFailure {
    Store(Error),
    Import(ImportIssue),
    StaleGeneration,
}

impl From<Error> for UserActionFailure {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

impl fmt::Display for UserActionFailure {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) if error.kind == ErrorKind::Conflict => {
                output.write_str("已有相同词语和读音，或所选词条／恢复版本不存在")
            }
            Self::Store(error) => error.fmt(output),
            Self::Import(issue) => issue.fmt(output),
            Self::StaleGeneration => output.write_str("磁盘词库已更新，请重新读取后再编辑"),
        }
    }
}

#[derive(Debug, Default)]
pub struct UserSettingsView {
    pub dictionary: UserDictionaryView,
    pub directory: Option<PathBuf>,
    pub(crate) pending_directory: Option<PathBuf>,
    pub working: bool,
    pub serial: u64,
    pub notice: String,
    pub needs_refresh: bool,
}

impl UserSettingsView {
    pub(crate) fn complete(&mut self, result: Result<UserDictionaryView, UserActionFailure>) {
        match result {
            Ok(view) => {
                self.notice = if view.recovery_required {
                    "当前版本损坏，请核对可恢复版本后明确恢复"
                } else {
                    "用户词库操作完成"
                }
                .into();
                self.dictionary = view;
                self.directory = self.pending_directory.take();
                self.needs_refresh = false;
                self.serial += 1;
            }
            Err(error) => {
                self.needs_refresh |= matches!(
                    error,
                    UserActionFailure::StaleGeneration
                        | UserActionFailure::Store(Error {
                            kind: ErrorKind::Unknown,
                            ..
                        })
                );
                self.pending_directory = None;
                self.notice = error.to_string();
            }
        }
        self.working = false;
    }
}

pub(crate) fn user_action(
    directory: &Path,
    expected_generation: Option<u64>,
    action: UserAction,
) -> Result<UserDictionaryView, UserActionFailure> {
    let mut store = Store::open(directory.to_owned())?;
    if let UserAction::Recover(generation) = action {
        let dictionary = store.recover(generation)?;
        return Ok(user_view(&store, &dictionary)?);
    }
    let mut dictionary = match store.load() {
        Ok(dictionary) => dictionary,
        Err(error)
            if error.kind == ErrorKind::RecoveryRequired
                && matches!(action, UserAction::Inspect) =>
        {
            return Ok(UserDictionaryView {
                backups: store.recovery_candidates()?,
                recovery_required: true,
                ..UserDictionaryView::default()
            });
        }
        Err(error) => return Err(error.into()),
    };
    let generation = dictionary.generation();
    if !matches!(action, UserAction::Inspect) && expected_generation != Some(generation) {
        return Err(UserActionFailure::StaleGeneration);
    }
    match action {
        UserAction::Inspect => return Ok(user_view(&store, &dictionary)?),
        UserAction::Add { text, pinyin } => {
            dictionary.add(&text, &pinyin)?;
        }
        UserAction::Update { id, text, pinyin } => dictionary.update(&id, &text, &pinyin)?,
        UserAction::Remove(id) => dictionary.remove(&id)?,
        UserAction::SetEnabled { id, enabled } => {
            if dictionary
                .get(&id)
                .is_some_and(|entry| entry.enabled == enabled)
            {
                return Ok(user_view(&store, &dictionary)?);
            }
            dictionary.set_enabled(&id, enabled)?;
        }
        UserAction::Import(path) => {
            dictionary = store
                .import_checked(&path, &dictionary)
                .map_err(UserActionFailure::Import)?;
        }
        UserAction::Export(path) => {
            store.export(&dictionary, &path)?;
            return Ok(user_view(&store, &dictionary)?);
        }
        UserAction::ChangeLearning(enabled) => dictionary.set_learning_enabled(enabled)?,
        UserAction::ClearLearning => dictionary.clear_learning()?,
        UserAction::Recover(_) => unreachable!("上方已处理恢复流程"),
    }
    let saved = store.save(&dictionary, generation)?;
    Ok(user_view(&store, &saved)?)
}

fn user_view(
    store: &Store,
    dictionary: &cloudleaf_user::UserDictionary,
) -> cloudleaf_user::Result<UserDictionaryView> {
    Ok(UserDictionaryView {
        generation: Some(dictionary.generation()),
        learning: dictionary.learning_enabled(),
        entries: dictionary.entries().values().cloned().collect(),
        backups: store.recovery_candidates()?,
        recovery_required: false,
    })
}
