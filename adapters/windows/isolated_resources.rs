//! 词典配置与索引由后台准备，输入宿主只接收已验证的不可变快照。
use super::{Host, InputFrame, LocalHost, budget, user_worker};
use crate::native::owner_cleanup::OwnerThreadProof;
use cloudleaf_input::{LanguageSnapshot, SearchCapacityBounds, SearchSnapshot};
use cloudleaf_settings::{
    LanguageResourceConfig, LanguageResourceIdentity, LanguageResourceManager,
    LanguageResourceRepository, PreparedLanguageResources, ResourceAdmission, ResourceReceipt,
    ResourceState,
};
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Resources = (Arc<SearchSnapshot>, Option<Arc<LanguageSnapshot>>);
type Reservation = Arc<budget::Reservation>;
type Retired = (
    Resources,
    Option<user_worker::Prepared>,
    Option<Reservation>,
);
type CheckedResources = (Box<PreparedLanguageResources>, Option<Reservation>);
static NATIVE_PREPARATION: Mutex<Vec<CachedIndex>> = Mutex::new(Vec::new());

#[derive(PartialEq, Eq)]
struct IndexKey {
    startup_base: String,
    startup_model: Option<String>,
    selected_base: Option<String>,
    enabled_supplement: Option<String>,
}

impl IndexKey {
    fn new(config: &cloudleaf_settings::LanguageResourceConfig, startup: &Resources) -> Self {
        Self {
            startup_base: startup.0.version().into(),
            startup_model: startup.1.as_ref().map(|model| model.version().into()),
            selected_base: config
                .base
                .as_ref()
                .map(|artifact| artifact.sha256().into()),
            enabled_supplement: config
                .supplement
                .as_ref()
                .filter(|_| config.supplement_enabled)
                .map(|artifact| artifact.sha256().into()),
        }
    }
}

struct CachedIndex {
    key: IndexKey,
    snapshot: Weak<SearchSnapshot>,
    language: Option<Weak<LanguageSnapshot>>,
    identity: LanguageResourceIdentity,
    reservation: Weak<budget::Reservation>,
}

impl CachedIndex {
    fn get(&self) -> Option<CheckedResources> {
        let language = match &self.language {
            Some(model) => Some(model.upgrade()?),
            None => None,
        };
        Some((
            Box::new(PreparedLanguageResources {
                snapshot: self.snapshot.upgrade()?,
                language,
                identity: self.identity.clone(),
            }),
            Some(self.reservation.upgrade()?),
        ))
    }
}

enum Update {
    Preparing(u64),
    Ready(
        u64,
        Result<(CheckedResources, Option<String>), PrepareFailure>,
    ),
    Invalid(String),
}

enum PrepareFailure {
    Unavailable(String),
    ReloadRequired(String),
}

#[derive(Default)]
struct Exchange {
    stopped: AtomicBool,
    production_active: AtomicBool,
    incoming: Mutex<Option<Update>>,
    outgoing: Mutex<Option<ResourceReceipt>>,
    retired: Mutex<Vec<Retired>>,
}

static NEXT_HOST: AtomicU64 = AtomicU64::new(1);

pub(in crate::native::session) struct Runtime {
    exchange: Arc<Exchange>,
    worker: Option<JoinHandle<()>>,
    receipt: ResourceReceipt,
    bound: SearchCapacityBounds,
    dirty: bool,
    owner_heartbeat: Option<Instant>,
    retire: Vec<Retired>,
    pub(in crate::native::session) current: Resources,
    pub(in crate::native::session) pending: Option<(u64, PreparedLanguageResources)>,
    pending_reservation: Option<Reservation>,
    active_reservation: Option<Reservation>,
    pending_recovery: Option<String>,
}

impl Runtime {
    pub(in crate::native::session) fn start(
        directory: PathBuf,
        local: &LocalHost,
    ) -> io::Result<Self> {
        let host_id = format!(
            "{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            NEXT_HOST.fetch_add(1, Ordering::Relaxed)
        );
        Self::start_host(directory, &local.host, host_id, None, None)
    }

