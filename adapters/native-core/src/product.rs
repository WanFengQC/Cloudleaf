use crate::{Session, Text, boundary};
use cloudleaf_input::{InputConfig, InputEngine, LanguageSnapshot, SearchSnapshot};
use cloudleaf_settings::{
    InputPreferences, InputPreferencesRepository, InputSettingsStatus, LanguageResourceConfig,
    LanguageResourceIdentity, LanguageResourceManager, LanguageResourceRepository,
    ResourceAdmission, ResourceError, ResourceReceipt, ResourceState, RuntimeSettingsReason,
    RuntimeSettingsReceipt, RuntimeSettingsStatus, prepare_user_layer, product_search_config,
    startup_snapshot,
};
use cloudleaf_types::InputMode;
use cloudleaf_user::{ErrorKind, Store, UserDictionary};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    ptr,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const IDLE_HEARTBEAT: Duration = Duration::from_secs(4);
const USER_RECHECK_TICKS: u32 = 8;
const MAX_PATH: usize = 4096;
const MAX_INDEX_BYTES: usize = 128 * 1024 * 1024;
static NEXT_HOST: AtomicU64 = AtomicU64::new(1);
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
type Indexed = (Arc<SearchSnapshot>, Option<Arc<LanguageSnapshot>>);

struct Resource {
    base: Indexed,
    current: Indexed,
    identity: LanguageResourceIdentity,
    revision: u64,
    generation: u64,
    user_generation: Option<u64>,
    learning: bool,
}

impl Resource {
    fn startup() -> Arc<Self> {
        let startup = startup_snapshot();
        Arc::new(Self {
            base: (startup.clone(), None),
            current: (startup.clone(), None),
            identity: LanguageResourceIdentity::startup(startup, None),
            revision: 0,
            generation: 0,
            user_generation: None,
            learning: false,
        })
    }

    fn with_user(&self, user: &UserDictionary) -> Result<Self, &'static str> {
        let current = if user.generation() == 0 {
            self.base.clone()
        } else {
            prepare_user_layer(&self.base.0, self.base.1.as_ref(), user)?
        };
        let overlay = if Arc::ptr_eq(&self.base.0, &current.0) {
            0
        } else {
            current.0.incremental_estimated_bytes()
        };
        let size = self.base.0.estimated_bytes()
            + overlay
            + user.estimated_bytes()
            + current
                .1
                .as_ref()
                .map_or(0, |model| model.estimated_bytes());
        if size > MAX_INDEX_BYTES {
            return Err("用户词库与活动索引超出 128 MiB，保留旧资源");
        }
        Ok(Self {
            current,
            base: self.base.clone(),
            identity: self.identity.clone(),
            revision: self.revision,
            generation: self.generation.saturating_add(1),
            user_generation: Some(user.generation()),
            learning: user.learning_enabled(),
        })
    }
}

#[derive(Clone)]
struct Update {
    resource: Arc<Resource>,
    resource_state: ResourceState,
    resource_revision: u64,
    detail: &'static str,
    preferences: InputPreferences,
    settings_rejected: bool,
}

impl Update {
    fn startup() -> Self {
        Self {
            resource: Resource::startup(),
            resource_state: ResourceState::Preparing,
            resource_revision: 0,
            detail: "后台正在核验生产词库，暂用应急词典",
            preferences: InputPreferences::default(),
            settings_rejected: false,
        }
    }
}

struct Exchange {
    update: Mutex<Update>,
    active: Mutex<BTreeMap<u64, ActiveReceipt>>,
    stop: AtomicBool,
    verified_production: AtomicBool,
    #[cfg(unix)]
    definition_version: AtomicU64,
    #[cfg(test)]
    metrics: RuntimeMetrics,
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct RuntimeMetrics {
    pub poll_ticks: AtomicU64,
    pub settings_reads: AtomicU64,
    pub resource_reads: AtomicU64,
    pub user_reads: AtomicU64,
    pub receipt_writes: AtomicU64,
    pub settings_receipt_writes: AtomicU64,
}

#[derive(Clone)]
struct ActiveReceipt {
    resource: Weak<Resource>,
    resource_state: ResourceState,
    preferences: InputPreferences,
    pending_settings: u64,
    settings_state: u32,
}

struct Host {
    exchange: Arc<Exchange>,
    worker: Option<JoinHandle<()>>,
    #[cfg(unix)]
    directory: PathBuf,
    #[cfg(unix)]
    translation: crate::translation::Slot,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.exchange.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            // 运行时销毁只在插件卸载时等待，不能让代码先于后台线程离开模块。
            let _ = worker.join();
        }
    }
}

