//! 用户显式触发候选释义。输入 DLL 只持有一次性私有管道和有界任务。
use crate::native::service;
use cloudleaf_translation_ipc::{
    CANDIDATE_DEFINITION_VERSION, CandidateDefinitionOutcome, CandidateDefinitionReply,
    CandidateDefinitionRequest, IpcError, MAX_CANDIDATE_HEADWORD_BYTES, MAX_FRAME_BYTES,
    read_frame, validate_text, write_frame,
};
use std::{
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, HANDLE, WAIT_OBJECT_0},
    System::{Pipes::PeekNamedPipe, Threading::WaitForSingleObject},
};

type Outcome = Result<CandidateDefinitionOutcome, IpcError>;

struct Job {
    thread: JoinHandle<Outcome>,
    _lease: service::Lease,
    id: u64,
    closed: Arc<AtomicBool>,
}

struct Owner {
    current: Option<Job>,
    next: u64,
}

static OWNER: Mutex<Owner> = Mutex::new(Owner {
    current: None,
    next: 1,
});

fn owner() -> Option<MutexGuard<'static, Owner>> {
    OWNER.try_lock().ok()
}

fn exited(job: &Job) -> bool {
    // 安全：等待时间为 0。本线程始终持有用于退出证明的真实线程句柄。
    (unsafe { WaitForSingleObject(HANDLE(job.thread.as_raw_handle()), 0) }) == WAIT_OBJECT_0
}

impl Owner {
    fn reap(&mut self) {
        if self
            .current
            .as_ref()
            .is_some_and(|job| job.closed.load(Ordering::Acquire) && exited(job))
            && let Some(job) = self.current.take()
        {
            let _ = job.thread.join();
        }
    }
}

pub(in crate::native) fn reap_definition() {
    if let Some(mut owner) = owner() {
        owner.reap();
    }
}

pub(super) struct Task {
    id: u64,
    closed: Arc<AtomicBool>,
}

impl Task {
    pub(super) fn start(
        executable: PathBuf,
        directory: PathBuf,
        text: String,
    ) -> Result<Self, IpcError> {
        validate_text(&text, MAX_CANDIDATE_HEADWORD_BYTES)?;
        let mut owner = owner().ok_or(IpcError::Busy)?;
        owner.reap();
        if owner.current.is_some() {
            return Err(IpcError::Busy);
        }
        let id = owner.next;
        owner.next = owner.next.checked_add(1).ok_or(IpcError::Busy)?;
        let lease = service::Lease::new();
        let closed = Arc::new(AtomicBool::new(false));
        let cancelled = closed.clone();
        let thread = std::thread::Builder::new()
            .name("cloudleaf-candidate-definition".into())
            .spawn(move || {
                lookup(
                    executable,
                    directory,
                    CandidateDefinitionRequest {
                        version: CANDIDATE_DEFINITION_VERSION,
                        id,
                        headword: text,
                    },
                    &cancelled,
                )
            })
            .map_err(|_| IpcError::WorkerStartFailed)?;
        owner.current = Some(Job {
            thread,
            _lease: lease,
            id,
            closed: closed.clone(),
        });
        Ok(Self { id, closed })
    }

    pub(super) fn result(&self) -> Option<Outcome> {
        let mut owner = owner()?;
        if !owner
            .current
            .as_ref()
            .is_some_and(|job| job.id == self.id && exited(job))
        {
            return None;
        }
        Some(
            owner
                .current
                .take()?
                .thread
                .join()
                .unwrap_or(Err(IpcError::WorkerExited)),
        )
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        reap_definition();
    }
}

fn lookup(
    executable: PathBuf,
    directory: PathBuf,
    request: CandidateDefinitionRequest,
    cancelled: &AtomicBool,
) -> Outcome {
    if cancelled.load(Ordering::Acquire) {
        return Err(IpcError::Cancelled);
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(executable)
        .arg("--tsf-definition")
        .arg(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| IpcError::WorkerStartFailed)?;

    let result = (|| {
        let input = child.stdin.take().ok_or(IpcError::BrokenPipe)?;
        let mut output = child.stdout.take().ok_or(IpcError::BrokenPipe)?;
        write_frame(input, &request)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut bytes = Vec::new();
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err(IpcError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(IpcError::Timeout);
            }
            if let Some(status) = child.try_wait().map_err(|_| IpcError::WorkerExited)? {
                if !status.success() {
                    return Err(IpcError::WorkerExited);
                }
                read_available(&mut output, &mut bytes)?;
                break;
            }
            read_available(&mut output, &mut bytes)?;
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut frame = bytes.as_slice();
        let reply = read_frame::<CandidateDefinitionReply>(&mut frame)?
            .filter(|reply| frame.is_empty() && reply.matches_request(request.id))
            .ok_or(IpcError::InvalidResponse)?;
        Ok(reply.outcome)
    })();
    if result.is_err() {
        let _ = child.kill();
        // 独立线程保留进程与模块证据，直到子进程真实退出。
        while child.wait().is_err() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    result
}

fn read_available(
    output: &mut std::process::ChildStdout,
    bytes: &mut Vec<u8>,
) -> Result<(), IpcError> {
    let mut available = 0;
    // 安全：ChildStdout 持有此句柄。Peek 不消费消息，不在 STA 上调用。
    let status = unsafe {
        PeekNamedPipe(
            HANDLE(output.as_raw_handle()),
            None,
            0,
            None,
            Some(&mut available),
            None,
        )
    };
    if let Err(error) = status {
        return if error.code() == ERROR_BROKEN_PIPE.to_hresult() {
            Ok(())
        } else {
            Err(IpcError::BrokenPipe)
        };
    }
    let end = bytes.len() + available as usize;
    if end > MAX_FRAME_BYTES + 4 {
        return Err(IpcError::FrameTooLarge);
    }
    let start = bytes.len();
    bytes.resize(end, 0);
    output
        .read_exact(&mut bytes[start..])
        .map_err(|_| IpcError::TruncatedFrame)
}
