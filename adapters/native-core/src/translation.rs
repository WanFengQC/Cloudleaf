//! 原生宿主只调度私有管道。翻译和释义在现有面板子进程执行。
use crate::{Session, Text, boundary};
use cloudleaf_translation_ipc::{
    CANDIDATE_DEFINITION_VERSION, CandidateDefinitionOutcome, CandidateDefinitionReply,
    CandidateDefinitionRequest, Direction, MAX_CANDIDATE_HEADWORD_BYTES, MAX_INPUT_BYTES,
    NATIVE_PANEL_PROTOCOL, NativePanelCommand, NativePanelConsent, NativePanelReply,
    NativePanelSnapshot, RequestKey, SourceIdentity, read_frame, validate_native_begin,
    validate_text, write_frame,
};
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
const POLL: Duration = Duration::from_millis(20);
const DEADLINE: Duration = Duration::from_secs(125);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

#[repr(C)]
pub struct TaskView {
    id: u64,
    kind: u32,
    state: u32,
    flags: u32,
    original: Text,
    result: Text,
    message: Text,
    provider: Text,
}

impl TaskView {
    const NONE: Self = Self {
        id: 0,
        kind: 0,
        state: 0,
        flags: 0,
        original: Text::EMPTY,
        result: Text::EMPTY,
        message: Text::EMPTY,
        provider: Text::EMPTY,
    };
}

#[derive(Default)]
struct Presentation {
    result: String,
    message: String,
    provider: String,
    consent: Option<NativePanelConsent>,
    risk: bool,
    proof: Option<cloudleaf_translation_ipc::NativePanelResult>,
    permitted: bool,
    finished: bool,
}

pub(super) struct Task {
    id: u64,
    kind: u32,
    original: String,
    source: SourceIdentity,
    generation: u64,
    settings_revision: u64,
    definition_version: Option<u64>,
    shared: Arc<Exchange>,
    commands: mpsc::SyncSender<NativePanelCommand>,
    confirmation_pending: bool,
    authorization_sent: bool,
    view: Presentation,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct Exchange {
    stop: AtomicBool,
    presentation: Mutex<Presentation>,
}

type Running = (Arc<Exchange>, JoinHandle<()>);

#[derive(Default)]
pub(super) struct Slot(Mutex<Option<Running>>);

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some((exchange, worker)) = self.0.get_mut().ok().and_then(Option::take) {
            exchange.stop.store(true, Ordering::Release);
            let _ = worker.join();
        }
    }
}

struct Job {
    request: RequestKey,
    directory: PathBuf,
    helper: PathBuf,
    original: String,
    kind: u32,
}

impl Slot {
    fn start(
        &self,
        job: Job,
        generation: u64,
        settings_revision: u64,
        definition_version: Option<u64>,
    ) -> Option<Task> {
        let mut slot = self.0.try_lock().ok()?;
        if slot
            .as_ref()
            .is_some_and(|(_, worker)| !worker.is_finished())
        {
            return None;
        }
        if let Some((_, worker)) = slot.take() {
            let _ = worker.join();
        }
        let shared = Arc::new(Exchange::default());
        let background = shared.clone();
        let (commands, input) = mpsc::sync_channel(1);
        let task = Task {
            id: job.request.request_id,
            kind: job.kind,
            source: job.request.source,
            generation,
            settings_revision,
            definition_version,
            original: job.original.clone(),
            shared: shared.clone(),
            commands,
            confirmation_pending: false,
            authorization_sent: false,
            view: Presentation::default(),
        };
        let worker = thread::Builder::new()
            .name("cloudleaf-native-broker".into())
            .spawn(move || {
                if supervise(job, &background, &input).is_err()
                    && let Ok(mut view) = background.presentation.lock()
                {
                    *view = Presentation {
                        message: "翻译或释义后台不可用".into(),
                        finished: true,
                        ..Default::default()
                    };
                }
            })
            .ok()?;
        *slot = Some((shared, worker));
        Some(task)
    }
}