pub struct Runtime(Arc<Host>);

pub(super) struct Active {
    session_id: u64,
    host: Arc<Host>,
    resource: Arc<Resource>,
    preferences: InputPreferences,
    resource_state: ResourceState,
    resource_revision: u64,
    settings_revision: u64,
    settings_state: u32,
    detail: &'static str,
}

impl Drop for Active {
    fn drop(&mut self) {
        // 会话退出时移除自有槽位，避免已销毁会话的旧状态继续污染回执聚合。
        if let Ok(mut map) = self.host.exchange.active.lock() {
            map.remove(&self.session_id);
        }
    }
}

impl Active {
    fn inherit(host: Arc<Host>) -> (Self, Option<InputPreferences>) {
        // 仅读取后台已发布到内存中的最新快照（无磁盘 I/O，不阻塞焦点回调）。
        let current = host
            .exchange
            .update
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| Update::startup());
        let session_id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let initial_preferences = if current.settings_rejected {
            None
        } else {
            Some(current.preferences.clone())
        };
        let active = Self {
            session_id,
            host,
            resource: current.resource,
            preferences: InputPreferences::default(),
            resource_state: current.resource_state,
            resource_revision: current.resource_revision,
            settings_revision: current.preferences.revision,
            settings_state: if current.settings_rejected { 3 } else { 1 },
            detail: current.detail,
        };
        (active, initial_preferences)
    }

    fn publish_active_slot(&self) {
        if let Ok(mut mailbox) = self.host.exchange.active.try_lock() {
            mailbox.insert(
                self.session_id,
                ActiveReceipt {
                    resource: Arc::downgrade(&self.resource),
                    resource_state: self.resource_state,
                    preferences: self.preferences.clone(),
                    pending_settings: self.settings_revision,
                    settings_state: self.settings_state,
                },
            );
        }
    }

    pub(super) fn resource_generation(&self) -> u64 {
        self.resource.generation
    }

    #[cfg(unix)]
    pub(super) fn input_settings_revision(&self) -> u64 {
        self.preferences.revision
    }

    #[cfg(unix)]
    pub(super) fn translation_shortcut(&self, letter: char) -> u32 {
        let shortcuts = self.preferences.translation_shortcuts;
        match Some(letter.to_ascii_uppercase()) {
            key if shortcuts.candidate == key => 1,
            key if shortcuts.selection == key => 2,
            _ => 0,
        }
    }

    pub(super) fn annotations(&self) -> bool {
        self.preferences.candidate_annotations
    }

    #[cfg(unix)]
    pub(super) fn configuration_directory(&self) -> &std::path::Path {
        &self.host.directory
    }

    #[cfg(unix)]
    pub(super) fn definitions(&self) -> bool {
        self.preferences.candidate_definitions
    }

    #[cfg(unix)]
    pub(super) fn definition_version(&self) -> Option<u64> {
        let current = self
            .host
            .exchange
            .definition_version
            .load(Ordering::Acquire);
        (self.definitions() && current != u64::MAX).then_some(current)
    }

    #[cfg(unix)]
    pub(super) fn translation(&self) -> &crate::translation::Slot {
        &self.host.translation
    }

    fn poll(&mut self, engine: &mut InputEngine) -> bool {
        let Ok(update) = self
            .host
            .exchange
            .update
            .try_lock()
            .map(|current| current.clone())
        else {
            return false;
        };
        let previous = (
            self.resource_state,
            self.resource_revision,
            self.settings_revision,
            self.settings_state,
            self.detail,
        );
        let mut modified = false;
        let idle = engine.idle_for_preferences();
        let needs_resource = update.resource.generation != self.resource.generation;
        let needs_settings = update.preferences != self.preferences;
        self.resource_revision = update.resource_revision;
        self.settings_revision = update.preferences.revision;
        self.resource_state = update.resource_state;
        self.detail = update.detail;
        self.settings_state = if update.settings_rejected { 3 } else { 1 };
        if needs_settings && !update.settings_rejected {
            if idle {
                let settings = &update.preferences;
                match engine.prepare_idle_preferences_with_punctuation(
                    settings.input_config(),
                    settings.scheme_config(),
                    settings.mixed_input,
                    settings.punctuation_mode(),
                ) {
                    Ok(prepared) => {
                        prepared.apply();
                        self.preferences = update.preferences;
                        modified = true;
                    }
                    Err(_) => self.settings_state = 3,
                }
            } else {
                self.settings_state = 2;
            }
        }
        if needs_resource {
            if idle {
                match engine.prepare_idle_resources(
                    update.resource.current.0.clone(),
                    update.resource.current.1.clone(),
                ) {
                    Ok(prepared) => {
                        prepared.apply();
                        self.resource = update.resource;
                        modified = true;
                    }
                    Err(_) => {
                        self.resource_state = ResourceState::Rejected;
                        self.detail = "当前输入会话拒绝新索引，保留旧资源";
                    }
                }
            } else {
                self.resource_state = ResourceState::Deferred;
                self.detail = "等待组合与提交收尾，仍使用活动词库";
            }
        }
        self.publish_active_slot();
        modified
            || previous
                != (
                    self.resource_state,
                    self.resource_revision,
                    self.settings_revision,
                    self.settings_state,
                    self.detail,
                )
    }
}

