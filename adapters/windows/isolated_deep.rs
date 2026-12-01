//! 只为显式实时实验维护深度候选，不接触窗口、COM 或翻译 Worker。
use super::LocalHost;
use crate::native::budget;
use cloudleaf_input::{DeepCandidateResult, MAX_DEEP_SNAPSHOT_BYTES};
use cloudleaf_search::Cancellation;
use cloudleaf_types::{CoreError, InputFrame};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{Builder, JoinHandle},
    time::Instant,
};
use windows_core::{Error, Result};

static DEEP_OCCUPIED: AtomicBool = AtomicBool::new(false);
const DEEP_STACK_BYTES: usize = 1024 * 1024;

struct Slot {
    // Host 退出后，深度请求持有的资源仍须计入现有固定资源预算。
    _resources: Arc<budget::Reservation>,
}

impl Slot {
    fn reserve(resources: Arc<budget::Reservation>) -> Option<Self> {
        DEEP_OCCUPIED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self {
                _resources: resources,
            })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        DEEP_OCCUPIED.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Idle,
    Running,
    Ready,
    Cancelling,
    Cancelled,
    Unavailable,
    Published,
}

impl Status {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Idle => "F9 请求更多候选，F10 取消",
            Self::Running => "正在计算更多候选，普通候选可用",
            Self::Ready => "更多候选已就绪，按 F9 显示",
            Self::Cancelling => "正在停止深度计算",
            Self::Cancelled => "已取消深度计算，当前候选保留",
            Self::Unavailable => "当前修订无法取得更多候选",
            Self::Published => "更多候选已显示，可用现有选词键确认",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    session: u64,
    target_epoch: u64,
    input_revision: u64,
    projection_revision: u64,
    preferences_revision: u64,
    user_generation: Option<u64>,
    generation: u64,
}

struct Completion {
    result: std::result::Result<DeepCandidateResult, CoreError>,
    started: Instant,
    stopped: Instant,
    _slot: Slot,
}

struct Running {
    binding: Binding,
    cancellation: Cancellation,
    requested: Instant,
    cancellation_requested: Option<Instant>,
    worker: JoinHandle<Completion>,
}

pub(super) struct DeepCandidates {
    generation: u64,
    preferences_revision: u64,
    user_generation: Option<u64>,
    status: Status,
    running: Option<Running>,
    ready: Option<(Binding, Completion)>,
}

impl Default for DeepCandidates {
    fn default() -> Self {
        Self {
            generation: 0,
            preferences_revision: 0,
            user_generation: None,
            status: Status::Idle,
            running: None,
            ready: None,
        }
    }
}

impl DeepCandidates {
    fn invalidate(&mut self) {
        if let Some(running) = &mut self.running {
            if running.cancellation_requested.is_none() {
                running.cancellation_requested = Some(Instant::now());
                running.cancellation.cancel();
                self.status = Status::Cancelling;
            }
        } else if self.ready.take().is_some() {
            self.status = Status::Cancelled;
        } else if self.status == Status::Published {
            self.status = Status::Idle;
        }
    }
}

impl Drop for DeepCandidates {
    fn drop(&mut self) {
        self.invalidate();
    }
}

impl LocalHost {
    pub(super) fn deep_status(&self) -> Option<Status> {
        self.deep.as_ref().map(|state| state.borrow().status)
    }

    pub(super) fn cancel_deep(&self) {
        if let Some(state) = &self.deep {
            state.borrow_mut().invalidate();
        }
    }

    pub(super) fn set_deep_preferences_revision(&self, revision: u64) {
        if let Some(state) = &self.deep {
            let mut state = state.borrow_mut();
            state.invalidate();
            state.preferences_revision = revision;
        }
    }

    pub(super) fn set_deep_user_generation(&self, generation: Option<u64>) {
        if let Some(state) = &self.deep {
            let mut state = state.borrow_mut();
            state.invalidate();
            state.user_generation = generation;
        }
    }

    fn deep_binding(&self, state: &DeepCandidates) -> Binding {
        Binding {
            session: self.host.instance,
            target_epoch: self.host.epoch.get(),
            input_revision: self.host.engine.borrow().revision(),
            projection_revision: self.host.projection.borrow().revision(),
            preferences_revision: state.preferences_revision,
            user_generation: state.user_generation,
            generation: state.generation,
        }
    }

    pub(super) fn start_deep(&self) -> Result<()> {
        self.host.check()?;
        let Some(state) = &self.deep else {
            return Err(deep_error());
        };
        let mut state = state.borrow_mut();
        if self.host.quarantined.get() || state.running.is_some() || state.ready.is_some() {
            return Err(deep_error());
        }
        let requested = Instant::now();
        // 先取得全局容量；其他会话忙碌时不会消耗本修订的唯一快照。
        let Some(slot) = Slot::reserve(self.host.recovery_reservation()) else {
            state.status = Status::Unavailable;
            return Err(deep_error());
        };
        let mut engine = self.host.engine.borrow_mut();
        let frame = engine.frame();
        let mut projection = self.host.projection.borrow().frame();
        projection.revision = frame.revision;
        if frame != projection {
            state.status = Status::Unavailable;
            return Err(deep_error());
        }
        let generation = state.generation.checked_add(1).ok_or_else(deep_error)?;
        let mut request = engine.prepare_deep_candidates().map_err(|_| {
            state.status = Status::Unavailable;
            deep_error()
        })?;
        let snapshot_bytes = request.estimated_bytes();
        debug_assert!(snapshot_bytes <= MAX_DEEP_SNAPSHOT_BYTES);
        drop(engine);
        self.host
            .projection
            .borrow()
            .bind_deep_projection(&mut request)
            .map_err(|_| {
                state.status = Status::Unavailable;
                deep_error()
            })?;
        let scheduled = Instant::now();
        let cancellation = Cancellation::default();
        let worker_cancel = cancellation.clone();
        let worker = Builder::new()
            .name("cloudleaf-deep-candidates".into())
            .stack_size(DEEP_STACK_BYTES)
            .spawn(move || {
                let started = Instant::now();
                let result = request.compute(&worker_cancel);
                Completion {
                    result,
                    started,
                    stopped: Instant::now(),
                    _slot: slot,
                }
            })
            .map_err(|_| {
                state.status = Status::Unavailable;
                deep_error()
            })?;
        state.generation = generation;
        let binding = self.deep_binding(&state);
        state.running = Some(Running {
            binding,
            cancellation,
            requested,
            cancellation_requested: None,
            worker,
        });
        state.status = Status::Running;
        println!(
            "DEEP_REQUEST generation={generation} snapshot_bytes={snapshot_bytes} preparation_ns={}",
            scheduled.duration_since(requested).as_nanos()
        );
        Ok(())
    }