impl Task {
    fn matches(&self, session: &Session) -> bool {
        session.transaction.live_source() == Some((self.source.session, self.source.epoch))
            && session.frame.revision == self.source.input_revision
            && session.product.as_ref().is_some_and(|active| {
                active.resource_generation() == self.generation
                    && active.input_settings_revision() == self.settings_revision
                    && (self.kind < 3 || active.definition_version() == self.definition_version)
            })
    }
}

/// # Safety
/// 会话必须有效且由所属线程独占。借入的文本只在调用期间读取。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_start_task(
    session: *mut Session,
    kind: u32,
    helper: Text,
    selected_text: Text,
) -> u64 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        let Some(active) = &session.product else {
            return 0;
        };
        let Some((document, epoch)) = session.transaction.live_source() else {
            return 0;
        };
        let Some(helper) = (unsafe { read_text(helper, 4096) }).map(PathBuf::from) else {
            return 0;
        };
        let definition_version = (kind >= 3).then(|| active.definition_version()).flatten();
        if !helper.is_absolute()
            || helper.file_name().and_then(|name| name.to_str())
                != Some("cloudleaf-translation-panel")
            || !(1..=4).contains(&kind)
            || (kind >= 3 && definition_version.is_none())
        {
            return 0;
        }
        let original = match kind {
            1 | 3 => session
                .frame
                .highlighted
                .and_then(|index| session.frame.candidates.get(index))
                .map(|word| word.text.as_str()),
            _ if session.frame.preedit.is_empty() => unsafe {
                read_text(selected_text, MAX_INPUT_BYTES)
            },
            _ => None,
        };
        let limit = if kind >= 3 {
            MAX_CANDIDATE_HEADWORD_BYTES
        } else {
            MAX_INPUT_BYTES
        };
        let Some(original) = original.filter(|text| validate_text(text, limit).is_ok()) else {
            return 0;
        };
        let Ok(id) =
            NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        else {
            return 0;
        };
        let request = RequestKey {
            generation: id,
            request_id: id,
            source: SourceIdentity {
                session: document,
                epoch,
                input_revision: session.frame.revision,
            },
        };
        if validate_native_begin(NATIVE_PANEL_PROTOCOL, request, original).is_err() {
            return 0;
        }
        session.task = None;
        let job = Job {
            request,
            directory: active.configuration_directory().to_owned(),
            helper,
            original: original.to_owned(),
            kind,
        };
        session.task = active.translation().start(
            job,
            active.resource_generation(),
            active.input_settings_revision(),
            definition_version,
        );
        session.task.as_ref().map_or(0, |task| task.id)
    })
}

unsafe fn read_text<'a>(text: Text, maximum: usize) -> Option<&'a str> {
    if text.bytes.is_null() || !(1..=maximum).contains(&text.length) {
        return None;
    }
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(text.bytes, text.length) }).ok()
}

/// # Safety
/// 非空会话必须有效，调用期间只读。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_translation_shortcut(
    session: *const Session,
    scalar: u32,
) -> u32 {
    boundary(0, || {
        let Some(letter) = char::from_u32(scalar).filter(char::is_ascii_alphabetic) else {
            return 0;
        };
        let Some(session) = (unsafe { session.as_ref() }) else {
            return 0;
        };
        if session.transaction.live_source().is_none() {
            return 0;
        }
        session
            .product
            .as_ref()
            .map_or(0, |active| active.translation_shortcut(letter))
    })
}

/// # Safety
/// 会话必须有效，由所属线程读取。借用视图须在再次操作前复制。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_task(session: *mut Session) -> TaskView {
    boundary(TaskView::NONE, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return TaskView::NONE;
        };
        if !session
            .task
            .as_ref()
            .is_some_and(|task| task.matches(session))
        {
            session.task = None;
            return TaskView::NONE;
        }
        let task = session.task.as_mut().expect("已核对活动任务");
        if let Ok(mut inbox) = task.shared.presentation.try_lock() {
            let next = std::mem::take(&mut *inbox);
            if !next.message.is_empty() || next.finished {
                task.view = next;
            }
        }
        let view = &task.view;
        let state = if view.permitted {
            5
        } else if view.finished && view.result.is_empty() {
            3
        } else if task.confirmation_pending {
            4
        } else if !view.result.is_empty() {
            2
        } else if view.consent.is_some() && !task.authorization_sent {
            6
        } else {
            1
        };
        TaskView {
            id: task.id,
            kind: task.kind,
            state,
            flags: u32::from(view.risk)
                | (u32::from(state == 6 && view.consent.as_ref().is_some_and(|c| c.requires_key))
                    << 1),
            original: Text::view(&task.original),
            result: Text::view(&view.result),
            message: Text::view(&view.message),
            provider: Text::view(if state == 6 {
                view.consent
                    .as_ref()
                    .expect("当前正等待授权")
                    .origin
                    .as_str()
            } else {
                &view.provider
            }),
        }
    })
}

