//! 生产 TSF 翻译。范围仅在原 STA 内持有，后台从不接收原生对象。
#[path = "native_translation_backend.rs"]
mod backend;
#[path = "native_translation_window.rs"]
mod window;

use super::*;
use cloudleaf_input::{MAX_TRANSLATION_COMMIT_BYTES, TranslationSourceIdentity};
use cloudleaf_translation_ipc::{
    Direction, MAX_INPUT_BYTES, NativePanelResult as TranslationResult,
    SourceIdentity as TranslationContext,
};
use windows::Win32::Foundation::{E_ABORT, E_INVALIDARG};
use windows_core::implement;

pub(in crate::native) use backend::panel_executable;

pub(in crate::native) fn reap() {
    backend::reap();
    window::reap_preview_classes();
}

#[derive(Clone)]
enum Target {
    Candidate { source: TranslationSourceIdentity },
    Selection(ITfRange),
}

#[derive(Clone)]
struct Capture {
    binding: TranslationContext,
    revision: u64,
    runtime_revision: u64,
    context: ITfContext,
    target: Target,
    original: String,
}

impl Capture {
    fn current(&self, host: &Host) -> bool {
        if host.instance != self.binding.session
            || host.epoch.get() != self.binding.epoch
            || host.context.borrow().as_ref() != Some(&self.context)
        {
            return false;
        }
        if host.runtime_revision() != self.runtime_revision {
            return false;
        }
        let engine = host.engine.borrow();
        if engine.revision() != self.revision {
            return false;
        }
        match &self.target {
            Target::Candidate { source } => {
                let frame = engine.frame();
                frame
                    .highlighted
                    .and_then(|i| frame.candidates.get(i))
                    .is_some_and(|candidate| {
                        candidate.text == self.original
                            && engine.translation_source_identity(Some(candidate.id.clone()))
                                == *source
                    })
            }
            Target::Selection(_) => engine.frame().preedit.is_empty(),
        }
    }

    fn direction(&self) -> Direction {
        match self.target {
            Target::Candidate { .. } => Direction::ZhEn,
            Target::Selection(_) => Direction::EnZh,
        }
    }

    fn accepts(&self, result: &TranslationResult) -> bool {
        result.request.source == self.binding
            && result.version != 0
            && result.direction == self.direction()
            && result.text.len() <= MAX_TRANSLATION_COMMIT_BYTES
    }
}

pub(super) struct NativeTranslation {
    capture: Capture,
    backend: backend::Backend,
    window: Rc<window::Preview>,
    show: bool,
    acknowledged: Option<TranslationResult>,
    notice: Option<&'static str>,
    outcome: Option<CommitOutcome>,
    next_check: u64,
    checking: Option<(u64, Instant)>,
}

impl Drop for NativeTranslation {
    fn drop(&mut self) {
        self.window.close();
    }
}

#[derive(Clone, Copy)]
pub(in crate::native) enum Command {
    Candidate,
    Selection,
    Send,
    Acknowledge,
    Confirm,
    Copy,
    Cancel,
}

impl Host {
    fn runtime_revision(&self) -> u64 {
        self.native_runtime
            .borrow()
            .as_ref()
            .map_or(0, native_runtime::Runtime::active_settings_revision)
    }

    pub(super) fn native_translation_busy(&self) -> bool {
        self.native_translation
            .borrow()
            .as_ref()
            .is_some_and(|active| {
                !matches!(active.outcome, Some(CommitOutcome::Applied))
                    && active
                        .backend
                        .snapshot()
                        .is_none_or(|s| !s.terminal || s.ready.is_some())
            })
    }

    pub(super) fn cancel_native_translation(&self) {
        let old = self.native_translation.borrow_mut().take();
        drop(old);
    }

