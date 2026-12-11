use crate::{
    InputPreferences, InputPreferencesRepository, InputSettingsError, LoadedInputPreferences,
    read_bounded, write_atomic,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RECEIPTS: &str = "input-runtime";
const RECEIPT_BYTES: usize = 4096;
const POLL_INTERVAL: Duration = Duration::from_millis(250);
// 空闲无状态变更时的保活心跳设为 4 秒（仍远小于 10 秒存活窗口 ACTIVE_FOR_MS），状态变化仍立即写入。
const HEARTBEAT: Duration = Duration::from_secs(4);
const ACTIVE_FOR_MS: u64 = 10_000;
static NEXT_HOST: AtomicU64 = AtomicU64::new(1);

type SettingsUpdate = Result<LoadedInputPreferences, InputSettingsError>;
type OwnerExited = Box<dyn Fn() -> bool + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSettingsStatus {
    Applied,
    Deferred,
    Rejected,
}

impl RuntimeSettingsStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Applied => "已应用",
            Self::Deferred => "等待安全应用",
            Self::Rejected => "保留当前配置",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSettingsReason {
    CompositionOrCommit,
    RecoveredFile,
    InvalidFile,
    StaleRevision,
    IncompatibleHost,
}

impl RuntimeSettingsReason {
    pub const fn label(self) -> &'static str {
        match self {
            Self::CompositionOrCommit => "组合或提交事务仍需收尾",
            Self::RecoveredFile => "主配置缺失或损坏",
            Self::InvalidFile => "无法验证当前主配置",
            Self::StaleRevision => "配置修订退回或同修订内容不同",
            Self::IncompatibleHost => "输入宿主无法应用此配置",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeSettingsReceipt {
    pub host_id: String,
    pub process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration_directory: Option<PathBuf>,
    pub generation: u64,
    pub active: InputPreferences,
    pub dictionary_version: Option<String>,
    pub pending_revision: Option<u64>,
    pub status: RuntimeSettingsStatus,
    pub reason: Option<RuntimeSettingsReason>,
    pub updated_at_ms: u64,
}

impl RuntimeSettingsReceipt {
    /// 仅供宿主的后台线程写入。
    pub fn publish(&mut self, directory: &Path) -> io::Result<()> {
        let path = receipt_path(directory, &self.host_id)?;
        self.updated_at_ms = now_ms();
        let bytes = serde_json::to_vec(self)?;
        fs::create_dir_all(directory.join(RECEIPTS))?;
        write_atomic(&path, &bytes)
    }

    pub fn remove(directory: &Path, host_id: &str) {
        if let Ok(path) = receipt_path(directory, host_id) {
            let _ = fs::remove_file(path);
        }
    }
}

fn receipt_path(directory: &Path, host_id: &str) -> io::Result<PathBuf> {
    if host_id.is_empty()
        || host_id.len() > 96
        || !host_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "宿主回执身份无效",
        ));
    }
    Ok(directory.join(RECEIPTS).join(format!("{host_id}.json")))
}

#[derive(Default)]
struct Mailboxes {
    stop: AtomicBool,
    incoming: Mutex<Option<SettingsUpdate>>,
    outgoing: Mutex<Option<RuntimeSettingsReceipt>>,
    #[cfg(windows)]
    definition_source_generation: AtomicU64,
    #[cfg(test)]
    poll_ticks: AtomicU64,
    #[cfg(test)]
    config_reads: AtomicU64,
    #[cfg(test)]
    receipt_writes: AtomicU64,
}

pub struct RuntimeSettingsWatch {
    mailboxes: Arc<Mailboxes>,
    worker: Option<thread::JoinHandle<()>>,
    configuration_directory: Option<PathBuf>,
    host_id: String,
}

impl RuntimeSettingsWatch {
    pub fn start(directory: PathBuf) -> io::Result<Self> {
        let host_id = format!(
            "{}-{}-{}",
            std::process::id(),
            now_ms(),
            NEXT_HOST.fetch_add(1, Ordering::Relaxed)
        );
        Self::spawn(directory, host_id, None)
    }

    pub fn start_for_host(
        directory: PathBuf,
        host_id: String,
        owner_exited: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn(directory, host_id, Some(Box::new(owner_exited)))
    }