#[repr(C)]
pub struct Status {
    pub settings_revision: u64,
    pub desired_settings_revision: u64,
    pub resource_revision: u64,
    pub desired_resource_revision: u64,
    pub resource_generation: u64,
    pub user_generation: u64,
    pub resource_state: u32,
    pub settings_state: u32,
    pub mode: u32,
    pub flags: u32,
    pub resource_sha256: Text,
    pub detail: Text,
}

impl Status {
    const NONE: Self = Self {
        settings_revision: 0,
        desired_settings_revision: 0,
        resource_revision: 0,
        desired_resource_revision: 0,
        resource_generation: 0,
        user_generation: 0,
        resource_state: 0,
        settings_state: 0,
        mode: 0,
        flags: 0,
        resource_sha256: Text::EMPTY,
        detail: Text::EMPTY,
    };
}

/// # Safety
/// 非空视图必须指向对应长度的可读字节，调用返回后不再借用。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_runtime_new(config: Text, users: Text) -> *mut Runtime {
    boundary(ptr::null_mut(), || {
        let (Some(config), Some(users)) = (unsafe { path(config) }, unsafe { path(users) }) else {
            return ptr::null_mut();
        };
        let exchange = Arc::new(Exchange {
            update: Mutex::new(Update::startup()),
            active: Mutex::new(BTreeMap::new()),
            stop: AtomicBool::new(false),
            verified_production: AtomicBool::new(false),
            #[cfg(unix)]
            definition_version: AtomicU64::new(0),
            #[cfg(test)]
            metrics: RuntimeMetrics::default(),
        });
        let shared = exchange.clone();
        #[cfg(unix)]
        let directory = config.clone();
        let Ok(worker) = thread::Builder::new()
            .name("cloudleaf-native-resources".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || Watch::new(config, users).run(&shared))
        else {
            return ptr::null_mut();
        };
        Box::into_raw(Box::new(Runtime(Arc::new(Host {
            exchange,
            worker: Some(worker),
            #[cfg(unix)]
            directory,
            #[cfg(unix)]
            translation: crate::translation::Slot::default(),
        }))))
    })
}

unsafe fn path(view: Text) -> Option<PathBuf> {
    if view.bytes.is_null() || !(1..=MAX_PATH).contains(&view.length) {
        return None;
    }
    let text =
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(view.bytes, view.length) }).ok()?;
    let value = PathBuf::from(text);
    (value.is_absolute() && !text.contains('\0')).then_some(value)
}

/// # Safety
/// 非空句柄必须有效，且只能释放一次。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_runtime_free(runtime: *mut Runtime) {
    boundary((), || {
        if !runtime.is_null() {
            drop(unsafe { Box::from_raw(runtime) });
        }
    });
}