    pub(in crate::native) fn translation_command(
        self: &Shared,
        command: Command,
        show: bool,
    ) -> Result<()> {
        self.check()?;
        match command {
            Command::Candidate | Command::Selection => self.start_native_translation(command, show),
            Command::Cancel => {
                self.cancel_native_translation();
                Ok(())
            }
            Command::Confirm => self.confirm_native_translation(),
            Command::Send | Command::Acknowledge | Command::Copy => {
                let copy = {
                    let mut state = self.native_translation.borrow_mut();
                    let active = state.as_mut().ok_or_else(stale)?;
                    if !active.capture.current(self) && active.outcome.is_none() {
                        return Err(stale());
                    }
                    let snapshot = active.backend.snapshot().ok_or_else(stale)?;
                    match command {
                        Command::Send if snapshot.consent.is_some() && active.outcome.is_none() => {
                            active.backend.consent()?;
                            None
                        }
                        Command::Acknowledge if active.outcome != Some(CommitOutcome::Unknown) => {
                            active.acknowledged = snapshot.ready;
                            None
                        }
                        Command::Copy => Some((
                            active.window.handle(),
                            snapshot.ready.ok_or_else(stale)?.text,
                        )),
                        _ => return Err(stale()),
                    }
                };
                if let Some((window, text)) = copy {
                    window::copy_unicode(window, &text)
                        .map_err(|_| Error::new(E_FAIL, "复制失败，译文仍保留"))?;
                }
                self.poll_native_translation();
                Ok(())
            }
        }
    }

    pub(super) fn translation_idle(&self) -> bool {
        !self.quarantined.get()
            && !self.scheduled.get()
            && !self.native_scheduled.get()
            && self.queue.borrow().is_empty()
            && self.owned.borrow().is_empty()
            && self.pending_write.borrow().is_none()
    }

    fn start_native_translation(self: &Shared, command: Command, show: bool) -> Result<()> {
        if !self.translation_idle() {
            return Err(Error::new(E_FAIL, "请先完成当前输入事务"));
        }
        let context = self.context.borrow().clone().ok_or_else(stale)?;
        let binding = TranslationContext {
            session: self.instance,
            epoch: self.epoch.get(),
            input_revision: self.engine.borrow().revision(),
        };
        if self.text_cookie.get().is_none() {
            return Err(Error::new(E_FAIL, "当前文档未提供编辑失效通知"));
        }
        let capture = read(self, context, binding, command)?;
        self.cancel_native_translation();
        #[cfg(not(test))]
        let fixture: Option<(std::path::PathBuf, Option<std::path::PathBuf>)> = None;
        #[cfg(test)]
        let fixture = self.translation_fixture.borrow().clone();
        let (directory, executable) = match fixture {
            Some(fixture) => fixture,
            None => (native_runtime::settings_directory()?, None),
        };
        let neighbor = self
            .recovery
            .borrow()
            .as_ref()
            .map(|window| window.handle())
            .ok_or_else(stale)?;
        if !capture.current(self) {
            return Err(stale());
        }
        let backend = match executable {
            Some(executable) => backend::Backend::launch(
                directory,
                executable,
                binding,
                capture.direction(),
                capture.original.clone(),
            ),
            None => backend::Backend::start(
                directory,
                binding,
                capture.direction(),
                capture.original.clone(),
            ),
        }?;
        let window = window::Preview::create(Rc::downgrade(self), neighbor, capture.direction())?;
        if !capture.current(self) {
            window.close();
            return Err(stale());
        }
        let old = self
            .native_translation
            .borrow_mut()
            .replace(NativeTranslation {
                capture,
                backend,
                window: window.clone(),
                show,
                acknowledged: None,
                notice: None,
                outcome: None,
                next_check: 1,
                checking: None,
            });
        drop(old);
        if show {
            window.show();
        }
        self.poll_native_translation();
        Ok(())
    }

    pub(super) fn poll_native_translation(self: &Shared) {
        self.poll_write_check();
        backend::reap();
        let view = {
            let state = self.native_translation.borrow();
            let Some(active) = state.as_ref() else { return };
            if matches!(active.outcome, None | Some(CommitOutcome::NotApplied))
                && !active.capture.current(self)
            {
                drop(state);
                self.cancel_native_translation();
                return;
            }
            let Some(snapshot) = active.backend.snapshot() else {
                return;
            };
            let ready = snapshot
                .ready
                .as_ref()
                .is_some_and(|result| active.capture.accepts(result));
            let can_review = active.outcome != Some(CommitOutcome::Unknown) && ready;
            let ack =
                snapshot.needs_review && active.acknowledged.as_ref() != snapshot.ready.as_ref();
            let confirm = active.outcome != Some(CommitOutcome::Applied)
                && active.outcome != Some(CommitOutcome::Unknown)
                && active.checking.is_none()
                && ready
                && !ack;
            (
                active.window.clone(),
                active.capture.original.clone(),
                active.notice.map_or(snapshot.message, str::to_owned),
                snapshot.ready.map(|result| result.text).unwrap_or_default(),
                snapshot.consent.map(|consent| consent.origin),
                can_review && ack,
                confirm,
                active.show,
            )
        };
        if view.7 {
            view.0
                .refresh(&view.1, &view.2, &view.3, view.4.as_deref(), view.5, view.6);
        }
    }