/// # Safety
/// 会话由所属线程独占。若使用选区，平台须传入复核后的原位置文本。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_authorize_task(
    session: *mut Session,
    id: u64,
    selection: Text,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        if !session
            .task
            .as_ref()
            .is_some_and(|task| task.id == id && task.kind <= 2 && task.matches(session))
        {
            return 0;
        }
        let task = session.task.as_mut().expect("已核对活动任务");
        let Some(consent) = &task.view.consent else {
            return 0;
        };
        if task.authorization_sent
            || (task.kind == 2
                && unsafe { read_text(selection, MAX_INPUT_BYTES) } != Some(task.original.as_str()))
        {
            return 0;
        }
        let request = RequestKey {
            generation: id,
            request_id: id,
            source: task.source,
        };
        task.authorization_sent = task
            .commands
            .try_send(NativePanelCommand::Authorize {
                protocol: NATIVE_PANEL_PROTOCOL,
                request,
                config_revision: consent.config_revision,
            })
            .is_ok();
        u32::from(task.authorization_sent)
    })
}

/// # Safety
/// 会话必须有效且由所属线程独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_cancel_task(session: *mut Session) {
    if let Some(session) = unsafe { session.as_mut() } {
        session.task = None;
    }
}

/// # Safety
/// 会话必须有效且由所属线程独占。平台应在真正写入时复核选区。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_confirm_task(
    session: *mut Session,
    id: u64,
    risk_ack: u32,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        if !session
            .task
            .as_ref()
            .is_some_and(|task| task.id == id && task.kind <= 2 && task.matches(session))
        {
            return 0;
        }
        let task = session.task.as_mut().expect("已核对活动任务");
        let Some(proof) = &task.view.proof else {
            return 0;
        };
        if task.view.risk && risk_ack != 1 {
            return 0;
        }
        if !task.view.permitted {
            if task.confirmation_pending {
                return 0;
            }
            let command = NativePanelCommand::CheckWrite {
                protocol: NATIVE_PANEL_PROTOCOL,
                request: proof.request,
                confirmation: 1,
                task_id: proof.task_id,
                version: proof.version,
                config_revision: proof.config_revision,
            };
            task.confirmation_pending = task.commands.try_send(command).is_ok();
            return u32::from(task.confirmation_pending);
        }
        let result = session
            .engine
            .confirm_translation(task.source.input_revision, &task.view.result);
        let original = task.original.clone();
        session.task = None;
        let handled = session.remember_event(result, None);
        if handled {
            session.transaction.bind_original(original);
        }
        u32::from(handled)
    })
}

struct Process(Child, bool);

impl Process {
    fn launch(path: &Path, argument: &str, directory: Option<&Path>) -> std::io::Result<Self> {
        let mut command = Command::new(path);
        command.arg(argument);
        if let Some(directory) = directory {
            command.arg(directory);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map(|child| Self(child, false))
    }

    fn stop(&mut self) {
        if self.1 {
            return;
        }
        self.1 = true;
        if let Ok(pid) = i32::try_from(self.0.id()) {
            // 私有进程组只含此次启动的后台及其 Worker，先终止整个组再回收。
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
        let _ = self.0.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

struct PipeWriter<'a, W> {
    pipe: W,
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl<'a, W: AsRawFd> PipeWriter<'a, W> {
    fn new(pipe: W, stop: &'a AtomicBool) -> io::Result<Self> {
        let fd = pipe.as_raw_fd();
        // 仅修改本次启动的私有管道写端，子进程停止读取时仍可取消。
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pipe,
            stop,
            deadline: Instant::now() + SEND_TIMEOUT,
        })
    }
}

impl<W: Write> Write for PipeWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        while !self.stop.load(Ordering::Acquire) && Instant::now() < self.deadline {
            match self.pipe.write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(POLL),
                result => return result,
            }
        }
        Err(io::Error::from(io::ErrorKind::TimedOut))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.pipe.flush()
    }
}

