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
const MAX_PATH: usize = 4096;
const MAX_INDEX_BYTES: usize = 128 * 1024 * 1024;
static NEXT_HOST: AtomicU64 = AtomicU64::new(1);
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
    active: Mutex<Option<ActiveReceipt>>,
    stop: AtomicBool,
    #[cfg(unix)]
    definition_version: AtomicU64,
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
    host: Arc<Host>,
    resource: Arc<Resource>,
    preferences: InputPreferences,
    resource_state: ResourceState,
    resource_revision: u64,
    settings_revision: u64,
    settings_state: u32,
    detail: &'static str,
}

impl Active {
    fn new(host: Arc<Host>) -> Self {
        let start = Update::startup();
        Self {
            host,
            resource: start.resource,
            preferences: start.preferences,
            resource_state: start.resource_state,
            resource_revision: 0,
            settings_revision: 0,
            settings_state: 1,
            detail: start.detail,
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
        if let Ok(mut mailbox) = self.host.exchange.active.try_lock() {
            *mailbox = Some(ActiveReceipt {
                resource: Arc::downgrade(&self.resource),
                resource_state: self.resource_state,
                preferences: self.preferences.clone(),
                pending_settings: self.settings_revision,
                settings_state: self.settings_state,
            });
        }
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
            active: Mutex::new(None),
            stop: AtomicBool::new(false),
            #[cfg(unix)]
            definition_version: AtomicU64::new(0),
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
        let active = Active::new(runtime.0.clone());
        let Ok(engine) = InputEngine::with_search(
            active.resource.current.0.clone(),
            product_search_config(),
            InputConfig::default(),
        ) else {
            return ptr::null_mut();
        };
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

struct Watch {
    config: PathBuf,
    users: PathBuf,
    host_id: String,
    update: Update,
    desired: Option<LanguageResourceConfig>,
    latest_index: Weak<SearchSnapshot>,
    last_receipt: Option<(ResourceReceipt, Instant)>,
    last_settings: Option<(RuntimeSettingsReceipt, Instant)>,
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
            self.read_preferences(&settings);
            #[cfg(unix)]
            self.read_definition_config(exchange);
            self.read_resources(&repository, exchange);
            self.read_users();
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

    fn read_preferences(&mut self, repository: &InputPreferencesRepository) {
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
        let user = match self.load_user() {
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
            Ok(prepared) => self.apply_resource(prepared, desired.revision, false, &user),
            Err(error) => {
                let fallback = (!self.approved())
                    .then(|| desired.previous_verified_base())
                    .flatten();
                if let Some(fallback) = fallback
                    && let Ok(prepared) = manager.prepare(&fallback, startup, None)
                {
                    self.apply_resource(prepared, desired.revision, true, &user);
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

    fn read_users(&mut self) {
        match self.load_user() {
            Ok(user) if self.update.resource.user_generation != Some(user.generation()) => {
                match self.update.resource.with_user(&user) {
                    Ok(resource) => self.update.resource = Arc::new(resource),
                    Err(error) => self.set_status(ResourceState::Rejected, error),
                }
            }
            Err(error) if error.kind != ErrorKind::Busy => {
                self.set_status(ResourceState::Rejected, "用户词库无法验证，保留当前数据");
            }
            _ => (),
        }
    }

    fn load_user(&self) -> cloudleaf_user::Result<UserDictionary> {
        Store::open(self.users.clone()).and_then(|mut store| store.load())
    }

    fn set_status(&mut self, state: ResourceState, detail: &'static str) {
        self.update.resource_state = state;
        self.update.detail = detail;
    }

    fn publish(&mut self, repository: &LanguageResourceRepository, exchange: &Exchange) {
        let Some(active) = exchange.active.lock().ok().and_then(|slot| slot.clone()) else {
            return;
        };
        let Some(resource) = active.resource.upgrade() else {
            return;
        };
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
            state: active.resource_state,
            error: Some(self.update.detail.to_owned()),
        };
        if self
            .last_receipt
            .as_ref()
            .is_none_or(|(old, last)| old != &receipt || last.elapsed() >= Duration::from_secs(2))
            && repository.publish_receipt(&receipt).is_ok()
        {
            self.last_receipt = Some((receipt, Instant::now()));
        }
        let (status, reason) = match active.settings_state {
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
            generation: active.preferences.revision,
            pending_revision: (active.pending_settings != active.preferences.revision)
                .then_some(active.pending_settings),
            active: active.preferences,
            dictionary_version: Some(resource.identity.snapshot_sha256.clone()),
            status,
            reason,
            updated_at_ms: 0,
        };
        if self
            .last_settings
            .as_ref()
            .is_none_or(|(old, last)| old != &settings || last.elapsed() >= Duration::from_secs(2))
            && settings.clone().publish(&self.config).is_ok()
        {
            self.last_settings = Some((settings, Instant::now()));
        }
    }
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