    fn spawn(
        directory: PathBuf,
        host_id: String,
        owner_exited: Option<OwnerExited>,
    ) -> io::Result<Self> {
        receipt_path(&directory, &host_id)?;
        let mailboxes = Arc::new(Mailboxes::default());
        let state = Arc::clone(&mailboxes);
        let worker_host = host_id.clone();
        let configuration_directory = owner_exited.is_some().then(|| directory.clone());
        let worker = thread::Builder::new()
            .name("cloudleaf-input-settings".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || watch(directory, &worker_host, state, owner_exited))?;
        Ok(Self {
            mailboxes,
            worker: Some(worker),
            configuration_directory,
            host_id,
        })
    }

    pub fn poll(&self) -> Option<SettingsUpdate> {
        self.mailboxes.incoming.try_lock().ok()?.take()
    }

    #[cfg(windows)]
    pub fn definition_source_generation(&self) -> u64 {
        self.mailboxes
            .definition_source_generation
            .load(Ordering::Acquire)
    }

    /// 忙时由宿主保留回执并在下次轮询重试，窗口线程无需等待后台。
    pub fn publish(
        &self,
        generation: u64,
        active: &InputPreferences,
        dictionary_version: Option<&str>,
        pending_revision: Option<u64>,
        status: RuntimeSettingsStatus,
        reason: Option<RuntimeSettingsReason>,
    ) -> bool {
        let Ok(mut slot) = self.mailboxes.outgoing.try_lock() else {
            return false;
        };
        *slot = Some(RuntimeSettingsReceipt {
            host_id: self.host_id.clone(),
            process_id: std::process::id(),
            configuration_directory: self.configuration_directory.clone(),
            generation,
            active: active.clone(),
            dictionary_version: dictionary_version.map(str::to_owned),
            pending_revision,
            status,
            reason,
            updated_at_ms: 0,
        });
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        true
    }
    pub fn stop(&mut self) -> Option<thread::JoinHandle<()>> {
        self.mailboxes.stop.store(true, Ordering::Release);
        let worker = self.worker.take();
        if let Some(worker) = &worker {
            worker.thread().unpark();
        }
        worker
    }
}

impl Drop for RuntimeSettingsWatch {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn watch(
    directory: PathBuf,
    host_id: &str,
    mailboxes: Arc<Mailboxes>,
    owner_exited: Option<OwnerExited>,
) {
    let owner_driven = owner_exited.is_some();
    let stopped = || {
        mailboxes.stop.load(Ordering::Acquire) || owner_exited.as_ref().is_some_and(|check| check())
    };
    #[cfg(windows)]
    let definition_source = directory.join("candidate-definitions.json");
    #[cfg(windows)]
    let mut last_definition_source = None;
    let repository = InputPreferencesRepository::new(directory.clone());
    let mut last_seen = None;
    let mut receipt = None::<RuntimeSettingsReceipt>;
    let mut last_written = None::<Instant>;
    while !stopped() {
        #[cfg(test)]
        mailboxes.poll_ticks.fetch_add(1, Ordering::Relaxed);
        #[cfg(windows)]
        {
            let source = read_bounded(&definition_source, 32 * 1024).ok();
            if last_definition_source != source {
                last_definition_source = source;
                mailboxes
                    .definition_source_generation
                    .fetch_add(1, Ordering::Release);
            }
        }
        #[cfg(test)]
        mailboxes.config_reads.fetch_add(1, Ordering::Relaxed);
        let current = repository.load();
        if last_seen.as_ref() != Some(&current) {
            *mailboxes.incoming.lock().expect("输入设置邮箱被污染") = Some(current.clone());
            last_seen = Some(current);
        }
        if stopped() {
            break;
        }
        let newer = mailboxes
            .outgoing
            .lock()
            .expect("输入设置回执被污染")
            .take();
        let updated = newer.is_some();
        if let Some(newer) = newer {
            receipt = Some(newer);
            last_written = None;
        }
        if let Some(current) = receipt.as_mut()
            && (updated
                || !owner_driven && last_written.is_none_or(|last| last.elapsed() >= HEARTBEAT))
            && current.publish(&directory).is_ok()
        {
            #[cfg(test)]
            mailboxes.receipt_writes.fetch_add(1, Ordering::Relaxed);
            last_written = Some(Instant::now());
        }
        thread::park_timeout(POLL_INTERVAL);
    }
    RuntimeSettingsReceipt::remove(&directory, host_id);
}

/// 只返回仍在发送心跳的宿主，忽略崩溃留下或正在清理的旧回执。
pub fn read_runtime_receipts(directory: &Path) -> io::Result<Vec<RuntimeSettingsReceipt>> {
    let entries = match fs::read_dir(directory.join(RECEIPTS)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let now = now_ms();
    let mut receipts = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = read_bounded(&path, RECEIPT_BYTES) else {
            continue;
        };
        if bytes.len() <= RECEIPT_BYTES
            && let Ok(receipt) = serde_json::from_slice::<RuntimeSettingsReceipt>(&bytes)
            && receipt.updated_at_ms <= now
            && now - receipt.updated_at_ms <= ACTIVE_FOR_MS
            && Some(receipt.host_id.as_str()) == path.file_stem().and_then(|value| value.to_str())
            && receipt.active.validate().is_ok()
        {
            receipts.push(receipt);
        }
    }
    receipts.sort_by(|left, right| left.host_id.cmp(&right.host_id));
    Ok(receipts)
}

#[cfg(test)]
mod io_tests {
    use super::*;
    use std::env;