    /// 只接收后台结果。窗口计时器没有发布或提交权限。
    pub(super) fn poll_deep(&self) -> bool {
        let Some(state) = &self.deep else {
            return false;
        };
        let mut state = state.borrow_mut();
        if state.running.as_ref().is_some_and(|run| {
            run.binding != self.deep_binding(&state) || self.host.quarantined.get()
        }) {
            state.invalidate();
        }
        if state.ready.as_ref().is_some_and(|(binding, _)| {
            *binding != self.deep_binding(&state) || self.host.quarantined.get()
        }) {
            state.invalidate();
            return true;
        }
        if !state
            .running
            .as_ref()
            .is_some_and(|run| run.worker.is_finished())
        {
            return false;
        }
        let run = state.running.take().expect("仅在已退出时接收计算结果");
        let Ok(completed) = run.worker.join() else {
            state.status = Status::Unavailable;
            return true;
        };
        println!(
            "DEEP_STOP generation={} queue_ns={} compute_ns={} total_ns={} cancellation_stop_ns={:?} result={:?}",
            run.binding.generation,
            completed.started.duration_since(run.requested).as_nanos(),
            completed
                .stopped
                .duration_since(completed.started)
                .as_nanos(),
            completed.stopped.duration_since(run.requested).as_nanos(),
            run.cancellation_requested.map(|cancel| completed
                .stopped
                .saturating_duration_since(cancel)
                .as_nanos()),
            completed
                .result
                .as_ref()
                .map(|_| ())
                .map_err(|error| error.code),
        );
        if let Ok(result) = &completed.result {
            let diagnostic = result.diagnostic();
            println!(
                "DEEP_WORK generation={} context={:?} edges={} expansions={} resident={} ready={}",
                run.binding.generation,
                diagnostic.context,
                diagnostic.work.graph_edges,
                diagnostic.work.expansions,
                diagnostic.work.resident_high_water,
                result.is_publishable(),
            );
        }
        if run.cancellation_requested.is_some() {
            state.status = Status::Cancelled;
        } else if completed
            .result
            .as_ref()
            .is_ok_and(DeepCandidateResult::is_publishable)
        {
            state.ready = Some((run.binding, completed));
            state.status = Status::Ready;
        } else {
            state.status = Status::Unavailable;
        }
        true
    }

    pub(super) fn publish_deep(&self) -> Result<InputFrame> {
        self.host.check()?;
        let Some(state) = &self.deep else {
            return Err(deep_error());
        };
        let mut state = state.borrow_mut();
        let Some((binding, completed)) = state.ready.take() else {
            return Err(deep_error());
        };
        let started = Instant::now();
        state.status = Status::Unavailable;
        if self.host.quarantined.get() || binding != self.deep_binding(&state) {
            return Err(deep_error());
        }
        let result = completed.result.map_err(|_| deep_error())?;
        let mut engine = self.host.engine.borrow_mut();
        let mut projection = self.host.projection.borrow_mut();
        engine
            .validate_deep_candidates(binding.input_revision, &result)
            .map_err(|_| deep_error())?;
        projection
            .validate_deep_candidates(binding.projection_revision, &result)
            .map_err(|_| deep_error())?;
        let frame = engine
            .publish_deep_candidates(binding.input_revision, &result)
            .map_err(|_| deep_error())?;
        let mut projected = projection
            .publish_deep_candidates(binding.projection_revision, &result)
            .inspect_err(|_| self.host.quarantined.set(true))
            .map_err(|_| deep_error())?;
        projected.revision = frame.revision;
        if frame != projected {
            self.host.quarantined.set(true);
            return Err(deep_error());
        }
        state.status = Status::Published;
        println!(
            "DEEP_PUBLISH generation={} revision={} wait_for_explicit_publish_ns={} publish_ns={}",
            binding.generation,
            frame.revision,
            started
                .saturating_duration_since(completed.stopped)
                .as_nanos(),
            started.elapsed().as_nanos(),
        );
        Ok(frame)
    }

    /// 退出消息循环后才能等待后台真正停止，普通事件路径只发取消。
    pub(super) fn shutdown_deep(&self) {
        if let Some(state) = &self.deep {
            let mut state = state.borrow_mut();
            state.invalidate();
            if let Some(run) = state.running.take() {
                let _ = run.worker.join();
            }
        }
    }
}

fn deep_error() -> Error {
    Error::new(
        windows::Win32::Foundation::E_FAIL,
        "当前输入无法发布更多候选",
    )
}