/// # Safety
/// 非空运行时句柄必须有效。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_open(runtime: *const Runtime) -> *mut Session {
    boundary(ptr::null_mut(), || {
        let Some(runtime) = (unsafe { runtime.as_ref() }) else {
            return ptr::null_mut();
        };
        let (mut active, initial_preferences) = Active::inherit(runtime.0.clone());
        let Ok(mut engine) = InputEngine::with_search(
            active.resource.current.0.clone(),
            product_search_config(),
            InputConfig::default(),
        ) else {
            return ptr::null_mut();
        };
        if let Some(language) = active.resource.current.1.clone()
            && let Ok(prepared) =
                engine.prepare_idle_resources(active.resource.current.0.clone(), Some(language))
        {
            prepared.apply();
        }
        if let Some(settings) = initial_preferences {
            match engine.prepare_idle_preferences_with_punctuation(
                settings.input_config(),
                settings.scheme_config(),
                settings.mixed_input,
                settings.punctuation_mode(),
            ) {
                Ok(prepared) => {
                    prepared.apply();
                    active.preferences = settings;
                }
                Err(_) => active.settings_state = 3,
            }
        }
        active.publish_active_slot();
        let frame = engine.frame();
        Box::into_raw(Box::new(Session {
            engine,
            frame,
            product: Some(active),
            pending: None,
            delivered: String::new(),
            transaction: crate::transaction::State::default(),
            #[cfg(unix)]
            task: None,
        }))
    })
}

/// # Safety
/// 非空句柄必须有效并由当前线程独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_poll(session: *mut Session) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        let Some(active) = session.product.as_mut() else {
            return 0;
        };
        if !active.poll(&mut session.engine) {
            return 0;
        }
        if session.frame.revision != session.engine.revision() {
            session.frame = session.engine.frame();
            #[cfg(unix)]
            {
                session.task = None;
            }
        }
        1
    })
}

