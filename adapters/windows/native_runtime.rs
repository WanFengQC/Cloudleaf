//! 生产 TSF 在所有者线程发布已验证的设置和快照，后台管理磁盘与词库写事务。
use super::{
    Host, Shared, budget,
    isolated_input::{resources, settings, user_worker},
};
use cloudleaf_input::{InputConfig, SearchSnapshot, SelectionEvidence};
use cloudleaf_user::{SelectionEvent, SelectionOrigin};
use std::{
    cell::Cell,
    fmt::Write,
    os::windows::io::AsRawHandle,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Foundation::{E_FAIL, HANDLE, WAIT_OBJECT_0},
    System::{Com::CoTaskMemFree, Threading::WaitForSingleObject},
    UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};
use windows_core::{Error, Result};

static STARTUP: OnceLock<Arc<SearchSnapshot>> = OnceLock::new();
type Retired = (JoinHandle<()>, Arc<budget::Reservation>);
static RETIRED: Mutex<Vec<Retired>> = Mutex::new(Vec::new());

pub(in crate::native) fn new_host() -> Result<Shared> {
    Host::with_search(
        Arc::clone(startup_snapshot()),
        cloudleaf_search::Config {
            method: cloudleaf_search::Method::PositionDag,
            ranker: cloudleaf_search::Ranker::Structural,
            output_k: cloudleaf_input::MAX_CANDIDATES,
            context_pool: cloudleaf_input::MAX_CANDIDATES,
            max_input_bytes: 64,
            max_letters: 64,
            ..cloudleaf_search::Config::default()
        },
        InputConfig::default(),
        true,
    )
}

fn startup_snapshot() -> &'static Arc<SearchSnapshot> {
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

pub(super) fn settings_directory() -> Result<PathBuf> {
    // 安全：使用标准用户目录，不在调用方验证或创建磁盘目标。
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(PathBuf::from(path?)
            .join("Cloudleaf")
            .join("TranslationPanel"))
    }
}

pub(in crate::native) fn reap() {
    let Ok(mut retired) = RETIRED.try_lock() else {
        return;
    };
    let mut index = 0;
    while index < retired.len() {
        // 安全：JoinHandle 仍持有真实线程句柄。只有操作系统确认已退出才可归还租约。
        if unsafe { WaitForSingleObject(HANDLE(retired[index].0.as_raw_handle()), 0) }
            == WAIT_OBJECT_0
        {
            let (worker, reservation) = retired.swap_remove(index);
            let _ = worker.join();
            drop(reservation);
        } else {
            index += 1;
        }
    }
}

pub(super) struct Runtime {
    // 线程停止可能仍在等待本地 I/O。真实退出之前仍计入宿主预算与 DLL 租约。
    reservation: Arc<budget::Reservation>,
    host_id: String,
    settings: settings::Runtime,
    resources: resources::Runtime,
    users: user_worker::Worker,
    active_user: Option<user_worker::Prepared>,
    pending_user: Option<user_worker::Prepared>,
    requested_rebase: Option<u64>,
    staged_rebase: Option<(u64, std::result::Result<user_worker::Prepared, String>)>,
    user_busy: Cell<bool>,
    next_refresh: Instant,
}

impl Runtime {
    #[cfg(not(test))]
    pub(super) fn start(host: &Host) -> Result<Self> {
        let settings = settings_directory()?;
        let users = settings
            .parent()
            .expect("生产设置目录位于 Cloudleaf 下")
            .join("user-dictionary");
        Self::start_at(host, settings, users)
    }