fn supervise(
    job: Job,
    state: &Exchange,
    commands: &mpsc::Receiver<NativePanelCommand>,
) -> Result<(), ()> {
    let definitions = job.kind >= 3;
    let arg = match job.kind {
        4 if job.original.is_ascii() => "--native-english-definition",
        3 | 4 => "--native-definition",
        _ => "--native-broker",
    };
    let mut child = Process::launch(
        &job.helper,
        arg,
        definitions.then_some(job.directory.as_path()),
    )
    .map_err(|_| ())?;
    let pipe = child.0.stdin.take().ok_or(())?;
    let mut input = PipeWriter::new(pipe, &state.stop).map_err(|_| ())?;
    let output = child.0.stdout.take().ok_or(())?;
    let direction = if job.kind == 2 {
        Direction::EnZh
    } else {
        Direction::ZhEn
    };
    if definitions {
        write_frame(
            &mut input,
            &CandidateDefinitionRequest {
                version: CANDIDATE_DEFINITION_VERSION,
                id: job.request.request_id,
                headword: job.original,
            },
        )
        .map_err(|_| ())?;
        drop(input);
        return relay(
            output,
            &mut child,
            state,
            |reply: CandidateDefinitionReply| {
                if !reply.matches_request(job.request.request_id) {
                    return Err(());
                }
                let (result, message) = match reply.outcome {
                    CandidateDefinitionOutcome::Ready { contents } => (contents, "释义已就绪"),
                    CandidateDefinitionOutcome::Empty => (String::new(), "查不到释义"),
                    CandidateDefinitionOutcome::Disabled => (String::new(), "释义资源未启用"),
                    CandidateDefinitionOutcome::Unavailable => (String::new(), "释义资源不可用"),
                    CandidateDefinitionOutcome::InvalidResource => {
                        (String::new(), "释义资源校验失败")
                    }
                };
                Ok(Presentation {
                    result,
                    message: message.into(),
                    finished: true,
                    ..Default::default()
                })
            },
            || Ok(()),
        );
    }
    write_frame(
        &mut input,
        &NativePanelCommand::Start {
            protocol: NATIVE_PANEL_PROTOCOL,
            request: job.request,
            directory: job.directory,
            direction,
            original: job.original,
        },
    )
    .map_err(|_| ())?;
    relay(
        output,
        &mut child,
        state,
        |reply: NativePanelReply| {
            reply.check(job.request, direction).map_err(|_| ())?;
            let NativePanelSnapshot {
                message,
                consent,
                ready,
                needs_review,
                confirmation,
                terminal,
            } = reply.snapshot;
            let finished = terminal && (ready.is_none() || confirmation == Some(1));
            Ok(Presentation {
                result: ready
                    .as_ref()
                    .map_or_else(String::new, |result| result.text.clone()),
                provider: ready
                    .as_ref()
                    .map_or_else(String::new, |result| result.provider.clone()),
                proof: ready,
                consent,
                message,
                risk: needs_review,
                permitted: confirmation == Some(1),
                finished,
            })
        },
        || {
            if let Ok(command) = commands.try_recv() {
                input.deadline = Instant::now() + SEND_TIMEOUT;
                write_frame(&mut input, &command).map_err(|_| ())?;
            }
            Ok(())
        },
    )
}

