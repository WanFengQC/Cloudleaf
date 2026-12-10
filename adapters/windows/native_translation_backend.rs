//! 生产输入侧只持有私有管道和有界状态，不链接面板、联网或模型执行库。
use crate::native::{owner_cleanup::OwnerThreadProof, service::Lease};
use cloudleaf_translation_ipc::{
    Direction, NATIVE_PANEL_PROTOCOL, NativePanelCommand, NativePanelReply, NativePanelSnapshot,
    RequestKey, SourceIdentity, read_frame, write_frame,
};
use std::{
    io::{BufReader, BufWriter},
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, E_FAIL, HANDLE, HMODULE, WAIT_OBJECT_0},
    System::{
        JobObjects::*,
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleFileNameW, GetModuleHandleExW,
        },
        Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
    },
};
use windows_core::{Error, PCWSTR, Result};

static SLOT: Mutex<Option<(JoinHandle<()>, Lease)>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

enum Action {
    Authorize,
    CheckWrite {
        serial: u64,
        task: u64,
        version: u32,
        config_revision: u64,
    },
}

pub(super) struct Backend {
    stop: Arc<AtomicBool>,
    send: mpsc::SyncSender<Action>,
    authorized: std::cell::Cell<bool>,
    view: Arc<Mutex<NativePanelSnapshot>>,
}

impl Backend {
    pub fn start(
        directory: PathBuf,
        context: SourceIdentity,
        direction: Direction,
        original: String,
    ) -> Result<Self> {
        Self::launch(directory, panel_executable()?, context, direction, original)
    }

    pub fn launch(
        directory: PathBuf,
        executable: PathBuf,
        context: SourceIdentity,
        direction: Direction,
        original: String,
    ) -> Result<Self> {
        let mut slot = match SLOT.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::WouldBlock) => return Err(Error::new(E_FAIL, "翻译后台暂忙")),
            Err(TryLockError::Poisoned(_)) => return Err(Error::from_hresult(E_FAIL)),
        };
        reap_slot(&mut slot);
        if slot.is_some() {
            return Err(Error::new(E_FAIL, "本进程已有翻译任务或旧后台仍在关闭"));
        }
        let generation = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::from_hresult(E_FAIL))?;
        let request = RequestKey {
            generation,
            source: context,
            request_id: 1,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let view = Arc::new(Mutex::new(NativePanelSnapshot {
            message: "正在后台准备翻译".into(),
            ..Default::default()
        }));
        let (send, commands) = mpsc::sync_channel(1);
        let cancel = stop.clone();
        let output = view.clone();
        let owner = OwnerThreadProof::capture_current()?;
        let lease = Lease::new();
        let handle = thread::Builder::new()
            .name("cloudleaf-tsf-translation".into())
            .spawn(move || {
                let start = NativePanelCommand::Start {
                    protocol: NATIVE_PANEL_PROTOCOL,
                    request,
                    directory,
                    direction,
                    original,
                };
                supervise(
                    &executable,
                    start,
                    (request, direction),
                    &commands,
                    &cancel,
                    &owner,
                    &output,
                );
            })
            .map_err(|_| Error::new(E_FAIL, "无法启动翻译后台"))?;
        *slot = Some((handle, lease));
        Ok(Self {
            stop,
            send,
            view,
            authorized: std::cell::Cell::new(false),
        })
    }

    pub fn snapshot(&self) -> Option<NativePanelSnapshot> {
        self.view.try_lock().ok().map(|snapshot| snapshot.clone())
    }

    pub fn consent(&self) -> Result<()> {
        if self.authorized.get() {
            return Err(Error::new(E_FAIL, "本次发送已获授权"));
        }
        self.send
            .try_send(Action::Authorize)
            .map_err(|_| Error::new(E_FAIL, "授权命令暂不可用"))?;
        self.authorized.set(true);
        Ok(())
    }

    pub fn check_write(
        &self,
        serial: u64,
        proof: &cloudleaf_translation_ipc::NativePanelResult,
    ) -> Result<()> {
        self.send
            .try_send(Action::CheckWrite {
                serial,
                task: proof.task_id,
                version: proof.version,
                config_revision: proof.config_revision,
            })
            .map_err(|_| Error::new(E_FAIL, "确认命令暂不可用"))
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reap_slot(slot: &mut Option<(JoinHandle<()>, Lease)>) {
    // 安全：只有 OS 确认退出后才归还模块租约。
    if slot.as_ref().is_some_and(|(thread, _)| unsafe {
        WaitForSingleObject(HANDLE(thread.as_raw_handle()), 0) == WAIT_OBJECT_0
    }) && let Some((thread, _lease)) = slot.take()
    {
        let _ = thread.join();
    }
}

pub(in crate::native) fn reap() {
    if let Ok(mut slot) = SLOT.try_lock() {
        reap_slot(&mut slot);
    }
}

#[cfg(test)]
pub(in crate::native) fn idle_for_review() -> bool {
    reap();
    SLOT.lock().unwrap().is_none()
}

struct IsolatedProcess {
    child: Child,
    job: HANDLE,
}

impl IsolatedProcess {
    fn launch(executable: &Path) -> Result<Self> {
        // 安全：匿名 Job 句柄不向子进程继承，关闭后终止本次拥有的进程树。
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null())? };
        let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            ..Default::default()
        };
        let result = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        };
        if let Err(error) = result {
            unsafe {
                let _ = CloseHandle(job);
            }
            return Err(error);
        }
        let child = Command::new(executable)
            .arg("--tsf-broker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|_| Error::from_hresult(E_FAIL));
        let child = match child {
            Ok(child) => child,
            Err(error) => {
                unsafe {
                    let _ = CloseHandle(job);
                }
                return Err(error);
            }
        };
        let mut owned = Self { child, job };
        // 子进程在接到首帧前不能发起后台任务。加入 Job 失败时关闭管道并停止。
        if let Err(error) =
            unsafe { AssignProcessToJobObject(job, HANDLE(owned.child.as_raw_handle())) }
        {
            let _ = owned.child.kill();
            return Err(error);
        }
        Ok(owned)
    }
}

