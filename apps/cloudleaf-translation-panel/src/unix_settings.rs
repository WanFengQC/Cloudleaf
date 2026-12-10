//! 后台设置进程。通过同一面板可执行文件使用凭据服务。
use crate::{
    center::UserAction,
    controller::PanelController,
    definitions::{
        CandidateDefinitionSource, DefinitionDirection, load_candidate_definition_source,
        save_candidate_definition_source,
    },
    platform::{CredentialStatus, CredentialStore, PlatformCredentialStore},
    resources::ResourceSlot,
    settings::{DirectionChoice, ProviderChoice, SettingsRepository},
};
use cloudleaf_settings::{
    InputFuzzyPair, InputScheme, PunctuationPreference, ResourceAction,
    ResourceSlot as DictionarySlot, TranslationShortcuts,
};
use cloudleaf_translation::{Secret, TranslationError};
use cloudleaf_translation_ipc::{read_frame, write_frame};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const VERSION: u32 = 1;
const MAX_SECRET: usize = 2560;
const MAX_QUERY: usize = 256;
const HOST_LIMIT: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    command: Action,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Status,
    Refresh,
    Query {
        text: String,
        page: usize,
    },
    Input {
        revision: u64,
        scheme: InputScheme,
        fuzzy_pairs: Vec<InputFuzzyPair>,
        correction: bool,
        mixed_input: bool,
        page_size: usize,
        max_candidates: usize,
        punctuation: PunctuationPreference,
        candidate_annotations: bool,
        candidate_definitions: bool,
        candidate_shortcut: String,
        selection_shortcut: String,
    },
    User {
        generation: Option<u64>,
        action: EntryAction,
    },
    Resource {
        revision: u64,
        slot: Slot,
        action: ResourceEdit,
    },
    Translation {
        revision: u64,
        provider: ProviderChoice,
        direction: DirectionChoice,
        endpoint: String,
        model: String,
        connect_timeout_secs: u64,
        total_timeout_secs: u64,
        cache_enabled: bool,
        network_enabled: bool,
        allow_loopback_http: bool,
        #[serde(default)]
        dictionary_path: Option<PathBuf>,
        offline_catalog: Option<PathBuf>,
        offline_glossary: Option<PathBuf>,
    },
    Key {
        revision: u64,
        action: KeyAction,
    },
    Probe {
        revision: u64,
        confirmed: bool,
    },
    Define {
        text: String,
        english: bool,
    },
    DefinitionSource {
        path: PathBuf,
        sha256: String,
    },
    DisableDefinitions,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum EntryAction {
    Add {
        text: String,
        pinyin: String,
    },
    Update {
        id: String,
        text: String,
        pinyin: String,
    },
    Remove {
        id: String,
        confirmed: bool,
    },
    Enabled {
        id: String,
        enabled: bool,
    },
    Import {
        path: PathBuf,
    },
    Export {
        path: PathBuf,
    },
    Restore {
        backup: u64,
        confirmed: bool,
    },
    Learning {
        enabled: bool,
    },
    ClearLearning {
        confirmed: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Slot {
    Base,
    Supplement,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum ResourceEdit {
    Verify { path: PathBuf, sha256: String },
    Select { path: PathBuf, sha256: String },
    Enable { enabled: bool },
    Rollback,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum KeyAction {
    Status,
    Save,
    Delete,
}

struct Paths {
    configuration: PathBuf,
    user: PathBuf,
}

impl Paths {
    fn desktop() -> io::Result<Self> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        #[cfg(target_os = "macos")]
        {
            let configuration = home
                .ok_or_else(|| io::Error::other("缺少用户目录"))?
                .join("Library/Application Support/Cloudleaf");
            Ok(Self {
                user: configuration.join("user"),
                configuration,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let directory = |variable, fallback| {
                env::var_os(variable)
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .or_else(|| home.as_ref().map(|path| path.join(fallback)))
                    .map(|path| path.join("cloudleaf"))
                    .ok_or_else(|| io::Error::other("缺少用户目录"))
            };
            Ok(Self {
                configuration: directory("XDG_CONFIG_HOME", ".config")?,
                user: directory("XDG_DATA_HOME", ".local/share")?,
            })
        }
    }
}

struct Center {
    panel: PanelController,
    store: Arc<dyn CredentialStore>,
    paths: Paths,
    query: String,
    page: usize,
    credential_status: &'static str,
    credential_pending: Option<mpsc::Receiver<CredentialStatus>>,
    current_source: Option<CandidateDefinitionSource>,
    runtime_poll: Instant,
}

pub fn run() -> i32 {
    let Ok(paths) = Paths::desktop() else {
        return 2;
    };
    let store = Arc::new(PlatformCredentialStore::default());
    if serve(paths, store, io::stdin().lock(), io::stdout().lock()).is_ok() {
        0
    } else {
        2
    }
}

fn serve(
    paths: Paths,
    store: Arc<dyn CredentialStore>,
    mut input: impl Read,
    mut output: impl Write,
) -> io::Result<()> {
    let panel = if let Ok(settings) =
        SettingsRepository::new(paths.configuration.clone()).load_native_primary()
    {
        PanelController::for_configured_native_host(
            paths.configuration.clone(),
            Arc::clone(&store),
            env::current_exe()?,
            settings,
        )?
    } else {
        PanelController::new(paths.configuration.clone(), None, Arc::clone(&store))?
    };
    let current_source = load_candidate_definition_source(&paths.configuration)
        .ok()
        .flatten();
    let mut center = Center {
        panel,
        store,
        paths,
        query: String::new(),
        page: 0,
        credential_status: "unknown",
        credential_pending: None,
        current_source,
        runtime_poll: Instant::now(),
    };
    center.refresh();
    let result = (|| {
        while let Some(envelope) = read_frame::<Envelope>(&mut input).map_err(protocol_error)? {
            if envelope.version != VERSION {
                return Err(protocol_error(()));
            }
            center.tick();
            let secret = if matches!(
                &envelope.command,
                Action::Key {
                    action: KeyAction::Save,
                    ..
                }
            ) {
                Some(read_secret(&mut input)?)
            } else {
                None
            };
            let error = center
                .dispatch(envelope.command, secret)
                .err()
                .map(|err| err.to_string());
            center.tick();
            write_frame(&mut output, &center.snapshot(error)).map_err(protocol_error)?;
        }
        Ok(())
    })();
    center.panel.begin_close();
    while !center.panel.close_ready() && !center.panel.close_deadline_reached() {
        center.panel.tick();
        thread::sleep(Duration::from_millis(15));
    }
    if center.panel.close_ready() {
        result
    } else {
        Err(io::Error::other("设置子进程退出超时"))
    }
}

fn protocol_error(_: impl Sized) -> io::Error {
    io::Error::other("设置接口消息无效")
}

fn read_secret(input: &mut impl Read) -> io::Result<Result<Secret, TranslationError>> {
    let mut header = [0u8; 4];
    input.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    if !(1..=MAX_SECRET).contains(&length) {
        return Err(protocol_error(()));
    }
    let mut bytes = Zeroizing::new(vec![0u8; length]);
    input.read_exact(&mut bytes)?;
    Ok(match std::str::from_utf8(&bytes) {
        Ok(text) => {
            let value = Secret::new(text.to_owned());
            bytes.zeroize();
            value
        }
        Err(_) => Err(TranslationError::InvalidConfig),
    })
}

impl Center {
    fn refresh(&mut self) {
        let _ = self.panel.reload_input_settings();
        let _ = self
            .panel
            .manage_user_dictionary(self.paths.user.clone(), UserAction::Inspect);
        self.panel.refresh_runtime_settings();
        self.current_source = load_candidate_definition_source(&self.paths.configuration)
            .ok()
            .flatten();
    }

    fn tick(&mut self) {
        self.panel.tick();
        if Instant::now() >= self.runtime_poll {
            self.panel.refresh_runtime_settings();
            self.runtime_poll = Instant::now() + Duration::from_secs(2);
        }
        if let Some(status) =
            self.credential_pending
                .as_ref()
                .and_then(|receiver| match receiver.try_recv() {
                    Ok(value) => Some(value),
                    Err(mpsc::TryRecvError::Disconnected) => Some(CredentialStatus::Unavailable),
                    Err(mpsc::TryRecvError::Empty) => None,
                })
        {
            self.credential_pending = None;
            self.credential_status = match status {
                CredentialStatus::Saved => "saved",
                CredentialStatus::Missing => "missing",
                CredentialStatus::Unavailable => "unavailable",
                CredentialStatus::AccessDenied => "denied",
                CredentialStatus::Locked => "locked",
            };
        }
    }

    fn dispatch(
        &mut self,
        command: Action,
        secret: Option<Result<Secret, TranslationError>>,
    ) -> Result<(), TranslationError> {
        match command {
            Action::Status => (),
            Action::Refresh => self.refresh(),
            Action::Query { text, page } => {
                if text.len() > MAX_QUERY || text.contains('\0') {
                    return Err(TranslationError::InvalidConfig);
                }
                self.query = text;
                self.page = page;
            }
            Action::Input {
                revision,
                scheme,
                fuzzy_pairs,
                correction,
                mixed_input,
                page_size,
                max_candidates,
                punctuation,
                candidate_annotations,
                candidate_definitions,
                candidate_shortcut,
                selection_shortcut,
            } => {
                let mut settings = self.panel.input_settings.settings.clone();
                if revision != settings.revision {
                    return Err(TranslationError::StaleResult);
                }
                settings.scheme = scheme;
                settings.fuzzy_pairs = fuzzy_pairs;
                settings.correction = correction;
                settings.mixed_input = mixed_input;
                settings.page_size = page_size;
                settings.max_candidates = max_candidates;
                settings.punctuation = punctuation;
                settings.candidate_annotations = candidate_annotations;
                settings.candidate_definitions = candidate_definitions;
                settings.translation_shortcuts = TranslationShortcuts {
                    candidate: shortcut(&candidate_shortcut)?,
                    selection: shortcut(&selection_shortcut)?,
                };
                self.panel.save_input_settings(settings)?;
            }
            Action::User { generation, action } => {
                if self.panel.user_settings.dictionary.generation != generation {
                    return Err(TranslationError::StaleResult);
                }
                self.panel
                    .manage_user_dictionary(self.paths.user.clone(), action.into_user_action()?)?;
            }
            Action::Resource {
                revision,
                slot,
                action,
            } => {
                if self
                    .panel
                    .dictionary_config
                    .as_ref()
                    .map(|value| value.revision)
                    != Some(revision)
                {
                    return Err(TranslationError::StaleResult);
                }
                let (slot, dictionary) = match slot {
                    Slot::Base => (ResourceSlot::Base, DictionarySlot::Base),
                    Slot::Supplement => (ResourceSlot::Supplement, DictionarySlot::Supplement),
                };
                match action {
                    ResourceEdit::Verify { path, sha256 } => {
                        self.panel.inspect_resource(slot, path, sha256)
                    }
                    ResourceEdit::Select { path, sha256 } => {
                        self.panel.select_dictionary(slot, path, sha256)
                    }
                    ResourceEdit::Enable { enabled }
                        if matches!(slot, ResourceSlot::Supplement) =>
                    {
                        self.panel
                            .manage_dictionary(ResourceAction::SetSupplementEnabled(enabled))
                    }
                    ResourceEdit::Rollback => self
                        .panel
                        .manage_dictionary(ResourceAction::Rollback(dictionary)),
                    ResourceEdit::Enable { .. } => return Err(TranslationError::InvalidConfig),
                }
            }
            Action::Translation {
                revision,
                provider,
                direction,
                endpoint,
                model,
                connect_timeout_secs,
                total_timeout_secs,
                cache_enabled,
                network_enabled,
                allow_loopback_http,
                dictionary_path,
                offline_catalog,
                offline_glossary,
            } => {
                self.check_translation_revision(revision)?;
                let mut settings = self.panel.settings.clone();
                settings.provider = provider;
                settings.direction = direction;
                settings.endpoint = endpoint;
                settings.model = model;
                settings.connect_timeout_secs = connect_timeout_secs;
                settings.total_timeout_secs = total_timeout_secs;
                settings.cache_enabled = cache_enabled;
                settings.network_enabled = network_enabled && provider.uses_network();
                settings.allow_loopback_http = allow_loopback_http;
                settings.dictionary_path = dictionary_path;
                settings.offline_catalog = offline_catalog;
                settings.offline_glossary = offline_glossary;
                self.panel.apply(settings)?;
                self.credential_status = "unknown";
            }
            Action::Key { revision, action } => {
                self.check_translation_revision(revision)?;
                self.check_saved_provider()?;
                if self.panel.settings.provider != ProviderChoice::Online {
                    return Err(TranslationError::InvalidConfig);
                }
                if self.credential_pending.is_some() {
                    return Err(TranslationError::Busy);
                }
                let settings = self.panel.settings.clone();
                match action {
                    KeyAction::Status => {
                        let reference = settings.credential_reference();
                        let store = Arc::clone(&self.store);
                        let (send, receive) = mpsc::sync_channel(1);
                        thread::Builder::new()
                            .name("cloudleaf-settings-credential".into())
                            .spawn(move || {
                                let _ = send.send(store.status(&reference));
                            })
                            .map_err(|_| TranslationError::SecretStoreUnavailable)?;
                        self.credential_pending = Some(receive);
                        self.credential_status = "checking";
                    }
                    KeyAction::Save => {
                        self.panel
                            .save_key(settings, secret.ok_or(TranslationError::InvalidConfig)??)?;
                        self.credential_status = "unknown";
                    }
                    KeyAction::Delete => {
                        self.panel.delete_key(settings)?;
                        self.credential_status = "unknown";
                    }
                }
            }
            Action::Probe {
                revision,
                confirmed: true,
            } => {
                self.check_translation_revision(revision)?;
                self.check_saved_provider()?;
                self.panel.authorized = true;
                let result = self.panel.test_connection();
                self.panel.authorized = false;
                result?;
            }
            Action::Probe { .. } => return Err(TranslationError::OnlineNotAuthorized),
            Action::Define { text, english } => {
                let source = self
                    .current_source
                    .as_ref()
                    .ok_or(TranslationError::ProviderUnavailable)?;
                let direction = if english {
                    DefinitionDirection::EnglishGloss
                } else {
                    DefinitionDirection::ChineseHeadword
                };
                self.panel.set_text(text);
                self.panel.lookup_definition(
                    source.path().to_owned(),
                    source.sha256().to_owned(),
                    direction,
                )?;
            }
            Action::DefinitionSource { path, sha256 } => {
                let source = CandidateDefinitionSource::new(path, sha256)?;
                self.update_source(Some(source))?;
            }
            Action::DisableDefinitions => self.update_source(None)?,
        }
        Ok(())
    }

    fn check_translation_revision(&self, revision: u64) -> Result<(), TranslationError> {
        if revision != self.panel.settings.revision {
            return Err(TranslationError::StaleResult);
        }
        Ok(())
    }

    fn check_saved_provider(&self) -> Result<(), TranslationError> {
        let saved = SettingsRepository::new(self.paths.configuration.clone())
            .load_native_primary()
            .map_err(|_| TranslationError::StaleResult)?;
        if saved == self.panel.settings {
            Ok(())
        } else {
            Err(TranslationError::StaleResult)
        }
    }

    fn update_source(
        &mut self,
        source: Option<CandidateDefinitionSource>,
    ) -> Result<(), TranslationError> {
        save_candidate_definition_source(&self.paths.configuration, source.clone())?;
        self.current_source = source;
        self.panel.clear_definitions();
        Ok(())
    }

    fn snapshot(&self, fault: Option<String>) -> Value {
        let panel = &self.panel;
        let user = &panel.user_settings;
        let page = user.dictionary.page(&self.query, self.page);
        let entries = page.entries.iter().map(|entry| json!({
            "id": entry.id, "text": entry.text, "pinyin": entry.pinyin, "enabled": entry.enabled,
        })).collect::<Vec<_>>();
        let settings_hosts = panel.runtime_settings.iter().take(HOST_LIMIT).map(|host| json!({
            "host_id": host.host_id, "pid": host.process_id, "active_revision": host.active.revision,
            "pending_revision": host.pending_revision, "status": host.status.label(),
            "reason": host.reason.map(|reason| reason.label()), "resource": host.dictionary_version,
        })).collect::<Vec<_>>();
        let resource_hosts = panel.dictionary_hosts.iter().take(HOST_LIMIT).map(|host| json!({
            "host_id": host.host_id, "pid": host.process_id, "revision": host.active_revision,
            "desired_revision": host.desired_revision, "generation": host.generation,
            "user_generation": host.user_generation, "user_error": host.user_error,
            "base": host.active.base.runtime_sha256,
            "supplement": host.active.supplement.as_ref().map(|item| &item.runtime_sha256),
            "snapshot": host.active.snapshot_sha256, "status": host.state.label(), "error": host.error,
        })).collect::<Vec<_>>();
        let verified = panel
            .resources
            .iter()
            .map(|model| {
                model.as_ref().map(|item| json!({
            "name": item.name, "sha256": item.sha256, "entries": item.entries, "bytes": item.bytes,
            "sources": item.sources,
        }))
            })
            .collect::<Vec<_>>();
        json!({
            "version": VERSION, "fault": fault,
            "input": panel.input_settings.settings, "input_serial": panel.input_settings.serial,
            "input_working": panel.input_settings.working, "input_notice": panel.input_settings.notice,
            "input_hosts": settings_hosts, "input_host_notice": panel.runtime_notice,
            "user": {
                "entries": entries, "page": page.index, "pages": page.pages, "matches": page.matches,
                "generation": user.dictionary.generation, "learning": user.dictionary.learning,
                "backups": user.dictionary.backups.iter().rev().take(48).collect::<Vec<_>>(),
                "recovery_required": user.dictionary.recovery_required, "working": user.working,
                "needs_refresh": user.needs_refresh, "notice": user.notice,
            },
            "resources": panel.dictionary_config, "resource_hosts": resource_hosts,
            "resource_notice": panel.dictionary_notice, "verified": verified,
            "verify_notice": panel.resource_notice, "resource_working": panel.dictionary_saving,
            "translation": panel.settings, "translation_serial": panel.settings_serial,
            "translation_notice": panel.error.as_deref().unwrap_or(&panel.notice),
            "credential": self.credential_status, "definition_source": self.current_source,
            "definition": { "text": panel.definitions.contents, "notice": panel.definitions.notice,
                "pending": panel.definitions.pending, "matches": panel.definitions.matches }
        })
    }
}

impl EntryAction {
    fn into_user_action(self) -> Result<UserAction, TranslationError> {
        Ok(match self {
            Self::Add { text, pinyin } => UserAction::Add { text, pinyin },
            Self::Update { id, text, pinyin } => UserAction::Update { id, text, pinyin },
            Self::Remove {
                id,
                confirmed: true,
            } => UserAction::Remove(id),
            Self::Enabled { id, enabled } => UserAction::SetEnabled { id, enabled },
            Self::Import { path } if absolute(&path) => UserAction::Import(path),
            Self::Export { path } if absolute(&path) => UserAction::Export(path),
            Self::Restore {
                backup,
                confirmed: true,
            } => UserAction::Recover(backup),
            Self::Learning { enabled } => UserAction::ChangeLearning(enabled),
            Self::ClearLearning { confirmed: true } => UserAction::ClearLearning,
            _ => return Err(TranslationError::InvalidConfig),
        })
    }
}

fn absolute(path: &Path) -> bool {
    path.is_absolute() && path.as_os_str().len() <= 4096
}

fn shortcut(text: &str) -> Result<Option<char>, TranslationError> {
    match text.as_bytes() {
        [] => Ok(None),
        [letter] if letter.is_ascii_alphabetic() => {
            Ok(Some(char::from(letter.to_ascii_uppercase())))
        }
        _ => Err(TranslationError::InvalidConfig),
    }
}