    fn start_at(host: &Host, settings_path: PathBuf, users_path: PathBuf) -> Result<Self> {
        reap();
        let startup = startup_snapshot();
        // 同一 Service 可能重复激活。不能把上一会话的用户叠层误当作未分层基础。
        if host.engine.borrow().search_snapshot_version() != Some(startup.version()) {
            let bound = host.search_resource_bounds.expect("生产宿主有容量契约");
            if resources::install_host(host, bound, startup, None, || Ok(()))
                .ok()
                .flatten()
                .is_none()
            {
                return Err(Error::new(E_FAIL, "旧输入事务尚未完成，暂不启动新资源服务"));
            }
            host.native_snapshot_reservation.replace([None, None]);
            if settings::apply_host(
                host,
                &cloudleaf_settings::InputPreferences::default(),
                |_| {},
            )
            .ok()
            .flatten()
            .is_none()
            {
                return Err(Error::new(
                    E_FAIL,
                    "旧输入设置尚未完成恢复，暂不启动新资源服务",
                ));
            }
        }
        let host_id = format!(
            "tsf-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            host.instance,
        );
        let reservation = Arc::new(
            budget::reserve_batch(1, 3 * 2 * 1024 * 1024)
                .ok_or_else(|| Error::new(E_FAIL, "系统宿主后台线程预算已满"))?,
        );
        let owner = crate::native::owner_cleanup::OwnerThreadProof::capture_current()?;
        let mut settings =
            settings::Runtime::start_native(settings_path.clone(), host_id.clone(), owner.clone())
                .map_err(|_| Error::new(E_FAIL, "无法启动输入配置后台监听"))?;
        let mut resources = match resources::Runtime::start_host(
            settings_path,
            host,
            host_id.clone(),
            Some(users_path.clone()),
            Some(owner.clone()),
        ) {
            Ok(resources) => resources,
            Err(_) => {
                Self::retire_workers(&reservation, [settings.stop()]);
                return Err(Error::new(E_FAIL, "无法启动语言资源后台监听"));
            }
        };
        let (base, language) = resources.current.clone();
        let users = match user_worker::Worker::try_start(base, language, users_path, Some(owner)) {
            Ok(users) => users,
            Err(_) => {
                Self::retire_workers(&reservation, [settings.stop(), resources.stop()]);
                return Err(Error::new(E_FAIL, "无法启动用户词库后台监听"));
            }
        };
        Ok(Self {
            reservation,
            host_id,
            settings,
            resources,
            users,
            active_user: None,
            pending_user: None,
            requested_rebase: None,
            staged_rebase: None,
            user_busy: Cell::new(true),
            next_refresh: Instant::now() + Duration::from_millis(500),
        })
    }

    fn retire_workers<const N: usize>(
        reservation: &Arc<budget::Reservation>,
        workers: [Option<JoinHandle<()>>; N],
    ) {
        let mut retired = RETIRED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        retired.extend(
            workers
                .into_iter()
                .flatten()
                .map(|worker| (worker, reservation.clone())),
        );
    }

    pub(super) fn active_settings_revision(&self) -> u64 {
        self.settings.active_revision()
    }

    pub(super) fn record_selection(&self, evidence: &SelectionEvidence) {
        let Some(user) = self.active_user.as_ref().filter(|user| user.learning) else {
            return;
        };
        if self.user_busy.get()
            || self.pending_user.is_some()
            || self.requested_rebase.is_some()
            || self.staged_rebase.is_some()
        {
            return;
        }
        let event = SelectionEvent {
            token: format!("{}:{}", self.host_id, evidence.commit_id),
            origin: SelectionOrigin::NativeTsf,
            learning_epoch: user.epoch,
            entries: evidence.entries.clone(),
        };
        self.user_busy.set(
            self.users
                .send(user_worker::Work::Learn {
                    event,
                    generation: user.generation,
                })
                .is_ok(),
        );
    }

    pub(super) fn invalidate_learning(&self) {
        self.users.cancel_learning();
    }

    pub(super) fn tick(&mut self, host: &Host, translation_busy: bool) {
        reap();
        let blocked = translation_busy
            || host.scheduled.get()
            || host.native_scheduled.get()
            || host.active_owned.get().is_some()
            || !host.owned.borrow().is_empty()
            || !host.queue.borrow().is_empty()
            || host.pending_write.borrow().is_some()
            || host.composition.borrow().is_some()
            || !resources::idle_host(host);
        self.settings.tick_host(host, blocked, |_| {});
        self.resources.receive();
        self.collect_user();
        if blocked {
            if self.resources.pending.is_some() {
                self.resources.defer("当前组合、提交或翻译事务仍在进行");
            }
        } else if self.resources.accepts_snapshot() {
            self.apply_pending(host);
        }
        if !self.user_busy.get()
            && self.pending_user.is_none()
            && self.requested_rebase.is_none()
            && self.staged_rebase.is_none()
            && Instant::now() >= self.next_refresh
        {
            self.next_refresh = Instant::now() + Duration::from_millis(500);
            self.user_busy
                .set(self.users.send(user_worker::Work::Refresh).is_ok());
        }
        self.resources
            .publish_host(host, self.active_user.as_ref().map(|user| user.generation));
    }