impl Drop for IsolatedProcess {
    fn drop(&mut self) {
        // 安全：Job 只允许本次 Broker 及其后代，取消后无需等待应用 STA。
        unsafe {
            let _ = TerminateJobObject(self.job, 1);
            let _ = CloseHandle(self.job);
        }
        let _ = self.child.wait();
    }
}

fn failed(view: &Mutex<NativePanelSnapshot>, message: &str) {
    if let Ok(mut state) = view.lock() {
        *state = NativePanelSnapshot {
            message: message.into(),
            terminal: true,
            ..Default::default()
        };
    }
}

fn supervise(
    executable: &Path,
    start: NativePanelCommand,
    identity: (RequestKey, Direction),
    commands: &mpsc::Receiver<Action>,
    stop: &AtomicBool,
    owner: &OwnerThreadProof,
    view: &Mutex<NativePanelSnapshot>,
) {
    let (request, direction) = identity;
    if owner.exited() || stop.load(Ordering::Acquire) {
        return;
    }
    let Ok(mut process) = IsolatedProcess::launch(executable) else {
        failed(view, "无法启动隔离翻译面板，原文保留");
        return;
    };
    let mut pipe_in = BufWriter::new(process.child.stdin.take().unwrap());
    let mut pipe_out = BufReader::new(process.child.stdout.take().unwrap());
    let (update, inbound) = mpsc::sync_channel(4);
    let reader = thread::Builder::new()
        .name("cloudleaf-tsf-broker-replies".into())
        .spawn(move || {
            while let Ok(Some(reply)) = read_frame::<NativePanelReply>(&mut pipe_out) {
                if update.try_send(reply).is_err() {
                    break;
                }
            }
        });
    let (send, outgoing) = mpsc::sync_channel(2);
    let writer = thread::Builder::new()
        .name("cloudleaf-tsf-broker-requests".into())
        .spawn(move || {
            if write_frame(&mut pipe_in, &start).is_ok() {
                while let Ok(command) = outgoing.recv() {
                    if write_frame(&mut pipe_in, &command).is_err() {
                        break;
                    }
                }
            }
        });
    if reader.is_ok() && writer.is_ok() {
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut valid = true;
        let mut consent = None;
        while !stop.load(Ordering::Acquire) && !owner.exited() && Instant::now() < deadline {
            let command = match commands.try_recv() {
                Ok(Action::Authorize) => {
                    consent
                        .take()
                        .map(|config_revision| NativePanelCommand::Authorize {
                            protocol: NATIVE_PANEL_PROTOCOL,
                            request,
                            config_revision,
                        })
                }
                Ok(Action::CheckWrite {
                    serial,
                    task,
                    version,
                    config_revision,
                }) => Some(NativePanelCommand::CheckWrite {
                    protocol: NATIVE_PANEL_PROTOCOL,
                    request,
                    confirmation: serial,
                    task_id: task,
                    version,
                    config_revision,
                }),
                _ => None,
            };
            if command.is_some_and(|command| send.try_send(command).is_err()) {
                valid = false;
                break;
            }
            match inbound.recv_timeout(Duration::from_millis(20)) {
                Ok(reply) if reply.check(request, direction).is_ok() => {
                    let terminal = reply.snapshot.terminal && reply.snapshot.ready.is_none();
                    consent = reply
                        .snapshot
                        .consent
                        .as_ref()
                        .map(|consent| consent.config_revision);
                    if let Ok(mut state) = view.lock() {
                        *state = reply.snapshot;
                    }
                    if terminal {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if !stop.load(Ordering::Acquire) && (!valid || Instant::now() >= deadline) {
            failed(view, "翻译后台已退出或超时，原文保留");
        }
    } else {
        failed(view, "无法建立翻译私有通道，原文保留");
    }
    drop(send);
    drop(inbound);
    drop(process);
    for thread in [reader, writer].into_iter().flatten() {
        let _ = thread.join();
    }
}

pub(in crate::native) fn panel_executable() -> Result<PathBuf> {
    let mut module = HMODULE::default();
    let mut buffer = vec![0u16; 32_768];
    // 安全：函数地址位于当前模块，只查询绝对路径。
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(panel_executable as *const () as *const u16),
            &mut module,
        )?;
        let length = GetModuleFileNameW(Some(module), &mut buffer) as usize;
        if length == 0 || length >= buffer.len() {
            return Err(Error::from_hresult(E_FAIL));
        }
        use std::os::windows::ffi::OsStringExt;
        Ok(
            PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]))
                .with_file_name("cloudleaf-translation-panel.exe"),
        )
    }
}