    fn confirm_native_translation(self: &Shared) -> Result<()> {
        if !self.translation_idle() {
            return Err(Error::new(E_FAIL, "当前输入事务未完成；原文保留"));
        }
        {
            let mut state = self.native_translation.borrow_mut();
            let active = state.as_mut().ok_or_else(stale)?;
            if active.checking.is_some() {
                return Err(Error::new(E_FAIL, "正在核验本次明确确认"));
            }
            if !active.capture.current(self)
                || matches!(
                    active.outcome,
                    Some(CommitOutcome::Applied | CommitOutcome::Unknown)
                )
            {
                return Err(stale());
            }
            let snapshot = active.backend.snapshot().ok_or_else(stale)?;
            let proof = snapshot.ready.ok_or_else(stale)?;
            if !active.capture.accepts(&proof) {
                return Err(stale());
            }
            if snapshot.needs_review && active.acknowledged.as_ref() != Some(&proof) {
                return Err(Error::new(E_FAIL, "请先核对当前译文的关键内容"));
            }
            let serial = active.next_check;
            let next = serial.checked_add(1).ok_or_else(stale)?;
            active.backend.check_write(serial, &proof)?;
            active.next_check = next;
            active.checking = Some((serial, Instant::now()));
            active.notice = Some("正在核验翻译配置与当前文档");
            active.outcome = None;
        }
        self.poll_native_translation();
        Ok(())
    }

    fn poll_write_check(self: &Shared) {
        let pending = {
            let mut state = self.native_translation.borrow_mut();
            let Some(active) = state.as_mut() else {
                return;
            };
            let Some((serial, started)) = active.checking else {
                return;
            };
            let Some(snapshot) = active.backend.snapshot() else {
                return;
            };
            if started.elapsed() >= Duration::from_secs(2)
                || (snapshot.terminal && snapshot.ready.is_none())
            {
                active.checking = None;
                active.outcome = Some(CommitOutcome::NotApplied);
                active.notice = Some("翻译配置不能确认，文档未写入，请重新发起");
                return;
            }
            if snapshot.confirmation != Some(serial) {
                return;
            }
            active.checking = None;
            if !self.translation_idle() || !active.capture.current(self) {
                active.outcome = Some(CommitOutcome::NotApplied);
                active.notice = Some("目标文档已变化，未写入，请重新发起");
                return;
            }
            snapshot
                .ready
                .map(|proof| (active.capture.clone(), proof, serial))
        };
        if let Some((capture, proof, serial)) = pending {
            self.execute_native_translation(capture, proof, serial);
        }
    }

    fn execute_native_translation(
        self: &Shared,
        capture: Capture,
        proof: TranslationResult,
        serial: u64,
    ) {
        let token = Rc::new(Cell::new(None));
        let called = Rc::new(Cell::new(false));
        let edit: ITfEditSession = WriteEdit {
            host: Rc::downgrade(self),
            capture: capture.clone(),
            proof,
            serial,
            called: called.clone(),
            outcome: token.clone(),
            _lease: super::super::service::Lease::new(),
        }
        .into();
        let _scheduled = RestoreFlag::set_in_epoch(&self.scheduled, true, &self.epoch);
        // 安全：只接受本次同步写锁及内部执行结果。
        let _ = unsafe {
            capture.context.RequestEditSession(
                self.client.get(),
                &edit,
                TF_ES_SYNC | TF_ES_READWRITE,
            )
        };
        called.set(true);
        let outcome = token.get().unwrap_or(CommitOutcome::NotApplied);
        if self.epoch.get() == capture.binding.epoch {
            let mut state = self.native_translation.borrow_mut();
            if let Some(active) = state
                .as_mut()
                .filter(|active| active.capture.binding == capture.binding)
            {
                active.outcome = Some(outcome);
                if outcome != CommitOutcome::NotApplied {
                    active.backend.stop();
                }
                active.notice = Some(match outcome {
                    CommitOutcome::Applied => "译文已写入一次",
                    CommitOutcome::NotApplied => "未写入；原文与译文已保留，可明确重试或取消",
                    CommitOutcome::Unknown => {
                        "写入结果未知。请先在原文档核对；如有需要，可复制译文后手动处理"
                    }
                });
            }
        }
    }
}