    fn collect_user(&mut self) {
        while let Some(reply) = self.users.poll() {
            self.user_busy.set(false);
            match reply {
                user_worker::Reply::Ready(prepared)
                | user_worker::Reply::Refreshed(Ok(Some(prepared))) => {
                    if let Some(old) = self.pending_user.replace(prepared) {
                        self.resources.retire_user(old);
                    }
                }
                user_worker::Reply::Rebased(revision, prepared) => {
                    if self.requested_rebase == Some(revision) {
                        self.requested_rebase = None;
                    }
                    self.staged_rebase = Some((revision, prepared));
                }
                user_worker::Reply::Error(error) | user_worker::Reply::Refreshed(Err(error)) => {
                    self.resources.user_status(Some(error));
                }
                user_worker::Reply::Refreshed(Ok(None)) => {}
            }
        }
    }

    fn apply_pending(&mut self, host: &Host) {
        let bound = self.resources.bound();
        if let Some(user) = self.pending_user.take() {
            match resources::install_host(
                host,
                bound,
                &user.snapshot,
                user.language.as_ref(),
                || Ok(()),
            ) {
                Ok(Some(_)) => {
                    self.resources.user_status(None);
                    host.native_snapshot_reservation.borrow_mut()[1] =
                        Some(user._reservation.clone());
                    if let Some(old) = self.active_user.replace(user) {
                        self.resources.retire_user(old);
                    }
                }
                Ok(None) => self.pending_user = Some(user),
                Err(error) => {
                    self.resources.user_status(Some(error));
                    self.resources.retire_user(user);
                }
            }
            return;
        }
        let desired = self
            .resources
            .pending
            .as_ref()
            .map(|(revision, _)| *revision);
        if self
            .staged_rebase
            .as_ref()
            .is_some_and(|(revision, _)| Some(*revision) != desired)
        {
            if let Some((_, Ok(old))) = self.staged_rebase.take() {
                self.resources.retire_user(old);
            }
            return;
        }
        let Some((revision, next)) = self.resources.pending.as_ref() else {
            return;
        };
        if self.user_busy.get() || self.requested_rebase.is_some() {
            self.resources.defer("等待后台用户词库事务完成");
            return;
        }
        let Some((_, rebased)) = self.staged_rebase.take() else {
            if self
                .users
                .send(user_worker::Work::PrepareRebase {
                    revision: *revision,
                    base: next.snapshot.clone(),
                    language: next.language.clone(),
                })
                .is_ok()
            {
                self.requested_rebase = Some(*revision);
                self.resources.defer("后台准备带用户词库的资源快照");
            }
            return;
        };
        let user = match rebased {
            Ok(user) => user,
            Err(error) => {
                self.resources.reject(error);
                return;
            }
        };
        let outcome =
            resources::install_host(host, bound, &user.snapshot, user.language.as_ref(), || {
                self.users
                    .send(user_worker::Work::AcceptRebase {
                        base: next.snapshot.clone(),
                        language: next.language.clone(),
                    })
                    .map_err(str::to_owned)
            });
        match outcome {
            Ok(Some(_)) => {
                let user_reservation = user._reservation.clone();
                self.resources.applied(self.active_user.replace(user));
                host.native_snapshot_reservation
                    .replace([self.resources.active_reservation(), Some(user_reservation)]);
            }
            Ok(None) => self.staged_rebase = Some((*revision, Ok(user))),
            Err(error) => {
                self.resources.reject(error);
                self.resources.retire_user(user);
            }
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        Self::retire_workers(
            &self.reservation,
            [
                self.settings.stop(),
                self.resources.stop(),
                self.users.stop_background(),
            ],
        );
        reap();
    }
}

#[cfg(test)]
#[path = "native_runtime_tests.rs"]
mod tests;