    pub(in crate::native::session) fn start_host(
        directory: PathBuf,
        host: &Host,
        host_id: String,
        user_directory: Option<PathBuf>,
        owner: Option<Arc<OwnerThreadProof>>,
    ) -> io::Result<Self> {
        let engine = host.engine.borrow();
        let (base, language) = engine.search_resources().expect("宿主已经建立搜索资源");
        let bound = host.search_resource_bounds.expect("宿主已有容量契约");
        let active = LanguageResourceIdentity::startup(&base, language.as_deref());
        let configuration_directory = user_directory.as_ref().map(|_| directory.clone());
        let exchange = Arc::new(Exchange::default());
        let unregistered = active.base.admission == ResourceAdmission::StartupUnregistered;
        exchange
            .production_active
            .store(!unregistered, Ordering::Release);
        let background = exchange.clone();
        let initial = (base.clone(), language.clone());
        let worker_host = host_id.clone();
        let native = owner.is_some();
        let worker = thread::Builder::new()
            .name("cloudleaf-language-resources".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || watch(directory, initial, background, worker_host, owner))?;
        Ok(Self {
            exchange,
            worker: Some(worker),
            receipt: ResourceReceipt {
                host_id,
                process_id: std::process::id(),
                configuration_directory,
                user_directory,
                desired_revision: 0,
                active_revision: 0,
                generation: 1,
                active,
                user_generation: None,
                user_error: None,
                state: if native && unregistered {
                    ResourceState::StartupFallback
                } else {
                    ResourceState::Applied
                },
                error: None,
            },
            bound,
            dirty: true,
            owner_heartbeat: native.then(Instant::now),
            retire: Vec::new(),
            current: (base, language),
            pending: None,
            pending_reservation: None,
            active_reservation: None,
            pending_recovery: None,
        })
    }