fn stale() -> Error {
    Error::new(E_ABORT, "原文、选区或翻译结果已失效，请重新发起")
}

fn read(
    host: &Shared,
    context: ITfContext,
    binding: TranslationContext,
    command: Command,
) -> Result<Capture> {
    let result = Rc::new(RefCell::new(None));
    let called = Rc::new(Cell::new(false));
    let edit: ITfEditSession = ReadEdit {
        host: Rc::downgrade(host),
        context: context.clone(),
        binding,
        command,
        result: result.clone(),
        called: called.clone(),
        _lease: super::super::service::Lease::new(),
    }
    .into();
    let _scheduled = RestoreFlag::set_in_epoch(&host.scheduled, true, &host.epoch);
    // 安全：读取只在读会话，调用返回后到达的 COM 对象失效。
    let granted =
        unsafe { context.RequestEditSession(host.client.get(), &edit, TF_ES_SYNC | TF_ES_READ) };
    called.set(true);
    granted?.ok()?;
    result.borrow_mut().take().ok_or_else(stale)?
}

#[implement(ITfEditSession, Agile = false)]
struct ReadEdit {
    host: std::rc::Weak<Host>,
    context: ITfContext,
    binding: TranslationContext,
    command: Command,
    result: Rc<RefCell<Option<Result<Capture>>>>,
    called: Rc<Cell<bool>>,
    _lease: super::super::service::Lease,
}

impl ITfEditSession_Impl for ReadEdit_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        boundary(|| {
            if self.called.replace(true) {
                return Ok(());
            }
            let Some(host) = self.host.upgrade() else {
                return Ok(());
            };
            let result = self.capture(&host, ec);
            self.result.replace(Some(result));
            Ok(())
        })
    }
}

impl ReadEdit_Impl {
    fn capture(&self, host: &Host, ec: u32) -> Result<Capture> {
        host.check()?;
        if !document_current(host, &self.context, self.binding, ec)? {
            return Err(stale());
        }
        let frame = host.engine.borrow().frame();
        let (target, original) = match self.command {
            Command::Candidate => {
                if host.composition.borrow().is_none() {
                    return Err(stale());
                }
                let candidate = frame
                    .highlighted
                    .and_then(|index| frame.candidates.get(index))
                    .ok_or_else(|| Error::new(E_INVALIDARG, "请先高亮当前中文候选"))?;
                (
                    Target::Candidate {
                        source: host
                            .engine
                            .borrow()
                            .translation_source_identity(Some(candidate.id.clone())),
                    },
                    candidate.text.clone(),
                )
            }
            Command::Selection
                if frame.preedit.is_empty() && host.composition.borrow().is_none() =>
            {
                let range = selection(&self.context, ec)?;
                let original = selected_text(&range, ec)?;
                // 安全：保留当前位置的独立锚点，稍后的编辑会话重新比较两个端点。
                (Target::Selection(unsafe { range.Clone()? }), original)
            }
            _ => {
                return Err(Error::new(
                    E_INVALIDARG,
                    "请先完成当前组合，再明确选择英文文档文字",
                ));
            }
        };
        if original.trim().is_empty() || original.len() > MAX_INPUT_BYTES || original.contains('\0')
        {
            return Err(Error::new(E_INVALIDARG, "原文为空、过长或包含无效字符"));
        }
        let capture = Capture {
            binding: self.binding,
            revision: self.binding.input_revision,
            runtime_revision: host.runtime_revision(),
            context: self.context.clone(),
            target,
            original,
        };
        capture.current(host).then_some(capture).ok_or_else(stale)
    }
}

fn document_current(
    host: &Host,
    context: &ITfContext,
    binding: TranslationContext,
    ec: u32,
) -> Result<bool> {
    // 安全：合法编辑会话内查询输入范围；任何拒绝不读取实际文本。
    let readonly = unsafe { context.GetStatus()?.dwDynamicFlags & TS_SD_READONLY != 0 };
    let manager = host.manager.borrow().clone();
    let focused = if let Some(manager) = manager {
        // 安全：重入请求后仍核对 epoch，不能用上次缓存焦点替代当前顶部文档。
        unsafe { manager.GetFocus().and_then(|document| document.GetTop()) }
            .is_ok_and(|top| top == *context)
    } else {
        cfg!(test)
    };
    let allowed = focused && !readonly && scope_allows(context, ec, true)?;
    Ok(allowed
        && host.epoch.get() == binding.epoch
        && host.context.borrow().as_ref() == Some(context)
        && host.engine.borrow().revision() == binding.input_revision)
}