/// # Safety
/// 非空句柄必须有效。借用视图在下一次会话修改前复制。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_status(session: *const Session) -> Status {
    boundary(Status::NONE, || {
        let Some(session) = (unsafe { session.as_ref() }) else {
            return Status::NONE;
        };
        let Some(active) = &session.product else {
            return Status::NONE;
        };
        let resource = &active.resource;
        Status {
            settings_revision: active.preferences.revision,
            desired_settings_revision: active.settings_revision,
            resource_revision: resource.revision,
            desired_resource_revision: active.resource_revision,
            resource_generation: resource.generation,
            user_generation: resource.user_generation.unwrap_or_default(),
            resource_state: match active.resource_state {
                ResourceState::Preparing | ResourceState::Prepared => 1,
                ResourceState::StartupFallback => 2,
                ResourceState::Applied => 3,
                ResourceState::Deferred => 4,
                ResourceState::Rejected => 5,
                ResourceState::ReloadRequired => 6,
                ResourceState::Recovered => 7,
            },
            settings_state: active.settings_state,
            mode: u32::from(session.frame.mode == InputMode::English),
            flags: u32::from(active.preferences.candidate_annotations)
                | (u32::from(active.preferences.candidate_definitions) << 1)
                | (u32::from(resource.learning) << 2)
                | (u32::from(resource.identity.supplement.is_some()) << 3),
            resource_sha256: Text::view(&resource.identity.snapshot_sha256),
            detail: Text::view(active.detail),
        }
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DirectoryStamp {
    entries: Vec<(String, u64, Option<SystemTime>)>,
}

fn scan_directory_stamp(path: &std::path::Path) -> Option<DirectoryStamp> {
    let read = fs::read_dir(path).ok()?;
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().ok();
        let len = meta.as_ref().map_or(0, fs::Metadata::len);
        let modified = meta.and_then(|m| m.modified().ok());
        entries.push((name, len, modified));
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Some(DirectoryStamp { entries })
}

struct Watch {
    config: PathBuf,
    users: PathBuf,
    host_id: String,
    update: Update,
    desired: Option<LanguageResourceConfig>,
    latest_index: Weak<SearchSnapshot>,
    last_receipt: Option<(ResourceReceipt, Instant)>,
    last_settings: Option<(RuntimeSettingsReceipt, Instant)>,
    last_user_stamp: Option<Option<DirectoryStamp>>,
    user_recheck_countdown: u32,
    #[cfg(unix)]
    definition_config: Option<Vec<u8>>,
    #[cfg(unix)]
    definition_version: u64,
}

impl Watch {
    fn new(config: PathBuf, users: PathBuf) -> Self {
        let start = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = NEXT_HOST.fetch_add(1, Ordering::Relaxed);
        Self {
            config,
            users,
            host_id: format!("native-{}-{start}-{id}", std::process::id()),
            update: Update::startup(),
            desired: None,
            latest_index: Weak::new(),
            last_receipt: None,
            last_settings: None,
            last_user_stamp: None,
            user_recheck_countdown: 0,
            #[cfg(unix)]
            definition_config: None,
            #[cfg(unix)]
            definition_version: 0,
        }
    }

    fn run(mut self, exchange: &Exchange) {
        let repository = LanguageResourceRepository::new(self.config.clone());
        let settings = InputPreferencesRepository::new(self.config.clone());
        while !exchange.stop.load(Ordering::Acquire) {
            #[cfg(test)]
            exchange.metrics.poll_ticks.fetch_add(1, Ordering::Relaxed);
            self.read_preferences(&settings, exchange);
            #[cfg(unix)]
            self.read_definition_config(exchange);
            self.read_resources(&repository, exchange);
            self.read_users(exchange);
            if let Ok(mut slot) = exchange.update.lock() {
                *slot = self.update.clone();
            }
            self.publish(&repository, exchange);
            thread::park_timeout(POLL_INTERVAL);
        }
        repository.remove_receipt(&self.host_id);
        RuntimeSettingsReceipt::remove(&self.config, &self.host_id);
    }

    #[cfg(unix)]
    fn read_definition_config(&mut self, exchange: &Exchange) {
        let path = self
            .config
            .join(cloudleaf_settings::CANDIDATE_DEFINITIONS_FILE);
        let current = cloudleaf_settings::read_bounded(&path, 32 * 1024).ok();
        if current != self.definition_config {
            self.definition_config = current;
            self.definition_version = self.definition_version.saturating_add(1);
        }
        exchange.definition_version.store(
            if self.update.preferences.candidate_definitions {
                self.definition_version
            } else {
                u64::MAX
            },
            Ordering::Release,
        );
    }

    fn read_preferences(
        &mut self,
        repository: &InputPreferencesRepository,
        #[cfg_attr(not(test), allow(unused_variables))] exchange: &Exchange,
    ) {
        #[cfg(test)]
        exchange
            .metrics
            .settings_reads
            .fetch_add(1, Ordering::Relaxed);
        self.update.settings_rejected = match repository.load() {
            Ok(loaded) if loaded.status == InputSettingsStatus::Current => {
                let active = &self.update.preferences;
                if loaded.settings.revision > active.revision {
                    self.update.preferences = loaded.settings;
                    false
                } else {
                    loaded.settings != *active
                }
            }
            Ok(loaded) if loaded.status == InputSettingsStatus::DefaultMissing => {
                self.update.preferences != InputPreferences::default()
            }
            _ => true,
        };
    }

    fn read_resources(&mut self, repo: &LanguageResourceRepository, exchange: &Exchange) {
        #[cfg(test)]
        exchange
            .metrics
            .resource_reads
            .fetch_add(1, Ordering::Relaxed);
        let Ok(desired) = repo.load() else {
            self.set_status(ResourceState::Rejected, "资源设置无法验证，保留当前索引");
            return;
        };
        if let Some(previous) = &self.desired {
            if previous == &desired {
                return;
            }
            if desired.revision <= previous.revision {
                self.set_status(ResourceState::Rejected, "资源配置代次已退回或同代内容不同");
                return;
            }
        }
        let same_index = self.desired.as_ref().is_some_and(|previous| {
            previous.base == desired.base
                && previous.supplement_enabled == desired.supplement_enabled
                && (!desired.supplement_enabled || previous.supplement == desired.supplement)
                && self.update.resource_state == ResourceState::Applied
        });
        self.update.resource_revision = desired.revision;
        if same_index {
            let resource = Resource {
                revision: desired.revision,
                generation: self.update.resource.generation.saturating_add(1),
                ..self.copy_resource()
            };
            self.update.resource = Arc::new(resource);
            self.desired = Some(desired);
            return;
        }
        if desired.base.is_some() && self.latest_index.strong_count() > 0 {
            self.desired = Some(desired);
            self.set_status(
                ResourceState::ReloadRequired,
                "保留当前索引。保存配置后重载宿主才能申请另一份大型索引",
            );
            return;
        }
        let user = match self.load_user(exchange) {
            Ok(user) => user,
            Err(error) => {
                if error.kind == ErrorKind::Busy {
                    self.set_status(ResourceState::Deferred, "用户词库写入中，保留当前索引");
                } else {
                    self.set_status(ResourceState::Rejected, "用户词库无法验证，保留当前索引");
                }
                return;
            }
        };
        let last_desired = self.desired.replace(desired.clone());
        self.set_status(ResourceState::Preparing, "后台正在核验与索引目标词库");
        if let Ok(mut slot) = exchange.update.lock() {
            *slot = self.update.clone();
        }
        let startup = startup_snapshot();
        let manager = LanguageResourceManager;
        let candidate = manager.prepare(&desired, startup, None);
        if repo.load().as_ref() != Ok(&desired) {
            self.desired = last_desired;
            return;
        }
        match candidate {
            Ok(prepared) => self.apply_resource(prepared, desired.revision, false, &user, exchange),
            Err(error) => {
                let fallback = (!self.approved())
                    .then(|| desired.previous_verified_base())
                    .flatten();
                if let Some(fallback) = fallback
                    && let Ok(prepared) = manager.prepare(&fallback, startup, None)
                {
                    self.apply_resource(prepared, desired.revision, true, &user, exchange);
                } else {
                    self.set_status(ResourceState::Rejected, resource_error(error));
                }
            }
        }
    }

    fn apply_resource(
        &mut self,
        prepared: cloudleaf_settings::PreparedLanguageResources,
        revision: u64,
        recovered: bool,
        user: &UserDictionary,
        exchange: &Exchange,
    ) {
        if prepared.snapshot.estimated_bytes() > MAX_INDEX_BYTES {
            self.set_status(
                ResourceState::ReloadRequired,
                "目标索引超过 128 MiB，保留现有资源",
            );
            return;
        }
        let base = (prepared.snapshot, prepared.language);
        let approved = prepared.identity.base.admission == ResourceAdmission::ApprovedSource;
        // 一旦生产词库已核验生效，不允许非预期地把运行时覆盖回 64 条应急词典。
        if !approved && exchange.verified_production.load(Ordering::Acquire) {
            self.set_status(
                ResourceState::ReloadRequired,
                "已加载生产词库，切回应急词典需重载宿主",
            );
            return;
        }
        let staged = Resource {
            current: base.clone(),
            base,
            identity: prepared.identity,
            revision: if recovered { 0 } else { revision },
            generation: self.update.resource.generation,
            user_generation: None,
            learning: false,
        };
        let candidate = match staged.with_user(user) {
            Ok(candidate) => candidate,
            Err(error) => {
                self.set_status(ResourceState::Rejected, error);
                return;
            }
        };
        if approved {
            self.latest_index = Arc::downgrade(&candidate.base.0);
            exchange.verified_production.store(true, Ordering::Release);
        }
        self.update.resource = Arc::new(candidate);
        self.set_status(
            if recovered {
                ResourceState::Recovered
            } else if approved {
                ResourceState::Applied
            } else {
                ResourceState::StartupFallback
            },
            if recovered {
                "目标资源校验失败，已恢复可验证的前一基础词库"
            } else if approved {
                "已核验生产来源"
            } else {
                "未选择生产基础词库，使用内嵌应急词典"
            },
        );
    }

    fn copy_resource(&self) -> Resource {
        let resource = &self.update.resource;
        Resource {
            current: resource.current.clone(),
            base: resource.base.clone(),
            identity: resource.identity.clone(),
            revision: resource.revision,
            generation: resource.generation,
            user_generation: resource.user_generation,
            learning: resource.learning,
        }
    }

    fn approved(&self) -> bool {
        self.update.resource.identity.base.admission == ResourceAdmission::ApprovedSource
    }

    fn read_users(&mut self, exchange: &Exchange) {
        // 先检查用户词库目录元数据，无变化时按周期复核，避免每 250ms 无条件全量读盘与重算 SHA-256。
        let stamp = scan_directory_stamp(&self.users);
        let unchanged = self.last_user_stamp.as_ref() == Some(&stamp);
        if unchanged && self.user_recheck_countdown > 0 {
            self.user_recheck_countdown -= 1;
            return;
        }
        self.last_user_stamp = Some(stamp);
        self.user_recheck_countdown = USER_RECHECK_TICKS;
        match self.load_user(exchange) {
            Ok(user) if self.update.resource.user_generation != Some(user.generation()) => {
                match self.update.resource.with_user(&user) {
                    Ok(resource) => self.update.resource = Arc::new(resource),
                    Err(error) => self.set_status(ResourceState::Rejected, error),
                }
            }
            Err(error) => {
                // 出错或忙时清空元数据缓存，确保锁释放或修复后在下一周期立即重检。
                self.last_user_stamp = None;
                if error.kind != ErrorKind::Busy {
                    self.set_status(ResourceState::Rejected, "用户词库无法验证，保留当前数据");
                }
            }
            _ => (),
        }
    }

    fn load_user(
        &self,
        #[cfg_attr(not(test), allow(unused_variables))] exchange: &Exchange,
    ) -> cloudleaf_user::Result<UserDictionary> {
        #[cfg(test)]
        exchange.metrics.user_reads.fetch_add(1, Ordering::Relaxed);
        Store::open(self.users.clone()).and_then(|mut store| store.load())
    }

    fn set_status(&mut self, state: ResourceState, detail: &'static str) {
        self.update.resource_state = state;
        self.update.detail = detail;
    }

    fn publish(&mut self, repository: &LanguageResourceRepository, exchange: &Exchange) {
        let entries: Vec<ActiveReceipt> = exchange
            .active
            .lock()
            .ok()
            .map(|map| map.values().cloned().collect())
            .unwrap_or_default();
        if entries.is_empty() {
            return;
        }
        // 多会话聚合：先收齐仍持有有效资源快照的存活会话，避免某一会话轮询覆盖另一会话的等待/拒绝状态。
        let live: Vec<(ActiveReceipt, Arc<Resource>)> = entries
            .into_iter()
            .filter_map(|entry| entry.resource.upgrade().map(|resource| (entry, resource)))
            .collect();
        if live.is_empty() {
            return;
        }
        let (resource_entry, resource) = select_resource_receipt(&live);
        let receipt = ResourceReceipt {
            host_id: self.host_id.clone(),
            process_id: std::process::id(),
            configuration_directory: Some(self.config.clone()),
            user_directory: Some(self.users.clone()),
            desired_revision: self.update.resource_revision,
            active_revision: resource.revision,
            generation: resource.generation,
            active: resource.identity.clone(),
            user_generation: resource.user_generation,
            user_error: None,
            state: resource_entry.resource_state,
            error: Some(self.update.detail.to_owned()),
        };
        if self
            .last_receipt
            .as_ref()
            .is_none_or(|(old, last)| old != &receipt || last.elapsed() >= IDLE_HEARTBEAT)
            && repository.publish_receipt(&receipt).is_ok()
        {
            #[cfg(test)]
            exchange
                .metrics
                .receipt_writes
                .fetch_add(1, Ordering::Relaxed);
            self.last_receipt = Some((receipt, Instant::now()));
        }
        let (settings_entry, settings_resource) = select_settings_receipt(&live);
        let (status, reason) = match settings_entry.settings_state {
            2 => (
                RuntimeSettingsStatus::Deferred,
                Some(RuntimeSettingsReason::CompositionOrCommit),
            ),
            3 => (
                RuntimeSettingsStatus::Rejected,
                Some(RuntimeSettingsReason::InvalidFile),
            ),
            _ => (RuntimeSettingsStatus::Applied, None),
        };
        let settings = RuntimeSettingsReceipt {
            host_id: self.host_id.clone(),
            process_id: std::process::id(),
            configuration_directory: Some(self.config.clone()),
            generation: settings_entry.preferences.revision,
            pending_revision: (settings_entry.pending_settings
                != settings_entry.preferences.revision)
                .then_some(settings_entry.pending_settings),
            active: settings_entry.preferences.clone(),
            dictionary_version: Some(settings_resource.identity.snapshot_sha256.clone()),
            status,
            reason,
            updated_at_ms: 0,
        };
        if self
            .last_settings
            .as_ref()
            .is_none_or(|(old, last)| old != &settings || last.elapsed() >= IDLE_HEARTBEAT)
            && settings.clone().publish(&self.config).is_ok()
        {
            #[cfg(test)]
            exchange
                .metrics
                .settings_receipt_writes
                .fetch_add(1, Ordering::Relaxed);
            self.last_settings = Some((settings, Instant::now()));
        }
    }
}

fn select_resource_receipt(
    live: &[(ActiveReceipt, Arc<Resource>)],
) -> (&ActiveReceipt, &Arc<Resource>) {
    // 优先级：存在阻塞于组合/提交的 Deferred 会话 > ReloadRequired/Rejected > 最高资源代次会话。
    if let Some((entry, resource)) = live
        .iter()
        .filter(|(entry, _)| entry.resource_state == ResourceState::Deferred)
        .min_by_key(|(_, resource)| resource.generation)
    {
        return (entry, resource);
    }
    if let Some((entry, resource)) = live.iter().find(|(entry, _)| {
        matches!(
            entry.resource_state,
            ResourceState::ReloadRequired | ResourceState::Rejected
        )
    }) {
        return (entry, resource);
    }
    live.iter()
        .max_by_key(|(_, resource)| resource.generation)
        .map(|(entry, resource)| (entry, resource))
        .expect("调用方已确认存活列表非空")
}

fn select_settings_receipt(
    live: &[(ActiveReceipt, Arc<Resource>)],
) -> (&ActiveReceipt, &Arc<Resource>) {
    // 优先级：存在被拒绝的会话 > 存在延迟等待应用的会话 > 最高已生效配置修订。
    if let Some((entry, resource)) = live.iter().find(|(entry, _)| entry.settings_state == 3) {
        return (entry, resource);
    }
    if let Some((entry, resource)) = live
        .iter()
        .filter(|(entry, _)| entry.settings_state == 2)
        .min_by_key(|(entry, _)| entry.preferences.revision)
    {
        return (entry, resource);
    }
    live.iter()
        .max_by_key(|(entry, _)| entry.preferences.revision)
        .map(|(entry, resource)| (entry, resource))
        .expect("调用方已确认存活列表非空")
}

#[cfg(test)]
pub(super) fn runtime_metrics(runtime: *const Runtime) -> (u64, u64, u64, u64, u64, u64) {
    let runtime = unsafe { runtime.as_ref() }.expect("测试运行时句柄必须有效");
    let m = &runtime.0.exchange.metrics;
    (
        m.poll_ticks.load(Ordering::Relaxed),
        m.settings_reads.load(Ordering::Relaxed),
        m.resource_reads.load(Ordering::Relaxed),
        m.user_reads.load(Ordering::Relaxed),
        m.receipt_writes.load(Ordering::Relaxed),
        m.settings_receipt_writes.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
pub(super) fn snapshot_arc_ptr_and_strong_count(session: *const Session) -> (usize, usize) {
    let session = unsafe { session.as_ref() }.expect("测试会话句柄必须有效");
    let snapshot = session.engine.search_resources().unwrap().0;
    (
        Arc::as_ptr(&snapshot) as usize,
        Arc::strong_count(&snapshot),
    )
}

fn resource_error(error: ResourceError) -> &'static str {
    match error {
        ResourceError::MissingResource => "找不到选定生产词库，保留活动资源",
        ResourceError::Io => "无法读取选定词库，保留活动资源",
        ResourceError::VerifyResource => "词库 SHA-256 或格式校验失败，保留活动资源",
        ResourceError::Capacity => "词库超出装载容量，保留活动资源",
        _ => "资源选择无法核验，保留活动资源",
    }
}