    #[test]
    fn round43a_multi_host_polling_and_heartbeat_fsync_are_bounded_and_cleanly_stopped() {
        let root = env::temp_dir().join(format!(
            "cloudleaf-r43a-io-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        let repo = InputPreferencesRepository::new(root.clone());
        let prefs = InputPreferences::default();
        repo.save(&prefs).unwrap();

        let mut watches: Vec<RuntimeSettingsWatch> = (0..4)
            .map(|_| RuntimeSettingsWatch::start(root.clone()).unwrap())
            .collect();
        for watch in &watches {
            assert!(watch.publish(
                1,
                &prefs,
                Some("startup"),
                None,
                RuntimeSettingsStatus::Applied,
                None,
            ));
        }
        // 等待首次状态写入稳定，再测量 1.5s 空闲窗口（确认无多余 sync_all 心跳）。
        thread::sleep(Duration::from_millis(400));
        let before: Vec<(u64, u64, u64)> = watches
            .iter()
            .map(|w| {
                (
                    w.mailboxes.poll_ticks.load(Ordering::Relaxed),
                    w.mailboxes.config_reads.load(Ordering::Relaxed),
                    w.mailboxes.receipt_writes.load(Ordering::Relaxed),
                )
            })
            .collect();
        thread::sleep(Duration::from_millis(1500));
        let after: Vec<(u64, u64, u64)> = watches
            .iter()
            .map(|w| {
                (
                    w.mailboxes.poll_ticks.load(Ordering::Relaxed),
                    w.mailboxes.config_reads.load(Ordering::Relaxed),
                    w.mailboxes.receipt_writes.load(Ordering::Relaxed),
                )
            })
            .collect();
        let total_ticks: u64 = before
            .iter()
            .zip(&after)
            .map(|(b, a)| a.0.saturating_sub(b.0))
            .sum();
        let total_reads: u64 = before
            .iter()
            .zip(&after)
            .map(|(b, a)| a.1.saturating_sub(b.1))
            .sum();
        let total_writes: u64 = before
            .iter()
            .zip(&after)
            .map(|(b, a)| a.2.saturating_sub(b.2))
            .sum();
        // 4 宿主 1.5s 空闲窗口：每宿主约 6 次 250ms 轮询，4s 心跳下稳态写盘/fsync 为 0。
        assert!(
            (16..=36).contains(&total_ticks),
            "total_ticks={total_ticks}"
        );
        assert_eq!(total_reads, total_ticks);
        assert_eq!(
            total_writes, 0,
            "4s 空闲心跳窗口内不应产生多余原子写盘与 sync_all"
        );
        // 状态变更必须立即触发写盘，不受 4s 空闲心跳延迟影响。
        let mut updated = prefs.clone();
        updated.revision = 2;
        assert!(watches[0].publish(
            2,
            &updated,
            Some("startup"),
            None,
            RuntimeSettingsStatus::Applied,
            None,
        ));
        let deadline = Instant::now() + Duration::from_secs(1);
        while watches[0].mailboxes.receipt_writes.load(Ordering::Relaxed) <= after[0].2
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            watches[0].mailboxes.receipt_writes.load(Ordering::Relaxed) > after[0].2,
            "状态变更应立即触发回执写入"
        );
        println!(
            "round43a_settings_io hosts=4 window_ms=1500 total_ticks={total_ticks} total_reads={total_reads} idle_writes={total_writes}"
        );
        // 4 个宿主均在 10s 活跃期内，回执均可读。
        let live = read_runtime_receipts(&root).unwrap();
        assert_eq!(live.len(), 4);
        // 所有后台线程必须在 stop 后按期退出并清理回执文件。
        for watch in &mut watches {
            if let Some(handle) = watch.stop() {
                handle.join().unwrap();
            }
        }
        assert!(read_runtime_receipts(&root).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