fn selection(context: &ITfContext, ec: u32) -> Result<ITfRange> {
    let mut selected = [TF_SELECTION::default()];
    let mut count = 0;
    // 安全：只有一个输出槽，取走 COM 引用后验证选择个数。
    let result =
        unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selected, &mut count) };
    let range = selected[0].range.take();
    result?;
    range
        .filter(|_| count == 1 && !selected[0].style.fInterimChar.as_bool())
        .ok_or_else(stale)
}

fn selected_text(range: &ITfRange, ec: u32) -> Result<String> {
    let mut units = vec![0u16; MAX_INPUT_BYTES + 1];
    let mut count = 0;
    // 安全：有界读取选中 range，默认标志不改变锚点。
    unsafe {
        range.GetText(ec, 0, &mut units, &mut count)?;
    }
    if count == 0 || count as usize > MAX_INPUT_BYTES {
        return Err(Error::new(E_INVALIDARG, "请选择非空且不超长的英文文本"));
    }
    let text = String::from_utf16(&units[..count as usize])
        .map_err(|_| Error::new(E_INVALIDARG, "选区不是完整 Unicode 文本"))?;
    if text.len() > MAX_INPUT_BYTES || text.chars().any(|ch| ch == '\u{fffc}' || ch == '\0') {
        return Err(Error::new(E_INVALIDARG, "选区超长或包含嵌入对象"));
    }
    Ok(text)
}

#[implement(ITfEditSession, Agile = false)]
struct WriteEdit {
    host: std::rc::Weak<Host>,
    capture: Capture,
    proof: TranslationResult,
    serial: u64,
    called: Rc<Cell<bool>>,
    outcome: Rc<Cell<Option<CommitOutcome>>>,
    _lease: super::super::service::Lease,
}

impl ITfEditSession_Impl for WriteEdit_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        boundary(|| {
            if self.called.replace(true) {
                return Ok(());
            }
            let Some(host) = self.host.upgrade() else {
                return Ok(());
            };
            self.outcome.set(Some(
                self.apply(&host, ec).unwrap_or(CommitOutcome::NotApplied),
            ));
            Ok(())
        })
    }
}