    pub(in crate::native::session) fn receive(&mut self) {
        if !self.retire.is_empty() {
            let Ok(mut retired) = self.exchange.retired.try_lock() else {
                return;
            };
            if !retired.is_empty() {
                return;
            }
            std::mem::swap(&mut *retired, &mut self.retire);
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
        let update = self
            .exchange
            .incoming
            .try_lock()
            .ok()
            .and_then(|mut m| m.take());
        match update {
            Some(Update::Preparing(revision)) => {
                self.retire_pending();
                self.receipt.desired_revision = revision;
                self.state(ResourceState::Preparing, None);
            }
            Some(Update::Ready(revision, result)) => {
                self.retire_pending();
                self.receipt.desired_revision = revision;
                match result {
                    Ok(((next, reservation), recovery))
                        if revision > self.receipt.active_revision =>
                    {
                        self.pending_reservation = reservation;
                        self.pending_recovery = recovery;
                        self.pending = Some((revision, *next));
                        self.state(ResourceState::Prepared, None);
                    }
                    Ok(((next, reservation), _)) => {
                        let next = *next;
                        let same = next.snapshot.version() == self.current.0.version();
                        self.retire
                            .push(((next.snapshot, next.language), None, reservation));
                        if revision == self.receipt.active_revision && same {
                            self.state(ResourceState::Applied, None);
                        } else {
                            self.reject("词典配置修订过期或同修订内容不同，保留原快照".into());
                        }
                    }
                    Err(PrepareFailure::Unavailable(error)) => self.reject(error),
                    Err(PrepareFailure::ReloadRequired(error)) => {
                        self.state(ResourceState::ReloadRequired, Some(error))
                    }
                }
            }
            Some(Update::Invalid(error)) => self.reject(error),
            None => (),
        }
    }

    pub(in crate::native::session) fn defer(&mut self, reason: &str) {
        if self.receipt.state != ResourceState::Deferred
            || self.receipt.error.as_deref() != Some(reason)
        {
            self.state(ResourceState::Deferred, Some(reason.into()));
        }
    }

    pub(in crate::native::session) fn reject(&mut self, error: String) {
        self.retire_pending();
        self.state(ResourceState::Rejected, Some(error));
    }

    pub(in crate::native::session) fn applied(&mut self, user: Option<user_worker::Prepared>) {
        let (revision, next) = self.pending.take().expect("已完成双引擎资源发布");
        let old = std::mem::replace(&mut self.current, (next.snapshot, next.language));
        // 最后一份大索引引用交由资源线程释放，避免窗口计时器释放词典。
        let previous = std::mem::replace(
            &mut self.active_reservation,
            self.pending_reservation.take(),
        );
        self.retire.push((old, user, previous));
        self.receipt.active = next.identity;
        let unregistered =
            self.receipt.active.base.admission == ResourceAdmission::StartupUnregistered;
        self.exchange
            .production_active
            .store(!unregistered, Ordering::Release);
        self.receipt.generation += 1;
        if let Some(error) = self.pending_recovery.take() {
            self.state(ResourceState::Recovered, Some(error));
        } else {
            self.receipt.active_revision = revision;
            if unregistered && self.owner_heartbeat.is_some() {
                self.state(
                    ResourceState::StartupFallback,
                    Some("未配置获准的基础词库".into()),
                );
            } else {
                self.state(ResourceState::Applied, None);
            }
        }
    }

    pub(in crate::native::session) fn active_reservation(&self) -> Option<Reservation> {
        self.active_reservation.clone()
    }

    pub(in crate::native::session) fn receipt(&self) -> &ResourceReceipt {
        &self.receipt
    }

    pub(in crate::native::session) fn bound(&self) -> SearchCapacityBounds {
        self.bound
    }

    pub(in crate::native::session) fn publish(
        &mut self,
        local: &LocalHost,
        user_generation: Option<u64>,
    ) {
        self.publish_host(&local.host, user_generation);
    }

    pub(in crate::native::session) fn publish_host(
        &mut self,
        host: &Host,
        user_generation: Option<u64>,
    ) {
        let engine = host.engine.borrow();
        if self.receipt.user_generation != user_generation {
            self.receipt.user_generation = user_generation;
            self.dirty = true;
        }
        if let Some(version) = engine.search_snapshot_version()
            && self.receipt.active.snapshot_sha256 != version
        {
            self.receipt.active.snapshot_sha256 = version.into();
            self.dirty = true;
        }
        let heartbeat = self
            .owner_heartbeat
            .is_some_and(|last| last.elapsed() >= Duration::from_secs(4));
        if (self.dirty || heartbeat)
            && let Ok(mut out) = self.exchange.outgoing.try_lock()
        {
            *out = Some(self.receipt.clone());
            self.dirty = false;
            if let Some(last) = &mut self.owner_heartbeat {
                *last = Instant::now();
            }
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
    }

    pub(in crate::native::session) fn accepts_snapshot(&self) -> bool {
        self.retire.is_empty()
    }

    pub(in crate::native::session) fn user_status(&mut self, error: Option<String>) {
        if self.receipt.user_error != error {
            self.receipt.user_error = error;
            self.dirty = true;
        }
    }

    pub(in crate::native::session) fn retire_user(&mut self, user: user_worker::Prepared) {
        self.retire.push((self.current.clone(), Some(user), None));
    }

    pub(in crate::native::session) fn stop(&mut self) -> Option<JoinHandle<()>> {
        self.exchange.stopped.store(true, Ordering::Release);
        let worker = self.worker.take();
        if let Some(worker) = &worker {
            worker.thread().unpark();
        }
        worker
    }

    fn retire_pending(&mut self) {
        self.pending_recovery = None;
        if let Some((_, next)) = self.pending.take() {
            let previous = self.pending_reservation.take();
            self.retire
                .push(((next.snapshot, next.language), None, previous));
        }
    }

    fn state(&mut self, state: ResourceState, reason: Option<String>) {
        self.receipt.state = state;
        self.receipt.error = reason;
        self.dirty = true;
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn watch(
    directory: PathBuf,
    startup: Resources,
    exchange: Arc<Exchange>,
    host_id: String,
    owner: Option<Arc<OwnerThreadProof>>,
) {
    let native = owner.is_some();
    let stopped = || {
        exchange.stopped.load(Ordering::Acquire)
            || owner.as_ref().is_some_and(|owner| owner.exited())
    };
    let repo = LanguageResourceRepository::new(directory);
    let mut previous = None;
    let mut heartbeat = None::<Instant>;
    let mut outgoing = None;
    while !stopped() {
        let retired = std::mem::take(&mut *exchange.retired.lock().expect("释放邮箱不可用"));
        drop(retired);
        let loaded = repo.load().map_err(|error| error.to_string());
        if previous.as_ref() != Some(&loaded) {
            previous = Some(loaded.clone());
            let update = match loaded {
                Ok(config) => {
                    *exchange.incoming.lock().expect("词典邮箱不可用") =
                        Some(Update::Preparing(config.revision));
                    let prepared = match prepare_resources(&config, &startup, native, &stopped) {
                        Ok(ready) => Ok((ready, None)),
                        Err(PrepareFailure::Unavailable(error))
                            if native && !exchange.production_active.load(Ordering::Acquire) =>
                        {
                            recover_cold_base(&config, &startup, &stopped)
                                .map(|ready| (ready, Some(error.clone())))
                                .ok_or(PrepareFailure::Unavailable(error))
                        }
                        Err(error) => Err(error),
                    };
                    // 后台构建期间新配置可能已提交。过期快照不会进入宿主。
                    if repo.load().map_err(|error| error.to_string()).as_ref() != Ok(&config) {
                        previous = None;
                        continue;
                    }
                    Update::Ready(config.revision, prepared)
                }
                Err(error) => Update::Invalid(error),
            };
            *exchange.incoming.lock().expect("词典邮箱不可用") = Some(update);
        }
        if stopped() {
            break;
        }
        let receipt = exchange.outgoing.lock().expect("词典回执邮箱不可用").take();
        let updated = receipt.is_some();
        if let Some(receipt) = receipt {
            outgoing = Some(receipt);
            heartbeat = None;
        }
        if let Some(receipt) = &outgoing
            && (updated
                || !native && heartbeat.is_none_or(|last| last.elapsed() >= Duration::from_secs(4)))
            && repo.publish_receipt(receipt).is_ok()
        {
            heartbeat = Some(Instant::now());
        }
        thread::park_timeout(Duration::from_millis(250));
    }
    repo.remove_receipt(&host_id);
}

fn prepare_resources(
    config: &LanguageResourceConfig,
    startup: &Resources,
    native: bool,
    stopped: &impl Fn() -> bool,
) -> Result<CheckedResources, PrepareFailure> {
    // 生产宿主可同时存在多份，串行大型构建，并在发布前按实际驻留占用预算。
    let mut cache = native.then(|| NATIVE_PREPARATION.lock().unwrap_or_else(|e| e.into_inner()));
    if stopped() {
        return Err(PrepareFailure::Unavailable("后台宿主已停止".into()));
    }
    let key = native.then(|| IndexKey::new(config, startup));
    if let (Some(cache), Some(key)) = (&mut cache, &key) {
        cache.retain(|entry| {
            entry.snapshot.strong_count() != 0 && entry.reservation.strong_count() != 0
        });
        if let Some(hit) = cache
            .iter()
            .filter(|entry| &entry.key == key)
            .find_map(CachedIndex::get)
        {
            LanguageResourceManager
                .verify_configured_sources(config)
                .map_err(|error| PrepareFailure::Unavailable(error.to_string()))?;
            return Ok(hit);
        }
    }
    let prepared = LanguageResourceManager
        .prepare(config, &startup.0, startup.1.as_ref())
        .map_err(|error| PrepareFailure::Unavailable(error.to_string()))?;
    let reservation = if native && !Arc::ptr_eq(&prepared.snapshot, &startup.0) {
        let bytes = prepared.snapshot.estimated_bytes()
            + prepared
                .language
                .as_ref()
                .map_or(0, |model| model.estimated_bytes());
        Some(Arc::new(
            budget::reserve_batch(1, bytes).ok_or_else(|| PrepareFailure::ReloadRequired(format!(
                "活跃宿主词典超过本模块共享预算（快照 {} 字节，已占用 {} 字节，上限 {} 字节）。请先收尾输入并关闭仍占用旧词库的应用，重开宿主后核对活动回执",
                bytes, budget::usage().fixed_bytes, budget::limits().fixed_bytes
            )))?,
        ))
    } else {
        None
    };
    if let (Some(cache), Some(key), Some(reservation)) = (&mut cache, key, &reservation) {
        cache.push(CachedIndex {
            key,
            snapshot: Arc::downgrade(&prepared.snapshot),
            language: prepared.language.as_ref().map(Arc::downgrade),
            identity: prepared.identity.clone(),
            reservation: Arc::downgrade(reservation),
        });
    }
    Ok((Box::new(prepared), reservation))
}

fn recover_cold_base(
    config: &LanguageResourceConfig,
    startup: &Resources,
    stopped: &impl Fn() -> bool,
) -> Option<CheckedResources> {
    if config.supplement_enabled && config.base.is_some() {
        let without_supplement = LanguageResourceConfig {
            supplement_enabled: false,
            ..config.clone()
        };
        if let Ok(ready) = prepare_resources(&without_supplement, startup, true, stopped) {
            return Some(ready);
        }
    }
    prepare_resources(&config.previous_verified_base()?, startup, true, stopped).ok()
}

pub(in crate::native::session) fn idle(local: &LocalHost) -> bool {
    idle_host(&local.host)
}

pub(in crate::native::session) fn idle_host(host: &Host) -> bool {
    !host.quarantined.get()
        && host.engine.borrow().idle_for_preferences()
        && host.projection.borrow().idle_for_preferences()
}

pub(in crate::native::session) fn install(
    local: &LocalHost,
    bound: SearchCapacityBounds,
    snapshot: &Arc<SearchSnapshot>,
    language: Option<&Arc<LanguageSnapshot>>,
    before_apply: impl FnOnce() -> Result<(), String>,
) -> Result<Option<InputFrame>, String> {
    install_host(&local.host, bound, snapshot, language, || {
        before_apply()?;
        local.cancel_deep();
        Ok(())
    })
}

pub(in crate::native::session) fn install_host(
    host: &Host,
    bound: SearchCapacityBounds,
    snapshot: &Arc<SearchSnapshot>,
    language: Option<&Arc<LanguageSnapshot>>,
    before_apply: impl FnOnce() -> Result<(), String>,
) -> Result<Option<InputFrame>, String> {
    if !idle_host(host) {
        return Ok(None);
    }
    let mut actual = host.engine.borrow_mut();
    let mut projected = host.projection.borrow_mut();
    let before = actual.frame();
    let mut projection = projected.frame();
    projection.revision = before.revision;
    if before != projection
        || actual.search_snapshot_version() != projected.search_snapshot_version()
    {
        return Err("双引擎当前使用的输入快照不一致".into());
    }
    let actual_update = actual
        .prepare_idle_resources(snapshot.clone(), language.cloned())
        .map_err(|error| error.to_string())?;
    let projection_update = projected
        .prepare_idle_resources(snapshot.clone(), language.cloned())
        .map_err(|error| error.to_string())?;
    for capacity in [
        actual_update.capacity_bounds(),
        projection_update.capacity_bounds(),
    ] {
        if capacity.max_frame_bytes > bound.max_frame_bytes
            || capacity.max_diagnostic_bytes > bound.max_diagnostic_bytes
        {
            return Err("词典超出宿主帧或恢复容量，保留原快照".into());
        }
    }
    before_apply()?;
    actual_update.apply();
    projection_update.apply();
    Ok(Some(actual.frame()))
}