fn relay<R, T>(
    output: R,
    child: &mut Process,
    state: &Exchange,
    mut check: impl FnMut(T) -> Result<Presentation, ()>,
    mut command: impl FnMut() -> Result<(), ()>,
) -> Result<(), ()>
where
    R: Read + Send + 'static,
    T: serde::de::DeserializeOwned + Send + 'static,
{
    // 读取线程阻塞在私有管道。监督器总在退出路径关闭组，读取线程随后结束。
    let (sender, receiver) = mpsc::sync_channel(4);
    let reader = thread::Builder::new()
        .name("cloudleaf-native-broker-output".into())
        .spawn(move || {
            let mut output = output;
            while let Ok(Some(reply)) = read_frame::<T>(&mut output) {
                if sender.try_send(reply).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| ())?;
    let result = (|| {
        let deadline = Instant::now() + DEADLINE;
        while !state.stop.load(Ordering::Acquire) && Instant::now() < deadline {
            command()?;
            match receiver.recv_timeout(POLL) {
                Ok(reply) => {
                    let view = check(reply)?;
                    let finished = view.finished;
                    *state.presentation.lock().map_err(|_| ())? = view;
                    if finished {
                        return Ok(());
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(()),
            }
        }
        if state.stop.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(())
        }
    })();
    child.stop();
    let _ = reader.join();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::{cloudleaf_runtime_free, cloudleaf_runtime_new, cloudleaf_session_open};
    use std::os::unix::net::UnixStream;

    #[test]
    fn blocked_broker_input_observes_timeout_and_cancellation() {
        let (stream, _reader) = UnixStream::pair().unwrap();
        let stopped = AtomicBool::new(false);
        let mut writer = PipeWriter::new(stream, &stopped).unwrap();
        while let Ok(count) = writer.pipe.write(&[0; 4096]) {
            assert_ne!(count, 0);
        }
        writer.deadline = Instant::now() + POLL;
        assert_eq!(
            writer.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        stopped.store(true, Ordering::Release);
        writer.deadline = Instant::now() + SEND_TIMEOUT;
        assert_eq!(
            writer.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn authorization_requires_the_visible_task_and_original_selection() {
        let temp = std::env::temp_dir().join(format!(
            "cloudleaf-native-consent-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        std::fs::create_dir(&temp).unwrap();
        let temp = temp.canonicalize().unwrap();
        let config = temp.join("settings");
        let users = temp.join("users");
        unsafe {
            let runtime = cloudleaf_runtime_new(
                Text::view(config.to_str().unwrap()),
                Text::view(users.to_str().unwrap()),
            );
            let session = cloudleaf_session_open(runtime);
            cloudleaf_runtime_free(runtime);
            assert!(!session.is_null());
            crate::transaction::cloudleaf_session_bind_context(session, 17, 2, 0);
            let active = (*session).product.as_ref().unwrap();
            let (commands, messages) = mpsc::sync_channel(1);
            (*session).task = Some(Task {
                id: 3,
                kind: 2,
                original: "Cloudleaf".into(),
                source: SourceIdentity {
                    session: 17,
                    epoch: 2,
                    input_revision: (*session).frame.revision,
                },
                generation: active.resource_generation(),
                settings_revision: active.input_settings_revision(),
                definition_version: None,
                shared: Arc::default(),
                commands,
                confirmation_pending: false,
                authorization_sent: false,
                view: Presentation {
                    consent: Some(NativePanelConsent {
                        origin: "http://127.0.0.1".into(),
                        config_revision: 4,
                        requires_key: false,
                    }),
                    message: "等待授权".into(),
                    ..Default::default()
                },
            });
            assert_eq!(cloudleaf_session_task(session).state, 6);
            assert_eq!(
                cloudleaf_session_authorize_task(session, 2, Text::view("Cloudleaf")),
                0
            );
            assert_eq!(
                cloudleaf_session_authorize_task(session, 3, Text::view("other")),
                0
            );
            assert!(matches!(
                messages.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
            assert_eq!(
                cloudleaf_session_authorize_task(session, 3, Text::view("Cloudleaf")),
                1
            );
            assert_eq!(
                cloudleaf_session_authorize_task(session, 3, Text::view("Cloudleaf")),
                0
            );
            assert!(matches!(
                messages.try_recv().unwrap(),
                NativePanelCommand::Authorize {
                    config_revision: 4,
                    ..
                }
            ));
            crate::transaction::cloudleaf_session_bind_context(session, 18, 3, 1);
            assert_eq!(cloudleaf_session_task(session).id, 0);
            assert_eq!(
                cloudleaf_session_authorize_task(session, 3, Text::view("Cloudleaf")),
                0
            );
            crate::cloudleaf_session_free(session);
        }
        std::fs::remove_dir_all(temp).unwrap();
    }
}