impl WriteEdit_Impl {
    fn apply(&self, host: &Shared, ec: u32) -> Result<CommitOutcome> {
        let capture = &self.capture;
        let context = &capture.context;
        if !document_current(
            host,
            context,
            TranslationContext {
                input_revision: capture.revision,
                ..capture.binding
            },
            ec,
        )? || !capture.current(host)
        {
            return Err(stale());
        }
        let range = if let Target::Selection(anchor) = &capture.target {
            let range = selection(context, ec)?;
            // 安全：同一活动 context、选区和捕获锚点；防止用同文替代不同位置。
            let equal = unsafe {
                range.CompareStart(ec, anchor, TF_ANCHOR_START)? == 0
                    && range.CompareEnd(ec, anchor, TF_ANCHOR_END)? == 0
            };
            if !equal || selected_text(&range, ec)? != capture.original {
                return Err(stale());
            }
            Some(range)
        } else {
            if host.composition.borrow().is_none() {
                return Err(stale());
            }
            None
        };
        if !capture.current(host) || !self.result_current(host) || !host.reserve_epoch() {
            return Err(stale());
        }
        let text = &self.proof.text;
        let revision = capture.revision;
        let projection_revision = host.projection.borrow().revision();
        host.engine
            .borrow()
            .validate_translation(revision, text)
            .map_err(|_| stale())?;
        host.projection
            .borrow()
            .validate_translation(projection_revision, text)
            .map_err(|_| stale())?;
        let actual = host.engine.borrow_mut().confirm_translation(revision, text);
        let projected = host
            .projection
            .borrow_mut()
            .confirm_translation(projection_revision, text);
        let (Some(actual_id), Some(projected_id)) = (
            actual.commit.as_ref().map(|r| r.id),
            projected.commit.map(|r| r.id),
        ) else {
            host.isolate_owned("译文提交无法与投影对齐");
            return Err(stale());
        };
        let epoch = capture.binding.epoch;
        if let Err(error) = host.cache_flight(epoch, None, &actual) {
            for (engine, id) in [(&host.engine, actual_id), (&host.projection, projected_id)] {
                let mut engine = engine.borrow_mut();
                engine.handle(InputEvent::CommitFailed { id });
                let _ = engine.discard_failed_translation(id);
            }
            let revision = host.engine.borrow().revision();
            if let Some(active) = host.native_translation.borrow_mut().as_mut() {
                active.capture.revision = revision;
            }
            host.epoch_budget.borrow_mut().take();
            return Err(error);
        }
        *host.pending_write.borrow_mut() = Some(PendingWrite {
            epoch,
            action: "用户确认译文",
            planned: actual.clone(),
            outcome: Outcome::Started,
            native: None,
        });
        let outcome = if let Some(range) = range {
            let units: Vec<u16> = text.encode_utf16().collect();
            if host.flight_phase(epoch, 0, Outcome::Writing).is_err() {
                host.isolate_owned("无法记录译文写入边界");
                return Ok(CommitOutcome::Unknown);
            }
            host.unknown_text.set(true);
            if let Some(pending) = host.pending_write.borrow_mut().as_mut() {
                pending.outcome = Outcome::Writing;
            }
            // 安全：仅当前已二次核对的原生选区。错误不能证明写入前状态。
            if unsafe { range.SetText(ec, 0, &units) }.is_ok()
                && host.epoch.get() == epoch
                && host.context.borrow().as_ref() == Some(context)
            {
                CommitOutcome::Applied
            } else {
                CommitOutcome::Unknown
            }
        } else {
            host.render_with_proof(context, ec, &actual, || self.result_current(host))
                .map_or_else(|(outcome, _)| outcome, |()| CommitOutcome::Applied)
        };
        if host.epoch.get() != epoch {
            return Ok(CommitOutcome::Unknown);
        }
        if outcome == CommitOutcome::Unknown {
            host.unknown_text.set(true);
            host.isolate_owned("已越过译文写入边界，结果无法确定，禁止自动重试");
            return Ok(outcome);
        }
        let _ = host.flight_phase(
            epoch,
            0,
            if outcome == CommitOutcome::Applied {
                Outcome::Applied
            } else {
                Outcome::NotApplied
            },
        );
        host.unknown_text.set(false);
        host.pending_write.borrow_mut().take();
        host.epoch_budget.borrow_mut().take();
        match outcome {
            CommitOutcome::Applied => {
                host.engine
                    .borrow_mut()
                    .handle(InputEvent::CommitSucceeded { id: actual_id });
                host.projection
                    .borrow_mut()
                    .handle(InputEvent::CommitSucceeded { id: projected_id });
                let frame = host.engine.borrow().frame();
                let _ = host.update_ui(context, ec, frame);
            }
            CommitOutcome::NotApplied => {
                for (engine, id) in [(&host.engine, actual_id), (&host.projection, projected_id)] {
                    let mut engine = engine.borrow_mut();
                    engine.handle(InputEvent::CommitFailed { id });
                    engine.discard_failed_translation(id).map_err(|_| stale())?;
                }
                let revision = host.engine.borrow().revision();
                if let Some(active) = host.native_translation.borrow_mut().as_mut()
                    && active.capture.binding == capture.binding
                {
                    active.capture.revision = revision;
                }
            }
            CommitOutcome::Unknown => unreachable!(),
        }
        Ok(outcome)
    }

    fn result_current(&self, host: &Host) -> bool {
        host.native_translation
            .borrow()
            .as_ref()
            .is_some_and(|active| {
                active.capture.binding == self.capture.binding
                    && active.backend.snapshot().is_some_and(|snapshot| {
                        snapshot.confirmation == Some(self.serial)
                            && snapshot.ready.as_ref() == Some(&self.proof)
                    })
            })
    }
}

#[cfg(test)]
impl Host {
    pub(in crate::native) fn translation_fixture_active(&self) -> bool {
        self.translation_fixture.borrow().is_some()
    }

    pub(in crate::native) fn translation_review(
        &self,
    ) -> (String, bool, bool, Option<CommitOutcome>) {
        let active = self.native_translation.borrow();
        let active = active.as_ref().unwrap();
        let state = active.backend.snapshot().unwrap_or_default();
        (
            active.capture.original.clone(),
            state.consent.is_some(),
            state.ready.is_some(),
            active.outcome,
        )
    }
}

#[cfg(test)]
pub(super) use backend::idle_for_review;

#[cfg(test)]
impl Host {
    pub(in crate::native) fn translation_review_status(&self) -> String {
        self.native_translation
            .borrow()
            .as_ref()
            .and_then(|active| active.backend.snapshot())
            .map_or_else(String::new, |state| state.message)
    }
}
