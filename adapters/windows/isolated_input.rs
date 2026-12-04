//! 普通Win32隔离宿主，只写本窗口的文档，不取得任何TSF manager/context。
use super::*;
use cloudleaf_settings::{InputPreferencesRepository, LoadedInputPreferences};
use cloudleaf_translation_ipc::{Direction, MAX_INPUT_BYTES};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::EM_SETLIMITTEXT,
        Input::{
            Ime::{HIMC, IACE_CHILDREN, ImmAssociateContextEx},
            KeyboardAndMouse::*,
        },
        WindowsAndMessaging::*,
    },
};
use windows_core::{PCWSTR, w};
#[path = "isolated_deep.rs"]
mod deep;
#[path = "isolated_resources.rs"]
pub(super) mod resources;
#[path = "isolated_settings.rs"]
pub(super) mod settings;
#[path = "isolated_translation.rs"]
mod translation;
use translation::{Captured, Controller as TranslationController};
#[cfg(test)]
#[path = "isolated_resource_tests.rs"]
mod resource_tests;
#[path = "user_panel.rs"]
mod user_panel;
#[path = "user_worker.rs"]
pub(super) mod user_worker;

#[derive(Default, Debug)]
pub(crate) struct Sample {
    selection: Option<cloudleaf_input::SelectionEvidence>,
    #[cfg(test)]
    commit: Option<cloudleaf_types::CommitRequest>,
    pub core_ns: u128,
    pub projection_ns: u128,
    pub comparison_ns: u128,
    pub transaction_ns: u128,
    pub frame_ns: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TranslationReceipt {
    actual: u64,
    projected: u64,
    outcome: CommitOutcome,
}

pub(crate) struct LocalHost {
    pub host: Shared,
    resource_bounds: Option<cloudleaf_input::SearchCapacityBounds>,
    document: RefCell<String>,
    pub retained: RefCell<String>,
    deep: Option<RefCell<deep::DeepCandidates>>,
}

impl LocalHost {
    pub fn new(host: Shared) -> Result<Self> {
        Self::configured(host, false)
    }

    fn configured(host: Shared, realtime: bool) -> Result<Self> {
        host.check()?;
        if !host.reserve_epoch() {
            return Err(Error::new(E_FAIL, "隔离会话预算不足"));
        }
        host.engine.borrow_mut().handle(InputEvent::Activate);
        host.projection.borrow_mut().handle(InputEvent::Activate);
        let resource_bounds = host.search_resource_bounds;
        Ok(Self {
            host,
            resource_bounds,
            document: RefCell::new(String::new()),
            retained: RefCell::new(String::new()),
            deep: realtime.then(RefCell::default),
        })
    }
    pub fn reset(&self) -> Result<()> {
        self.cancel_deep();
        // 普通窗口没有COM上下文；先失效旧epoch，再重新激活，绝不重放未知事务。
        self.host.invalidate()?;
        if !self.host.reserve_epoch() {
            return Err(Error::new(E_FAIL, "新隔离会话预算不足"));
        }
        self.host.engine.borrow_mut().handle(InputEvent::Activate);
        self.host
            .projection
            .borrow_mut()
            .handle(InputEvent::Activate);
        self.retained.borrow_mut().clear();
        Ok(())
    }
    pub fn switch_scheme(&self, config: cloudleaf_input::SchemeConfig) -> Result<InputFrame> {
        self.host.check()?;
        if self.host.quarantined.get() {
            return Err(Error::new(E_FAIL, "提交结果未知，不能切换输入方案"));
        }
        let mut actual = self.host.engine.borrow_mut();
        let mut projected = self.host.projection.borrow_mut();
        // 两份只读预检全部成功后才替换，避免第二引擎拒绝时留下半次设置变化。
        actual
            .validate_scheme_config(&config)
            .map_err(|_| Error::new(E_FAIL, "当前事务或方案配置不允许切换"))?;
        projected
            .validate_scheme_config(&config)
            .map_err(|_| Error::new(E_FAIL, "投影事务或方案配置不允许切换"))?;
        self.cancel_deep();
        actual
            .reconfigure_scheme(config.clone())
            .map_err(|_| Error::new(E_FAIL, "输入方案应用失败"))?;
        if projected.reconfigure_scheme(config).is_err() {
            self.host.quarantined.set(true);
            return Err(Error::new(E_FAIL, "双引擎设置未一致，已隔离且未写文档"));
        }
        let frame = actual.frame();
        let mut projection_frame = projected.frame();
        projection_frame.revision = frame.revision;
        if frame != projection_frame {
            self.host.quarantined.set(true);
            return Err(Error::new(E_FAIL, "双引擎方案候选不一致，已隔离且未写文档"));
        }
        Ok(frame)
    }

    fn retain(&self, material: &str) -> Result<()> {
        let mut retained = self.retained.borrow_mut();
        let separator = if retained.is_empty() { "" } else { "\r\n" };
        if retained.len() + separator.len() + material.len() > 16384 {
            self.host.quarantined.set(true);
            return Err(Error::new(
                E_FAIL,
                "保全材料已满；当前组合保留，核对后再开始新会话",
            ));
        }
        retained.push_str(separator);
        retained.push_str(material);
        Ok(())
    }
    fn finish_commit(
        &self,
        actual: &EventResult,
        projected: &EventResult,
        translation_source: Option<&str>,
        sink: &dyn Fn(&str) -> CommitOutcome,
    ) -> Result<(
        TranslationReceipt,
        Option<cloudleaf_input::SelectionEvidence>,
    )> {
        let commit = actual.commit.as_ref().expect("宿主仅在双引擎确认后提交");
        let projected = projected.commit.as_ref().expect("双引擎提交已比对");
        let mut receipt = TranslationReceipt {
            actual: commit.id,
            projected: projected.id,
            outcome: CommitOutcome::NotApplied,
        };
        let mut document = self.document.borrow().clone();
        document.push_str(&commit.text);
        if document.len() <= 16384 {
            receipt.outcome = sink(&document);
        }
        let selection = if receipt.outcome == CommitOutcome::Applied && translation_source.is_none()
        {
            self.host.engine.borrow().pending_selection().cloned()
        } else {
            None
        };
        let applied = receipt.outcome == CommitOutcome::Applied;
        if receipt.outcome != CommitOutcome::Unknown {
            if applied {
                *self.document.borrow_mut() = document;
            }
            let ack = |id| {
                if applied {
                    InputEvent::CommitSucceeded { id }
                } else {
                    InputEvent::CommitFailed { id }
                }
            };
            let actual_ack = self.host.engine.borrow_mut().handle(ack(commit.id));
            let projected_ack = self.host.projection.borrow_mut().handle(ack(projected.id));
            if translation_source.is_some()
                && (!same_semantics(&actual_ack, &projected_ack)
                    || !actual_ack.handled
                    || (applied && actual_ack.error.is_some())
                    || (!applied
                        && self
                            .host
                            .engine
                            .borrow()
                            .validate_failed_translation(commit.id)
                            .is_err()))
            {
                receipt.outcome = CommitOutcome::Unknown;
            }
        }
        if receipt.outcome == CommitOutcome::Unknown {
            self.host.quarantined.set(true);
            self.host.unknown_text.set(true);
            if let Some(source) = translation_source {
                // 翻译控制器还持有有界的原文和译文；恢复栏不足仍须返回 Unknown。
                let _ = self.retain(&format!(
                    "拼音：{}；原文：{}；待核对提交：{}",
                    actual.frame.preedit, source, commit.text
                ));
            } else {
                self.retain(&format!(
                    "拼音：{}；待核对提交：{}",
                    actual.frame.preedit, commit.text
                ))?;
            }
        }
        Ok((receipt, selection))
    }

    fn confirm_literal(
        &self,
        action: &LiteralAction,
        sink: &dyn Fn(&str) -> CommitOutcome,
    ) -> Result<CommitOutcome> {
        self.cancel_deep();
        let (actual, projected) = self.host.prepare_literal(action)?;
        let (receipt, _) = self.finish_commit(&actual, &projected, None, sink)?;
        Ok(receipt.outcome)
    }

    fn translation_commit(
        &self,
        capture: &Captured,
        text: &str,
        retry: Option<TranslationReceipt>,
        sink: &dyn Fn(&str) -> CommitOutcome,
    ) -> Result<TranslationReceipt> {
        self.host.check()?;
        if self.host.quarantined.get()
            || self.host.instance != capture.context.session
            || self.host.epoch.get() != capture.context.epoch
        {
            return Err(Error::new(E_FAIL, "翻译请求不属于当前输入会话"));
        }
        self.cancel_deep();
        let (actual, projected) = {
            let mut actual = self.host.engine.borrow_mut();
            let mut projected = self.host.projection.borrow_mut();
            let frame = actual.frame();
            let mut projected_frame = projected.frame();
            let projected_revision = projected_frame.revision;
            projected_frame.revision = frame.revision;
            let candidate = &capture.source.candidate_id;
            if frame != projected_frame
                || actual.translation_source_identity(candidate.clone()) != capture.source
                || projected.translation_source_identity(candidate.clone()) != capture.source
                || candidate.as_ref().is_some_and(|id| {
                    !frame
                        .candidates
                        .iter()
                        .any(|candidate| candidate.id == *id && candidate.text == capture.original)
                })
            {
                return Err(Error::new(
                    E_FAIL,
                    "两个输入引擎的当前原文身份不一致，未写文档",
                ));
            }
            let rejected = |_: cloudleaf_types::CoreError| {
                Error::new(E_INVALIDARG, "译文不属于当前可提交帧或当前事务不能重试")
            };
            if let Some(prior) = retry {
                if prior.outcome != CommitOutcome::NotApplied
                    || [&*actual, &*projected].iter().any(|engine| {
                        engine
                            .failed_commit()
                            .is_none_or(|failed| failed.text != text)
                    })
                {
                    return Err(Error::new(E_INVALIDARG, "上一次提交没有可重试的译文"));
                }
                actual
                    .validate_translation_retry(prior.actual)
                    .map_err(rejected)?;
                projected
                    .validate_translation_retry(prior.projected)
                    .map_err(rejected)?;
                (
                    actual.handle(InputEvent::RetryCommit),
                    projected.handle(InputEvent::RetryCommit),
                )
            } else {
                actual
                    .validate_translation(capture.context.input_revision, text)
                    .map_err(rejected)?;
                projected
                    .validate_translation(projected_revision, text)
                    .map_err(rejected)?;
                (
                    actual.confirm_translation(capture.context.input_revision, text),
                    projected.confirm_translation(projected_revision, text),
                )
            }
        };
        if !same_semantics(&actual, &projected) || actual.commit.is_none() {
            self.host.quarantined.set(true);
            return Err(Error::new(E_FAIL, "双引擎翻译提交不同，已隔离且未写文档"));
        }
        self.finish_commit(&actual, &projected, Some(&capture.original), sink)
            .map(|(receipt, _)| receipt)
    }

    fn discard_translation(&self, previous: TranslationReceipt) -> Result<()> {
        self.host.check()?;
        if previous.outcome != CommitOutcome::NotApplied || self.host.quarantined.get() {
            return Err(Error::new(E_FAIL, "不能取消未知结果，请先核对宿主文档"));
        }
        let mut actual = self.host.engine.borrow_mut();
        let mut projected = self.host.projection.borrow_mut();
        // Esc 可以先在两套核心都结束已知失败；单侧失效或未确认提交仍须拒绝。
        if [&*actual, &*projected].into_iter().all(|engine| {
            engine.failed_commit().is_none()
                && engine.frame().state != cloudleaf_types::InputState::Committing
        }) {
            return Ok(());
        }
        let rejected = |_: cloudleaf_types::CoreError| Error::new(E_FAIL, "当前译文已不是失败提交");
        actual
            .validate_failed_translation(previous.actual)
            .map_err(rejected)?;
        projected
            .validate_failed_translation(previous.projected)
            .map_err(rejected)?;
        actual
            .discard_failed_translation(previous.actual)
            .map_err(rejected)?;
        projected
            .discard_failed_translation(previous.projected)
            .map_err(rejected)
    }

    pub fn process(
        &self,
        event: InputEvent,
        selection: Option<(u64, String)>,
        sink: &dyn Fn(&str) -> CommitOutcome,
    ) -> Result<(InputFrame, Sample)> {
        self.host.check()?;
        self.cancel_deep();
        if self.host.quarantined.get() {
            return Err(Error::new(E_FAIL, "提交结果未知；请核对文档后开始新会话"));
        }
        if event == InputEvent::FocusLost {
            let raw = self.host.engine.borrow().frame().preedit;
            if !raw.is_empty() {
                self.retain(&raw)?;
            }
        }
        let mut sample = Sample::default();
        let now = Instant::now();
        let actual = if let Some((revision, id)) = &selection {
            self.host
                .engine
                .borrow_mut()
                .select_candidate(*revision, id)
        } else {
            self.host.engine.borrow_mut().handle(event)
        };
        sample.core_ns = now.elapsed().as_nanos();
        if actual.error.is_some() {
            return Err(Error::new(
                E_INVALIDARG,
                "核心拒绝旧候选或无效事件，原文保留",
            ));
        }
        let now = Instant::now();
        let projected = if let Some((_, id)) = &selection {
            let revision = self.host.projection.borrow().frame().revision;
            self.host
                .projection
                .borrow_mut()
                .select_candidate(revision, id)
        } else {
            self.host.projection.borrow_mut().handle(event)
        };
        sample.projection_ns = now.elapsed().as_nanos();
        let now = Instant::now();
        if !same_semantics(&actual, &projected) {
            self.host.quarantined.set(true);
            return Err(Error::new(E_FAIL, "双引擎结果不同，已隔离且未写文档"));
        }
        sample.comparison_ns = now.elapsed().as_nanos();
        let now = Instant::now();
        if actual.commit.is_some() {
            let (_, selection) = self.finish_commit(&actual, &projected, None, sink)?;
            sample.selection = selection;
            #[cfg(test)]
            {
                sample.commit = actual.commit;
            }
        } else if !actual.handled {
            let mut document = self.document.borrow().clone();
            let changed = match event {
                InputEvent::Key(Key::Char(c)) => {
                    document.push(c);
                    true
                }
                InputEvent::Key(Key::Space) => {
                    document.push(' ');
                    true
                }
                InputEvent::Key(Key::Enter) => {
                    document.push_str("\r\n");
                    true
                }
                InputEvent::Key(Key::Backspace) => document.pop().is_some(),
                _ => false,
            };
            if changed {
                if document.len() <= 16384 && sink(&document) == CommitOutcome::Applied {
                    *self.document.borrow_mut() = document;
                } else {
                    self.host.quarantined.set(true);
                    self.retain(&format!("原生事件待核对：{event:?}"))?;
                }
            }
        }
        sample.transaction_ns = now.elapsed().as_nanos();
        let now = Instant::now();
        let frame = self.host.engine.borrow().frame();
        sample.frame_ns = now.elapsed().as_nanos();
        Ok((frame, sample))
    }
}

#[derive(Default, Clone, Copy)]
struct TranslationControls {
    status: HWND,
    english: HWND,
    source: HWND,
    raw_result: HWND,
    acknowledge: HWND,
    confirm: HWND,
}

const LITERAL_COMMAND: u16 = 5;

struct Window {
    local: LocalHost,
    window: Cell<HWND>,
    document: Cell<HWND>,
    status: Cell<HWND>,
    literal_button: Cell<HWND>,
    literal_action: RefCell<Option<(LiteralAction, HWND)>>,
    fault: Cell<bool>,
    ui: RefCell<Option<CandidateUi>>,
    users: RefCell<Option<UserState>>,
    dictionary_window: Cell<HWND>,
    translation: RefCell<TranslationController>,
    settings: RefCell<Option<settings::Runtime>>,
    resources: RefCell<Option<resources::Runtime>>,
    translation_controls: Cell<TranslationControls>,
}
struct UserState {
    panel: Option<Rc<user_panel::Panel>>,
    worker: user_worker::Worker,
    active: Option<user_worker::Prepared>,
    pending: Option<user_worker::Prepared>,
    pending_resource_revision: Option<u64>,
    staged_resources: Option<(u64, std::result::Result<user_worker::Prepared, String>)>,
    busy: bool,
    refreshing: bool,
    next_refresh: Instant,
    session: String,
}
impl UserState {
    fn show_status(&self, listing: &str, status: &str) {
        if let Some(panel) = &self.panel {
            panel.refresh(listing, status);
        }
    }
}
impl Drop for UserState {
    fn drop(&mut self) {
        if let Some(panel) = &self.panel {
            panel.close();
        }
        self.worker.shutdown();
    }
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
fn text(window: HWND) -> String {
    // 安全：只读本入口创建且有界的EDIT，未向其他应用查询文字。
    unsafe {
        let mut value = vec![0u16; GetWindowTextLengthW(window) as usize + 1];
        let n = GetWindowTextW(window, &mut value);
        String::from_utf16_lossy(&value[..n as usize])
    }
}
impl Window {
    fn new(local: LocalHost, translation: TranslationController) -> Self {
        Self {
            local,
            window: Cell::new(HWND::default()),
            document: Cell::new(HWND::default()),
            status: Cell::new(HWND::default()),
            literal_button: Cell::new(HWND::default()),
            literal_action: RefCell::new(None),
            fault: Cell::new(false),
            ui: RefCell::new(None),
            users: RefCell::new(None),
            dictionary_window: Cell::new(HWND::default()),
            translation: RefCell::new(translation),
            settings: RefCell::new(None),
            resources: RefCell::new(None),
            translation_controls: Cell::default(),
        }
    }

    fn create_translation_controls(&self) -> Result<()> {
        let owner = self.window.get();
        let style = WS_CHILD | WS_VISIBLE;
        let readonly =
            WINDOW_STYLE(ES_READONLY as u32 | ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32);
        // 安全：所有子控件同属本窗口线程；ID 只用于核对这些子控件的通知。
        unsafe {
            let create = |class, caption: &str, styles, x, y, width, height, id: u16| {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    PCWSTR(wide(caption).as_ptr()),
                    styles,
                    x,
                    y,
                    width,
                    height,
                    Some(owner),
                    (id != 0).then_some(HMENU(usize::from(id) as *mut _)),
                    None,
                    None,
                )
            };
            let button = |caption, x, y, width, id| {
                create(
                    w!("BUTTON"),
                    caption,
                    style | WS_TABSTOP,
                    x,
                    y,
                    width,
                    28,
                    id,
                )
            };
            let label = |caption, y| create(w!("STATIC"), caption, style, 740, y, 366, 25, 0);
            button("翻译高亮候选 → 英文", 740, 12, 184, 21)?;
            button("翻译缓冲区 → 中文", 930, 12, 176, 22)?;
            let status = create(w!("STATIC"), "", style, 740, 46, 366, 78, 0)?;
            label("英文缓冲区", 127)?;
            let english = create(
                w!("EDIT"),
                "",
                style
                    | WS_TABSTOP
                    | WS_BORDER
                    | WS_VSCROLL
                    | WINDOW_STYLE(
                        ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_WANTRETURN as u32,
                    ),
                740,
                151,
                366,
                81,
                translation::ENGLISH_EDIT,
            )?;
            SendMessageW(
                english,
                EM_SETLIMITTEXT,
                Some(WPARAM(MAX_INPUT_BYTES)),
                None,
            );
            button("提交英文原文", 740, 238, 176, 27)?;
            button("清空英文缓冲区", 930, 238, 176, 28)?;
            button("返回中文输入", 740, 552, 176, translation::COMMAND_LAST)?;
            label("本次翻译原文", 272)?;
            let source = create(
                w!("EDIT"),
                "",
                style | readonly | WS_BORDER | WS_VSCROLL,
                740,
                295,
                366,
                56,
                0,
            )?;
            label("模型原始译文", 358)?;
            let raw_result = create(
                w!("EDIT"),
                "",
                style | readonly | WS_BORDER | WS_VSCROLL,
                740,
                381,
                366,
                98,
                0,
            )?;
            button("取消翻译", 740, 485, 176, 23)?;
            button("保留原文", 930, 485, 176, 26)?;
            let acknowledge = button("已核对本次风险", 740, 519, 176, 24)?;
            let confirm = button("确认译文上屏", 930, 519, 176, 25)?;
            self.translation_controls.set(TranslationControls {
                status,
                english,
                source,
                raw_result,
                acknowledge,
                confirm,
            });
        }
        self.refresh_translation()
    }

    fn english(&self) -> String {
        let control = self.translation_controls.get().english;
        if control.is_invalid() {
            String::new()
        } else {
            text(control)
        }
    }

    fn refresh_translation(&self) -> Result<()> {
        let controls = self.translation_controls.get();
        if controls.status.is_invalid() {
            return Ok(());
        }
        let view = self.translation.borrow().view();
        // 安全：释放控制器借用后才调用可能重新分派窗口通知的 Win32 API。
        unsafe {
            for (control, value) in [
                (controls.status, view.status.as_str()),
                (controls.source, view.source.as_str()),
                (controls.raw_result, view.output.as_str()),
                (
                    controls.confirm,
                    if view.retry {
                        "明确重试提交"
                    } else {
                        "确认译文上屏"
                    },
                ),
            ] {
                SetWindowTextW(control, PCWSTR(wide(value).as_ptr()))?;
            }
            let _ = EnableWindow(
                controls.confirm,
                view.confirm && !self.local.host.quarantined.get(),
            );
            let _ = EnableWindow(
                controls.acknowledge,
                view.acknowledge && !self.local.host.quarantined.get(),
            );
        }
        Ok(())
    }

    fn command_from_own_control(
        &self,
        parameters: WPARAM,
        origin: LPARAM,
    ) -> Option<translation::Command> {
        let id = parameters.0 as u16;
        if !(translation::COMMAND_FIRST..=translation::COMMAND_LAST).contains(&id) || origin.0 == 0
        {
            return None;
        }
        // 安全：本窗口只接受已经创建且身份相符的按钮或编辑框通知。
        let own_control = unsafe { GetDlgItem(Some(self.window.get()), i32::from(id)) }
            .is_ok_and(|control| control == HWND(origin.0 as *mut _));
        translation::command(parameters.0, own_control)
    }

    fn handle_translation(self: &Rc<Self>, command: translation::Command) -> Result<()> {
        use translation::Command::*;
        let english = self.english();
        let focus;
        let result = match command {
            StartChinese | StartEnglish => {
                let direction = if command == StartChinese {
                    Direction::ZhEn
                } else {
                    Direction::EnZh
                };
                focus = Some(direction);
                self.translation
                    .borrow_mut()
                    .start(&self.local, direction, &english)
            }
            Cancel | KeepOriginal => {
                let reason = if command == Cancel {
                    "已取消翻译，原文保留"
                } else {
                    "已保留原文"
                };
                focus = self
                    .translation
                    .borrow()
                    .direction()
                    .or(Some(Direction::ZhEn));
                self.translation.borrow_mut().cancel(&self.local, reason)
            }
            Acknowledge => {
                focus = self.translation.borrow().direction();
                self.translation.borrow_mut().acknowledge();
                Ok(())
            }
            Confirm => {
                focus = self.translation.borrow().direction();
                self.apply_translation(&english)
            }
            SubmitEnglish => {
                focus = Some(Direction::EnZh);
                self.apply_english_original(&english)
            }
            ClearEnglish => {
                focus = Some(Direction::EnZh);
                self.clear_english()
            }
            FocusChinese => {
                focus = Some(Direction::ZhEn);
                Ok(())
            }
            EnglishChanged => {
                let revision = self.local.host.engine.borrow().revision();
                let changed = self.translation.borrow_mut().invalidate_changed(
                    &self.local,
                    Some(&english),
                    revision,
                )?;
                if changed {
                    return self.refresh_translation();
                }
                return Ok(());
            }
        };
        if let Err(error) = result {
            self.translation.borrow_mut().report_error(&error);
        }
        if matches!(
            command,
            StartChinese | StartEnglish | Cancel | KeepOriginal | ClearEnglish
        ) {
            let frame = self.local.host.engine.borrow().frame();
            self.update(frame)?;
        }
        self.refresh_translation()?;
        if let Some(direction) = focus {
            let handle = if direction == Direction::ZhEn {
                self.window.get()
            } else {
                self.translation_controls.get().english
            };
            // 安全：只恢复本宿主内目标控件的键盘焦点。
            unsafe {
                let _ = SetFocus(Some(handle));
            }
        }
        Ok(())
    }

    fn apply_literal(self: &Rc<Self>) -> Result<()> {
        let (action, document) = self
            .literal_action
            .borrow()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        // 安全：只比较本线程的活动窗口，不读取宿主以外的文本。
        if document != self.document.get()
            || document.is_invalid()
            || unsafe { GetActiveWindow() } != self.window.get()
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let result = self.local.confirm_literal(&action, &|next| self.sink(next));
        let frame = self.local.host.engine.borrow().frame();
        self.update(frame)?;
        result.map(|_| ())
    }

    fn apply_translation(self: &Rc<Self>, english: &str) -> Result<()> {
        let confirmation = self.translation.borrow().prepare(&self.local, english)?;
        let receipt = self.local.translation_commit(
            &confirmation.capture,
            &confirmation.text,
            confirmation.retry,
            &|document| self.sink(document),
        )?;
        self.translation
            .borrow_mut()
            .acknowledge_commit(&self.local, &confirmation, receipt);
        if receipt.outcome == CommitOutcome::Applied
            && confirmation.capture.direction == Direction::EnZh
        {
            self.write_english("")?;
        }
        let frame = self.local.host.engine.borrow().frame();
        self.update(frame)
    }

    fn apply_english_original(self: &Rc<Self>, english: &str) -> Result<()> {
        self.translation
            .borrow_mut()
            .cancel(&self.local, "放弃翻译，处理英文原文")?;
        let capture = Captured::new(&self.local, Direction::EnZh, english)?;
        let receipt = self
            .local
            .translation_commit(&capture, english, None, &|document| self.sink(document))?;
        let message = match receipt.outcome {
            CommitOutcome::Applied => {
                self.write_english("")?;
                "英文原文已提交"
            }
            CommitOutcome::NotApplied => {
                self.local.discard_translation(receipt)?;
                "英文原文未提交，已保留缓冲区"
            }
            CommitOutcome::Unknown => "英文原文提交结果未知。请核对文档后开始新会话。",
        };
        self.translation.borrow_mut().set_message(message);
        let frame = self.local.host.engine.borrow().frame();
        self.update(frame)
    }

    fn clear_english(&self) -> Result<()> {
        if self.local.host.quarantined.get() {
            return Err(Error::new(E_FAIL, "请先核对未知提交再清空原文"));
        }
        if self.translation.borrow().direction() == Some(Direction::EnZh) {
            self.translation
                .borrow_mut()
                .cancel(&self.local, "英文缓冲区已清空")?;
        }
        self.write_english("")
    }

    fn write_english(&self, value: &str) -> Result<()> {
        // 安全：只操作该进程拥有的英文编辑控件。
        unsafe {
            SetWindowTextW(
                self.translation_controls.get().english,
                PCWSTR(wide(value).as_ptr()),
            )
        }
    }

    fn poll_translation(&self) -> Result<()> {
        let english = if self.translation.borrow().direction() == Some(Direction::EnZh) {
            self.english()
        } else {
            String::new()
        };
        let changed = self.translation.borrow_mut().poll(&self.local, &english);
        if changed {
            self.refresh_translation()?;
        }
        Ok(())
    }

    fn set_literal_action(&self, action: Option<(LiteralAction, HWND)>) {
        let enabled = action.is_some();
        if self.literal_action.replace(action).is_some() != enabled {
            // 安全：只操作本窗口拥有的按钮；避免每键重复分派 WM_ENABLE。
            unsafe {
                let _ = EnableWindow(self.literal_button.get(), enabled);
            }
        }
    }

    fn deactivate(self: &Rc<Self>, target: HWND) -> Result<()> {
        self.local.cancel_deep();
        self.set_literal_action(None);
        let translation = self.translation.borrow_mut().set_focus(&self.local, false);
        // 登记的词库面板与本宿主共享原文，但不共享翻译确认权限。
        let opens_dictionary = target == self.dictionary_window.get() && !target.is_invalid();
        if !opens_dictionary && !self.local.host.quarantined.get() {
            self.process(InputEvent::FocusLost, None)?;
        }
        translation?;
        self.refresh_translation()
    }

    fn sink(&self, document: &str) -> CommitOutcome {
        let value = wide(document);
        // 安全：写入本线程独占EDIT；写后按实际UTF-16内容确认，故障注入发生在写后。
        let written = unsafe { SetWindowTextW(self.document.get(), PCWSTR(value.as_ptr())) };
        if written.is_err() || text(self.document.get()) != document || self.fault.replace(false) {
            CommitOutcome::Unknown
        } else {
            CommitOutcome::Applied
        }
    }
    fn process(self: &Rc<Self>, event: InputEvent, selection: Option<(u64, String)>) -> Result<()> {
        match self
            .local
            .process(event, selection, &|document| self.sink(document))
        {
            Ok((frame, sample)) => {
                if let Some(evidence) = &sample.selection
                    && let Some(users) = &mut *self.users.borrow_mut()
                    && let Some(active) = &users.active
                    && active.learning
                {
                    if users.busy
                        || users.pending_resource_revision.is_some()
                        || evidence.snapshot_version != active.snapshot.version()
                    {
                        users.show_status(
                            &active.listing,
                            "本次提交已完成；后台任务未完成或版本已过期，此次学习未记录",
                        );
                    } else {
                        let event =
                            user_worker::learning_event(evidence, &users.session, active.epoch);
                        match users.worker.send(user_worker::Work::Learn {
                            event,
                            generation: active.generation,
                        }) {
                            Ok(()) => users.busy = true,
                            Err(e) => {
                                users.show_status(&active.listing, e);
                            }
                        }
                    }
                }
                let now = Instant::now();
                self.update(frame)?;
                println!(
                    "HOST_SAMPLE core_ns={} projection_ns={} comparison_ns={} transaction_ns={} frame_ns={} candidate_window_ns={} TSF=false",
                    sample.core_ns,
                    sample.projection_ns,
                    sample.comparison_ns,
                    sample.transaction_ns,
                    sample.frame_ns,
                    now.elapsed().as_nanos()
                );
                Ok(())
            }
            Err(error) => {
                let frame = self.local.host.engine.borrow().frame();
                self.update(frame)?;
                Err(error)
            }
        }
    }
    fn open_users(self: &Rc<Self>) -> Result<()> {
        self.translation
            .borrow_mut()
            .cancel(&self.local, "词库面板已打开，旧译文不可提交")?;
        self.refresh_translation()?;
        let current = self
            .users
            .borrow()
            .as_ref()
            .and_then(|users| users.panel.clone());
        if let Some(panel) = current {
            panel.show();
            return Ok(());
        }
        if self.users.borrow().is_none() {
            self.start_users(user_directory()?)?;
        }
        let weak = Rc::downgrade(self);
        let focus_view = weak.clone();
        let panel = user_panel::Panel::open(
            self.window.get(),
            Rc::new(move |command| {
                if let Some(view) = weak.upgrade() {
                    view.user_command(command);
                }
            }),
            Rc::new(move |target| {
                if let Some(view) = focus_view.upgrade()
                    && target != view.window.get()
                {
                    let _ = view.deactivate(target);
                }
            }),
        )?;
        self.dictionary_window.set(panel.handle());
        if let Some(users) = self.users.borrow_mut().as_mut() {
            if let Some(active) = &users.active {
                panel.refresh(&active.listing, &active.status);
            }
            users.panel = Some(panel.clone());
        }
        panel.show();
        Ok(())
    }
    fn start_users(&self, path: std::path::PathBuf) -> Result<()> {
        let (base, language) = self
            .resources
            .borrow()
            .as_ref()
            .map(|resources| resources.current.clone())
            .or_else(|| self.local.host.engine.borrow().search_resources())
            .ok_or_else(|| Error::new(E_FAIL, "没有可管理的搜索快照"))?;
        let worker = user_worker::Worker::start(base, language, path);
        *self.users.borrow_mut() = Some(UserState {
            panel: None,
            worker,
            active: None,
            pending: None,
            pending_resource_revision: None,
            staged_resources: None,
            busy: true,
            refreshing: false,
            next_refresh: Instant::now() + Duration::from_millis(500),
            session: format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
        });
        unsafe {
            SetTimer(Some(self.window.get()), 19, 100, None);
        }
        Ok(())
    }
    fn user_command(self: &Rc<Self>, command: user_panel::Command) {
        let mut users = self.users.borrow_mut();
        let Some(users) = users.as_mut() else { return };
        if users.busy
            || users.refreshing
            || users.pending.is_some()
            || users.pending_resource_revision.is_some()
        {
            users.show_status("", "任务仍在进行，稍后重试");
            return;
        }
        let engine = self.local.host.engine.borrow();
        let frame = engine.frame();
        if self.local.host.quarantined.get()
            || engine.failed_commit().is_some()
            || frame.state == cloudleaf_types::InputState::Committing
        {
            users.show_status("", "未决提交阻止用户词库变更，请先核对或取消");
            return;
        }
        if matches!(
            command,
            user_panel::Command::ToggleLearning
                | user_panel::Command::ClearLearning
                | user_panel::Command::ClearAll
        ) && let Some(active) = &mut users.active
        {
            active.learning = false;
        }
        match users.worker.send(user_worker::Work::Manage(command)) {
            Ok(()) => {
                users.busy = true;
                users.show_status("", "正在后台保存和构建，输入不等待磁盘");
            }
            Err(e) => {
                users.show_status("", e);
            }
        }
    }
    fn poll_users(self: &Rc<Self>) -> Result<()> {
        let mut state = self.users.borrow_mut();
        let Some(users) = state.as_mut() else {
            return Ok(());
        };
        if let Some(reply) = users.worker.poll() {
            match reply {
                user_worker::Reply::Error(e) => {
                    users.busy = false;
                    let listing = users.active.as_ref().map_or("", |a| a.listing.as_str());
                    users.show_status(listing, &e);
                }
                user_worker::Reply::Ready(p) => {
                    users.busy = false;
                    users.pending = Some(p);
                }
                user_worker::Reply::Refreshed(result) => {
                    users.refreshing = false;
                    match result {
                        Ok(Some(prepared)) => users.pending = Some(prepared),
                        Ok(None) => {}
                        Err(error) => {
                            let listing = users.active.as_ref().map_or("", |p| p.listing.as_str());
                            users.show_status(listing, &error);
                        }
                    }
                }
                user_worker::Reply::Rebased(revision, result) => {
                    if users.pending_resource_revision == Some(revision) {
                        users.staged_resources = Some((revision, result));
                    }
                }
            }
        }
        let Some(p) = users.pending.as_ref() else {
            if !users.busy
                && !users.refreshing
                && users.pending_resource_revision.is_none()
                && Instant::now() >= users.next_refresh
            {
                users.next_refresh = Instant::now() + Duration::from_millis(500);
                users.refreshing = users.worker.send(user_worker::Work::Refresh).is_ok();
            }
            return Ok(());
        };
        if self.local.host.quarantined.get() {
            users.show_status(&p.listing, "已保存，提交结果未知；核对新会话后才发布快照");
            return Ok(());
        }
        let bound = self
            .local
            .resource_bounds
            .ok_or_else(|| Error::new(E_FAIL, "没有用户词库的资源容量"))?;
        match resources::install(&self.local, bound, &p.snapshot, p.language.as_ref(), || {
            Ok(())
        }) {
            Ok(Some(frame)) => {
                let p = users.pending.take().unwrap();
                users.show_status(&p.listing, &p.status);
                self.local.set_deep_user_generation(Some(p.generation));
                users.active = Some(p);
                drop(state);
                self.update(frame)
            }
            Ok(None) => {
                users.show_status(&p.listing, "已保存，保留当前组合与事务，等待空闲后切换");
                Ok(())
            }
            Err(error) => {
                let listing = users
                    .active
                    .as_ref()
                    .map_or("", |active| active.listing.as_str());
                users.show_status(listing, &format!("已保存但未应用用户词库：{error}"));
                users.pending = None;
                Ok(())
            }
        }
    }
    fn poll_settings(self: &Rc<Self>) -> Result<()> {
        let frame = self
            .settings
            .borrow_mut()
            .as_mut()
            .and_then(|settings| settings.tick(&self.local));
        if let Some(frame) = frame {
            self.update(frame)?;
        }
        Ok(())
    }

    fn poll_deep(self: &Rc<Self>) -> Result<()> {
        if self.local.poll_deep() {
            let frame = self.local.host.engine.borrow().frame();
            self.update_status(&frame)?;
        }
        Ok(())
    }

    fn deep_key(self: &Rc<Self>, key: u16) -> Result<()> {
        self.local.poll_deep();
        if key == VK_F10.0 {
            self.local.cancel_deep();
        } else if self.local.deep_status() == Some(deep::Status::Ready) {
            if let Ok(frame) = self.local.publish_deep() {
                return self.update(frame);
            }
        } else {
            let _ = self.local.start_deep();
        }
        self.update_status(&self.local.host.engine.borrow().frame())
    }

    fn poll_resources(self: &Rc<Self>) -> Result<()> {
        let frame = {
            let mut slot = self.resources.borrow_mut();
            let Some(runtime) = slot.as_mut() else {
                return Ok(());
            };
            runtime.receive();
            let mut state = self.users.borrow_mut();
            let frame = apply_resources(&self.local, runtime, state.as_mut());
            let user_generation = state
                .as_ref()
                .and_then(|users| users.active.as_ref())
                .map(|active| active.generation);
            runtime.publish(&self.local, user_generation);
            frame
        };
        if let Some(frame) = frame {
            self.update(frame)?;
        }
        Ok(())
    }

    fn settings_key(self: &Rc<Self>, key: u16) -> Result<()> {
        if self.settings.borrow().is_some() {
            return Err(Error::new(
                E_FAIL,
                "此宿主使用共享输入设置，请在设置中心修改",
            ));
        }
        use cloudleaf_input::{
            CorrectionConfig, DoublePinyinLayout, FuzzyDirection, FuzzyPair, FuzzyRule,
            PinyinScheme,
        };
        let mut config = self
            .local
            .host
            .engine
            .borrow()
            .pinyin_scheme()
            .cloned()
            .ok_or_else(|| Error::new(E_FAIL, "此后端不支持方案设置"))?;
        if key == VK_F6.0 {
            config.scheme = match config.scheme {
                PinyinScheme::FullPinyin => PinyinScheme::AbbreviatedPinyin,
                PinyinScheme::AbbreviatedPinyin => {
                    PinyinScheme::DoublePinyin(DoublePinyinLayout::Xiaohe)
                }
                PinyinScheme::DoublePinyin(_) => PinyinScheme::FullPinyin,
            };
            if matches!(config.scheme, PinyinScheme::DoublePinyin(_)) {
                config.correction = None;
            }
        } else if key == VK_F7.0 {
            if config.fuzzy.iter().any(|rule| rule.pair == FuzzyPair::NL) {
                config.fuzzy.retain(|rule| rule.pair != FuzzyPair::NL);
            } else {
                config.fuzzy.push(FuzzyRule {
                    pair: FuzzyPair::NL,
                    direction: FuzzyDirection::Both,
                });
            }
        } else if key == VK_F8.0 {
            if matches!(config.scheme, PinyinScheme::DoublePinyin(_)) {
                return Err(Error::new(E_FAIL, "小鹤双拼尚不支持拼写纠错，设置未改变"));
            }
            config.correction = if config.correction.is_some() {
                None
            } else {
                Some(CorrectionConfig::default())
            };
        }
        let frame = self.local.switch_scheme(config)?;
        self.update(frame)
    }

    fn update(self: &Rc<Self>, frame: InputFrame) -> Result<()> {
        let button = self.literal_button.get();
        if !button.is_invalid() {
            // 安全：只检查并更新本窗口自身的控件。
            let active = unsafe { GetActiveWindow() } == self.window.get();
            let current = if active {
                self.local
                    .host
                    .capture_literal(&frame)
                    .map(|action| (action, self.document.get()))
            } else {
                None
            };
            self.set_literal_action(current);
        }
        let translation_changed =
            self.translation
                .borrow_mut()
                .invalidate_changed(&self.local, None, frame.revision)?;
        if translation_changed {
            self.refresh_translation()?;
        }
        self.update_status(&frame)?;
        if frame.preedit.is_empty()
            || frame.candidates.is_empty()
            || self.local.host.quarantined.get()
        {
            self.ui.borrow_mut().take();
            return Ok(());
        }
        if self.ui.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let select = Rc::new(move |revision, id| {
                let view = weak.upgrade().ok_or_else(|| Error::from_hresult(E_FAIL))?;
                view.process(InputEvent::Key(Key::Space), Some((revision, id)))
            });
            *self.ui.borrow_mut() = Some(CandidateUi::isolated(
                self.local.host.clone(),
                frame.clone(),
                select,
            )?);
        }
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(self.window.get(), &mut rect)?;
        }
        rect.left += 12;
        rect.bottom = rect.top + 170;
        self.ui.borrow_mut().as_mut().unwrap().update(frame, rect)
    }

    fn update_status(&self, frame: &InputFrame) -> Result<()> {
        let config = self
            .local
            .host
            .engine
            .borrow()
            .pinyin_scheme()
            .cloned()
            .unwrap_or_default();
        let name = match config.scheme {
            cloudleaf_input::PinyinScheme::FullPinyin => "全拼",
            cloudleaf_input::PinyinScheme::AbbreviatedPinyin => "全拼/简拼混合",
            cloudleaf_input::PinyinScheme::DoublePinyin(_) => "小鹤双拼",
        };
        let message = format!(
            "方案：{name}  n/l模糊：{}  纠错：{}\r\n拼音：{}  修订：{}  {:?}\r\n{}{}{}",
            if config.fuzzy.is_empty() {
                "关"
            } else {
                "开"
            },
            if config.correction.is_none() {
                "关"
            } else {
                "开"
            },
            frame.preedit,
            frame.revision,
            frame.state,
            self.local.deep_status().map_or(String::new(), |status| {
                format!("{}\r\n", status.label())
            }),
            if self.local.host.quarantined.get() {
                "结果未知，停止继续输入。"
            } else if self.local.host.engine.borrow().failed_commit().is_some() {
                "目标未确认提交，原文保留。"
            } else {
                ""
            },
            self.local.retained.borrow()
        );
        // 安全：所有HWND均由此窗口在同一线程创建。
        unsafe {
            SetWindowTextW(self.status.get(), PCWSTR(wide(&message).as_ptr()))?;
        }
        Ok(())
    }
}
fn apply_resources(
    local: &LocalHost,
    runtime: &mut resources::Runtime,
    mut users: Option<&mut UserState>,
) -> Option<InputFrame> {
    let desired = runtime.pending.as_ref().map(|(revision, _)| *revision);
    if let Some(users) = users.as_mut()
        && users
            .staged_resources
            .as_ref()
            .is_some_and(|(revision, _)| Some(*revision) != desired)
    {
        users.staged_resources = None;
        users.pending_resource_revision = None;
    }
    let (revision, next) = runtime.pending.as_ref()?;
    if !resources::idle(local) {
        runtime.defer("当前组合或事务待收尾，保留其词典和输入");
        return None;
    }
    let mut retired_user = None;
    let installed = if let Some(users) = users.as_mut() {
        if users.busy || users.refreshing || users.pending.is_some() {
            runtime.defer("等待现有用户词库保存");
            return None;
        }
        if let Some((_, prepared)) = users.staged_resources.take() {
            users.pending_resource_revision = None;
            match prepared {
                Ok(p) => {
                    match resources::install(
                        local,
                        runtime.bound(),
                        &p.snapshot,
                        p.language.as_ref(),
                        || {
                            users
                                .worker
                                .send(user_worker::Work::AcceptRebase {
                                    base: next.snapshot.clone(),
                                    language: next.language.clone(),
                                })
                                .map_err(str::to_owned)
                        },
                    ) {
                        Ok(Some(frame)) => {
                            users.show_status(&p.listing, &p.status);
                            local.set_deep_user_generation(Some(p.generation));
                            retired_user = users.active.replace(p);
                            Ok(Some(frame))
                        }
                        other => other,
                    }
                }
                Err(error) => Err(error),
            }
        } else if users.pending_resource_revision.is_none() {
            match users.worker.send(user_worker::Work::PrepareRebase {
                revision: *revision,
                base: next.snapshot.clone(),
                language: next.language.clone(),
            }) {
                Ok(()) => {
                    users.pending_resource_revision = Some(*revision);
                    runtime.defer("正在后台保留用户词条和学习后准备新快照");
                    return None;
                }
                Err(error) => Err(error.into()),
            }
        } else {
            return None;
        }
    } else {
        resources::install(
            local,
            runtime.bound(),
            &next.snapshot,
            next.language.as_ref(),
            || Ok(()),
        )
    };
    match installed {
        Ok(Some(frame)) => {
            runtime.applied(retired_user);
            Some(frame)
        }
        Ok(None) => None,
        Err(error) => {
            runtime.reject(error);
            None
        }
    }
}

fn user_directory() -> Result<std::path::PathBuf> {
    use windows::Win32::UI::Shell::{
        FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
    };
    // 安全：当前用户标准目录的COM分配字符串转换后立即归还。
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG(0), None)?;
        let value = path.to_string();
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0.cast()));
        let mut root = std::path::PathBuf::from(value?);
        root.push("Cloudleaf");
        if let Ok(profile) = std::env::var("CLOUDLEAF_USER_TEST_PROFILE") {
            if profile.is_empty()
                || profile.len() > 64
                || !profile
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Err(Error::new(E_INVALIDARG, "测试档案标识无效"));
            }
            root.push("Research");
            root.push(profile);
        }
        root.push("user-dictionary");
        Ok(root)
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    boundary(|| {
        // 安全：userdata借用由run持有的Rc；临时强引用覆盖候选选择重入和销毁。
        unsafe {
            if message == WM_NCCREATE { let create = &*(lparam.0 as *const CREATESTRUCTW); SetWindowLongPtrW(window,GWLP_USERDATA,create.lpCreateParams as isize); }
            let ptr = GetWindowLongPtrW(window,GWLP_USERDATA) as *const Window;
            if ptr.is_null() { return Ok(DefWindowProcW(window,message,wparam,lparam)); }
            Rc::increment_strong_count(ptr); let view = Rc::from_raw(ptr);
            match message {
                WM_CREATE => {
                    view.window.set(window);
                    let help = if view.settings.borrow().is_some() {
                        w!("输入设置在设置中心修改；Space/数字选词，方向键/翻页，Enter确认，Esc取消。")
                    } else {
                        w!("F6方案 / F7 n↔l / F8纠错；Space/数字选词，方向键/翻页，Enter确认，Esc取消。")
                    };
                    CreateWindowExW(WINDOW_EX_STYLE::default(),w!("STATIC"),help,WS_CHILD|WS_VISIBLE,12,10,720,30,Some(window),None,None,None)?;
                    view.status.set(CreateWindowExW(WINDOW_EX_STYLE::default(),w!("STATIC"),w!(""),WS_CHILD|WS_VISIBLE,12,44,720,76,Some(window),None,None,None)?);
                    for (id,label,x,width) in [(1,"下一次提交注入Unknown",12,230),(2,"核对后开始新会话",260,210),(3,"纠错开关",485,200)] {
                        if id != 3 || view.settings.borrow().is_none() {
                            CreateWindowExW(WINDOW_EX_STYLE::default(),w!("BUTTON"),PCWSTR(wide(label).as_ptr()),WS_CHILD|WS_VISIBLE,x,128,width,30,Some(window),Some(HMENU(id as *mut _)),None,None)?;
                        }
                    }
                    CreateWindowExW(WINDOW_EX_STYLE::default(),w!("BUTTON"),w!("用户词库 / 本地学习"),WS_CHILD|WS_VISIBLE|WS_TABSTOP,485,164,220,30,Some(window),Some(HMENU(4usize as *mut _)),None,None)?;
                    view.literal_button.set(CreateWindowExW(WINDOW_EX_STYLE::default(),w!("BUTTON"),w!("提交原文"),WS_CHILD|WS_VISIBLE|WS_TABSTOP|WS_DISABLED,378,164,101,30,Some(window),Some(HMENU(usize::from(LITERAL_COMMAND) as *mut _)),None,None)?);
                    view.document.set(CreateWindowExW(WS_EX_CLIENTEDGE,w!("EDIT"),w!(""),WS_CHILD|WS_VISIBLE|WS_VSCROLL|WINDOW_STYLE(ES_READONLY as u32|ES_MULTILINE as u32|ES_AUTOVSCROLL as u32),12,320,710,230,Some(window),None,None,None)?);
                    view.create_translation_controls()?;
                    SetTimer(Some(window), 22, 80, None);
                    // 只解绑本窗口及已创建子控件的继承IME；拼音由本隔离核心处理，不改变系统布局。
                    if !ImmAssociateContextEx(window, HIMC::default(), 0).as_bool()
                        || !ImmAssociateContextEx(window, HIMC::default(), IACE_CHILDREN).as_bool() {
                        return Ok(LRESULT(-1));
                    }
                    Ok(LRESULT(0))
                }
                WM_CHAR => {
                    let c = char::from_u32(wparam.0 as u32);
                    if let Some(c) = c.filter(|c| !c.is_control()) { let key = if c==' ' {Key::Space} else {Key::Char(c)}; view.process(InputEvent::Key(key),None)?; }
                    Ok(LRESULT(0))
                }
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let virtual_key = wparam.0 as u16;
                    if view.local.deep_status().is_some()
                        && matches!(virtual_key, x if x == VK_F9.0 || x == VK_F10.0)
                        && GetFocus() == window
                        && lparam.0 & (1 << 29) == 0
                        && GetKeyState(i32::from(VK_CONTROL.0)) >= 0
                        && GetKeyState(i32::from(VK_MENU.0)) >= 0
                        && GetKeyState(i32::from(VK_SHIFT.0)) >= 0 {
                        // 长按请求键的重复消息不能同时接受候选发布。
                        if lparam.0 & (1 << 30) == 0 { view.deep_key(virtual_key)?; }
                        return Ok(LRESULT(0));
                    }
                    if message == WM_SYSKEYDOWN { return Ok(DefWindowProcW(window,message,wparam,lparam)); }
                    if matches!(virtual_key, x if x == VK_F6.0 || x == VK_F7.0 || x == VK_F8.0)
                        && GetKeyState(i32::from(VK_CONTROL.0)) >= 0
                        && GetKeyState(i32::from(VK_MENU.0)) >= 0
                        && GetKeyState(i32::from(VK_SHIFT.0)) >= 0 {
                        if let Err(error) = view.settings_key(virtual_key) {
                            let message = wide(&format!("设置未改变：{}", error.message()));
                            SetWindowTextW(view.status.get(), PCWSTR(message.as_ptr()))?;
                        }
                        return Ok(LRESULT(0));
                    }
                    let key = match virtual_key {
                        x if x==VK_BACK.0 => Some(Key::Backspace), x if x==VK_RETURN.0 => Some(Key::Enter), x if x==VK_ESCAPE.0 => Some(Key::Escape),
                        x if x==VK_LEFT.0 => Some(Key::Left),x if x==VK_RIGHT.0 => Some(Key::Right),x if x==VK_UP.0 => Some(Key::Up),x if x==VK_DOWN.0 => Some(Key::Down),x if x==VK_PRIOR.0 => Some(Key::PageUp),x if x==VK_NEXT.0 => Some(Key::PageDown),_=>None};
                    if let Some(key)=key { view.process(InputEvent::Key(key),None)?; }
                    Ok(LRESULT(0))
                }
                WM_COMMAND if wparam.0&0xffff==1 => { view.fault.set(true); let _=SetFocus(Some(window)); Ok(LRESULT(0)) }
                WM_COMMAND if wparam.0&0xffff==2 => {
                    if let Some(users)=view.users.borrow().as_ref(){users.worker.cancel_learning();}
                    view.ui.borrow_mut().take();
                    // 明确新会话接受当前本窗口文档，旧Unknown请求只失效，不重发。
                    *view.local.document.borrow_mut()=text(view.document.get());
                    view.local.reset()?;
                    view.translation.borrow_mut().reset();
                    view.refresh_translation()?;
                    let frame=view.local.host.engine.borrow().frame(); view.update(frame)?; let _=SetFocus(Some(window)); Ok(LRESULT(0))
                }
                WM_COMMAND if wparam.0&0xffff==3 => {
                    // 系统热键可能拦截F8；按钮仅切换本窗口配置，不改全局快捷键。
                    if let Err(error)=view.settings_key(VK_F8.0) {
                        SetWindowTextW(view.status.get(),PCWSTR(wide(&format!("设置未改变：{}",error.message())).as_ptr()))?;
                    }
                    let _=SetFocus(Some(window)); Ok(LRESULT(0))
                }
                WM_COMMAND if wparam.0&0xffff==4 => {view.open_users()?;Ok(LRESULT(0))}
                WM_COMMAND if wparam.0 == usize::from(LITERAL_COMMAND)
                    && lparam.0 != 0 && HWND(lparam.0 as *mut _) == view.literal_button.get() => {
                    let result = view.apply_literal();
                    let _ = SetFocus(Some(window));
                    result?;
                    Ok(LRESULT(0))
                }
                WM_COMMAND => {
                    if let Some(command) = view.command_from_own_control(wparam, lparam) {
                        view.handle_translation(command)?;
                        Ok(LRESULT(0))
                    } else {
                        Ok(DefWindowProcW(window,message,wparam,lparam))
                    }
                }
                WM_TIMER if wparam.0==19 => {view.poll_users()?;Ok(LRESULT(0))}
                WM_TIMER if wparam.0==22 => {view.poll_settings()?;view.poll_resources()?;view.poll_translation()?;view.poll_deep()?;Ok(LRESULT(0))}
                WM_KILLFOCUS => { view.local.cancel_deep(); Ok(DefWindowProcW(window,message,wparam,lparam)) }
                // 内部子控件不改变顶层激活；唯一的跨窗口例外是登记的词库面板。
                WM_ACTIVATE if wparam.0 & 0xffff == WA_INACTIVE as usize => {
                    view.deactivate(HWND(lparam.0 as *mut _))?; Ok(LRESULT(0))
                }
                WM_ACTIVATE | WM_SETFOCUS => {
                    view.translation.borrow_mut().set_focus(&view.local, true)?;
                    if !view.local.host.quarantined.get() { view.process(InputEvent::Activate,None)?; }
                    Ok(LRESULT(0))
                }
                WM_CLOSE => {
                    view.local.cancel_deep();
                    view.translation.borrow_mut().close();
                    view.ui.borrow_mut().take();
                    let users = view.users.borrow_mut().take();
                    drop(users);
                    DestroyWindow(window)?; Ok(LRESULT(0))
                }
                WM_DESTROY => { PostQuitMessage(0); Ok(LRESULT(0)) }
                WM_NCDESTROY => { SetWindowLongPtrW(window,GWLP_USERDATA,0); Ok(DefWindowProcW(window,message,wparam,lparam)) }
                _ => Ok(DefWindowProcW(window,message,wparam,lparam)),
            }
        }
    }).unwrap_or(LRESULT(0))
}

fn configured_host(
    options: &translation::LaunchOptions<'_>,
) -> Result<(LocalHost, Option<LoadedInputPreferences>)> {
    let preferences = options
        .settings_dir
        .clone()
        .map(|path| InputPreferencesRepository::new(path).load())
        .transpose()
        .map_err(|error| Error::new(E_INVALIDARG, error.to_string()))?;
    let (host, _, _) = super::input_review::load_host_config(
        options.runtime,
        options.runtime_sha,
        options.model,
        // 始终为配置协议允许的最大候选帧预留恢复容量，应用后只搜索用户设定的数量。
        if preferences.is_some() {
            cloudleaf_input::MAX_CANDIDATES
        } else {
            10
        },
        cloudleaf_input::InputConfig::default(),
        preferences.is_some(),
        options.candidate_experiment,
    )?;
    let realtime = matches!(
        options.candidate_experiment,
        Some(super::input_review::CandidateExperiment::Realtime { .. })
    );
    let local = LocalHost::configured(host, realtime)?;
    if let Some(loaded) = preferences.as_ref() {
        let config = &loaded.settings;
        settings::apply(&local, config)
            .ok()
            .flatten()
            .ok_or_else(|| Error::new(E_FAIL, "双引擎初始输入设置应用失败"))?;
        println!(
            "input_settings={:?} revision={} mixed={}",
            loaded.status, config.revision, config.mixed_input
        );
    }
    Ok((local, preferences))
}

pub(crate) fn review_settings(args: &[String]) -> Result<()> {
    let options = translation::LaunchOptions::parse(args)?;
    if options.settings_dir.is_none() {
        return Err(Error::new(E_INVALIDARG, "必须明确指定 --settings-dir"));
    }
    let (local, _) = configured_host(&options)?;
    let actual = local.host.engine.borrow();
    let projected = local.host.projection.borrow();
    if actual.frame() != projected.frame()
        || actual.mixed_input_enabled() != projected.mixed_input_enabled()
        || actual.pinyin_scheme() != projected.pinyin_scheme()
    {
        return Err(Error::new(E_FAIL, "隔离输入双引擎配置不匹配"));
    }
    println!(
        "settings_host=no-window page_size={} mixed={} scheme={:?}",
        actual.frame().page_size,
        actual.mixed_input_enabled(),
        actual.pinyin_scheme()
    );
    Ok(())
}

pub(crate) fn review_resources(args: &[String]) -> Result<()> {
    let [revision, launch @ ..] = args else {
        return Err(Error::new(
            E_INVALIDARG,
            "需指定目标配置修订、启动词典及 --settings-dir",
        ));
    };
    let revision = revision
        .parse::<u64>()
        .map_err(|_| Error::new(E_INVALIDARG, "无效的词典配置修订"))?;
    let options = translation::LaunchOptions::parse(launch)?;
    let directory = options
        .settings_dir
        .clone()
        .ok_or_else(|| Error::new(E_INVALIDARG, "需明确指定 --settings-dir"))?;
    let (local, _) = configured_host(&options)?;
    let mut runtime = resources::Runtime::start(directory, &local)
        .map_err(|_| Error::new(E_FAIL, "无法启动词典准备任务"))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        runtime.receive();
        apply_resources(&local, &mut runtime, None);
        runtime.publish(&local, None);
        let receipt = runtime.receipt();
        if receipt.active_revision == revision
            && receipt.state == cloudleaf_settings::ResourceState::Applied
        {
            let base = &receipt.active.base;
            let supplement = receipt.active.supplement.as_ref();
            println!(
                "resources_host=no-window desired={} active={} generation={} base_sha256={} supplement_sha256={} supplement_admission={:?} model_sha256={} snapshot_sha256={}",
                receipt.desired_revision,
                receipt.active_revision,
                receipt.generation,
                base.runtime_sha256,
                supplement.map_or("-", |data| data.runtime_sha256.as_str()),
                supplement.map(|data| data.admission),
                receipt.active.model_sha256.as_deref().unwrap_or("-"),
                receipt.active.snapshot_sha256
            );
            return Ok(());
        }
        if receipt.state == cloudleaf_settings::ResourceState::Rejected
            || Instant::now() >= deadline
        {
            return Err(Error::new(
                E_FAIL,
                format!(
                    "词典核验未通过，期望 {revision}，生效 {}，保留 {}：{}",
                    receipt.active_revision,
                    receipt.active.snapshot_sha256,
                    receipt.error.as_deref().unwrap_or("等待超时")
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let options = translation::LaunchOptions::parse(args)?;
    let (local, preferences) = configured_host(&options)?;
    let runtime_settings = options
        .settings_dir
        .clone()
        .zip(preferences)
        .map(|(directory, loaded)| settings::Runtime::start(directory, loaded))
        .transpose()
        .map_err(|_| Error::new(E_FAIL, "无法启动输入设置通知"))?;
    let runtime_resources = options
        .settings_dir
        .clone()
        .map(|directory| resources::Runtime::start(directory, &local))
        .transpose()
        .map_err(|_| Error::new(E_FAIL, "无法启动词典资源任务"))?;
    let view = Rc::new(Window::new(local, options.controller()?));
    *view.settings.borrow_mut() = runtime_settings;
    *view.resources.borrow_mut() = runtime_resources;
    // 安全：创建、运行和销毁本进程普通Win32窗口；没有任何注册或TSF激活动作。
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = w!("CloudleafIsolatedInputHost");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("云笺 · 隔离输入与翻译"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1140,
            628,
            None,
            None,
            Some(instance),
            Some(Rc::as_ptr(&view).cast()),
        )?;
        if let Ok(path) = user_directory()
            && (view.resources.borrow().is_some() || path.is_dir())
        {
            let _ = view.start_users(path);
        }
        let _ = SetFocus(Some(window));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        view.ui.borrow_mut().take();
        let _ = UnregisterClassW(class, Some(instance));
    }
    view.translation.borrow_mut().close();
    view.local.shutdown_deep();
    if !view.translation.borrow_mut().wait() {
        return Err(Error::new(
            E_FAIL,
            "未能在规定时间内核实专用翻译工作进程退出",
        ));
    }
    Ok(())
}

pub(crate) fn benchmark(
    runtime: &str,
    runtime_sha: &str,
    model: &str,
    model_sha: &str,
    events: &str,
) -> Result<()> {
    let (host, _, _) =
        super::input_review::load_host(runtime, runtime_sha, Some((model, model_sha)))?;
    let local = LocalHost::new(host)?;
    let events =
        std::fs::read_to_string(events).map_err(|_| Error::new(E_FAIL, "无法读取显式宿主事件"))?;
    if events.len() > 65536 {
        return Err(Error::new(E_INVALIDARG, "宿主事件材料超限"));
    }
    let mut number = 0;
    for line in events
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let (case, sequence) = line
            .split_once('\t')
            .ok_or_else(|| Error::new(E_INVALIDARG, "缺少案例标识"))?;
        for token in sequence.split_ascii_whitespace() {
            let events = match token {
                "<Space>" => vec![InputEvent::Key(Key::Space)],
                "<Enter>" => vec![InputEvent::Key(Key::Enter)],
                "<Esc>" => vec![InputEvent::Key(Key::Escape)],
                "<Left>" => vec![InputEvent::Key(Key::Left)],
                "<Right>" => vec![InputEvent::Key(Key::Right)],
                "<Backspace>" => vec![InputEvent::Key(Key::Backspace)],
                "<Down>" => vec![InputEvent::Key(Key::Down)],
                "<PageDown>" => vec![InputEvent::Key(Key::PageDown)],
                "<Blur>" => vec![InputEvent::FocusLost],
                _ => token
                    .chars()
                    .map(|c| InputEvent::Key(Key::Char(c)))
                    .collect(),
            };
            for event in events {
                let now = Instant::now();
                let (frame, sample) = local.process(event, None, &|_| CommitOutcome::Applied)?;
                let total = now.elapsed().as_nanos();
                number += 1;
                println!(
                    "HOST_BENCH\t{case}\t{number}\t{event:?}\tcore={}\tprojection={}\tcompare={}\ttransaction={}\tframe={}\ttotal={}\trevision={}\twindow=not-run\tsink=memory-only",
                    sample.core_ns,
                    sample.projection_ns,
                    sample.comparison_ns,
                    sample.transaction_ns,
                    sample.frame_ns,
                    total,
                    frame.revision
                );
            }
        }
        let frame = local.host.engine.borrow().frame();
        println!("HOST_FRAME\t{case}\t{frame:?}");
        if let Some(diagnostic) = local.host.engine.borrow().search_diagnostic() {
            println!("HOST_SEARCH\t{case}\t{diagnostic:?}");
        }
    }
    println!(
        "HOST_SUMMARY events={number} document_bytes={} registered=false hwnd=not-run native_com_write=not-run formal_gold=null",
        local.document.borrow().len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round22_dual_translation_preflight_rejects_projection_without_touching_actual() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        let capture = Captured::new(&local, Direction::ZhEn, "").unwrap();
        let before = local.host.engine.borrow().frame();
        assert_eq!(capture.original, "你好");
        local
            .host
            .projection
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('m')));
        let outcome = local.translation_commit(&capture, "Hello.", None, &|_| {
            panic!("预检失败不能访问文档")
        });
        assert!(outcome.is_err());
        assert_eq!(local.host.engine.borrow().frame(), before);
        assert!(!local.host.quarantined.get());
        assert!(local.document.borrow().is_empty());
    }

    #[test]
    fn round22_translation_retry_has_new_ids_and_preserves_no_learning() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        let capture = Captured::new(&local, Direction::ZhEn, "").unwrap();
        let refused = local
            .translation_commit(&capture, "Hello.", None, &|doc| {
                assert_eq!(doc, "Hello.");
                assert!(local.host.engine.borrow().pending_selection().is_none());
                assert!(local.host.projection.borrow().pending_selection().is_none());
                CommitOutcome::NotApplied
            })
            .unwrap();
        assert_eq!(refused.outcome, CommitOutcome::NotApplied);
        assert_eq!(local.host.engine.borrow().frame().preedit, "nihao");
        assert!(local.document.borrow().is_empty());

        let retry = local
            .translation_commit(&capture, "Hello.", Some(refused), &|doc| {
                assert_eq!(doc, "Hello.");
                assert!(local.host.engine.borrow().pending_selection().is_none());
                CommitOutcome::Applied
            })
            .unwrap();
        assert_eq!(retry.outcome, CommitOutcome::Applied);
        assert_ne!(retry.actual, refused.actual);
        assert_ne!(retry.projected, refused.projected);
        assert_eq!(&*local.document.borrow(), "Hello.");
        assert!(local.host.engine.borrow().frame().preedit.is_empty());
        assert!(
            local
                .translation_commit(&capture, "Hello.", Some(refused), &|_| panic!(
                    "不能重复应用"
                ))
                .is_err()
        );
    }

    #[test]
    fn round22_discard_known_failed_translation_preserves_exact_composition() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        let mut before = local.host.engine.borrow().frame();
        let capture = Captured::new(&local, Direction::ZhEn, "").unwrap();
        let refused = local
            .translation_commit(&capture, "Hello.", None, &|_| CommitOutcome::NotApplied)
            .unwrap();
        local.discard_translation(refused).unwrap();
        let after = local.host.engine.borrow().frame();
        before.revision = after.revision;
        assert_eq!(before, after);
        assert!(local.host.projection.borrow().failed_commit().is_none());
        let (_, ordinary) = local
            .process(InputEvent::Key(Key::Space), None, &|doc| {
                assert_eq!(doc, "你好");
                CommitOutcome::Applied
            })
            .unwrap();
        assert_eq!(ordinary.selection, None, "64 条基线后端无真实搜索凭据");
        assert_eq!(&*local.document.borrow(), "你好");
    }

    #[test]
    fn round22_unknown_translation_preserves_english_and_never_replays() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        let capture = Captured::new(&local, Direction::EnZh, "Hello.").unwrap();
        let external_doc = RefCell::new(String::new());
        let unknown = local
            .translation_commit(&capture, "你好。", None, &|doc| {
                external_doc.replace(doc.into());
                CommitOutcome::Unknown
            })
            .unwrap();
        assert_eq!(unknown.outcome, CommitOutcome::Unknown);
        assert!(local.host.quarantined.get());
        assert!(local.retained.borrow().contains("Hello."));
        assert!(local.retained.borrow().contains("你好。"));
        assert!(local.discard_translation(unknown).is_err());
        assert!(
            local
                .translation_commit(&capture, "你好。", Some(unknown), &|_| panic!(
                    "Unknown 不能重放"
                ))
                .is_err()
        );
        assert_eq!(&*external_doc.borrow(), "你好。");
        *local.document.borrow_mut() = external_doc.take();
        local.reset().unwrap();
        assert!(
            local
                .translation_commit(&capture, "你好。", None, &|_| panic!(
                    "新会话不能应用旧译文"
                ))
                .is_err()
        );
        assert_eq!(&*local.document.borrow(), "你好。");
    }

    fn type_text(local: &LocalHost, value: &str) {
        for c in value.chars() {
            local
                .process(InputEvent::Key(Key::Char(c)), None, &|_| {
                    CommitOutcome::Applied
                })
                .unwrap();
        }
    }
    #[test]
    fn round33_literal_action_preserves_preedit_and_does_not_learn() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        let frame = local.host.engine.borrow().frame();
        assert!(frame.candidates.iter().all(|row| row.text != frame.preedit));
        let action = local.host.capture_literal(&frame).unwrap();
        let writes = Cell::new(0);
        let receipt = local.confirm_literal(&action, &|document| {
            assert_eq!(document, "nihao");
            assert!(local.host.engine.borrow().pending_selection().is_none());
            assert!(local.host.projection.borrow().pending_selection().is_none());
            writes.set(writes.get() + 1);
            CommitOutcome::Applied
        });
        assert_eq!(receipt.unwrap(), CommitOutcome::Applied);
        assert_eq!(&*local.document.borrow(), "nihao");
        assert!(local.host.engine.borrow().frame().preedit.is_empty());
        assert!(
            local
                .confirm_literal(&action, &|_| panic!("禁止重复写入"))
                .is_err()
        );
        assert_eq!(writes.get(), 1);
    }

    #[test]
    fn round33_literal_outcomes_distinguish_retryable_and_uncertain_writes() {
        for outcome in [CommitOutcome::NotApplied, CommitOutcome::Unknown] {
            let local = LocalHost::new(Host::new().unwrap()).unwrap();
            type_text(&local, "nihao");
            let action = local
                .host
                .capture_literal(&local.host.engine.borrow().frame())
                .unwrap();
            let writes = Cell::new(0);
            let external = RefCell::new(String::new());
            assert_eq!(
                local
                    .confirm_literal(&action, &|document| {
                        assert_eq!(document, "nihao");
                        writes.set(writes.get() + 1);
                        if outcome == CommitOutcome::Unknown {
                            *external.borrow_mut() = document.to_owned();
                        }
                        outcome
                    })
                    .unwrap(),
                outcome
            );
            assert!(local.document.borrow().is_empty());
            assert_eq!(local.host.engine.borrow().frame().preedit, "nihao");
            assert!(
                local
                    .confirm_literal(&action, &|_| panic!("旧动作不能重新执行"))
                    .is_err()
            );
            if outcome == CommitOutcome::Unknown {
                assert!(local.host.quarantined.get());
                assert!(local.retained.borrow().contains("待核对提交：nihao"));
                assert!(
                    local
                        .process(InputEvent::RetryCommit, None, &|_| panic!("Unknown 不重放"))
                        .is_err()
                );
                *local.document.borrow_mut() = external.take();
                local.reset().unwrap();
                assert!(
                    local
                        .confirm_literal(&action, &|_| panic!("旧会话不能重新执行"))
                        .is_err()
                );
            } else {
                assert!(!local.host.quarantined.get());
                assert_eq!(
                    local.host.engine.borrow().failed_commit().unwrap().text,
                    "nihao"
                );
                let (_, sample) = local
                    .process(InputEvent::RetryCommit, None, &|document| {
                        assert_eq!(document, "nihao");
                        CommitOutcome::Applied
                    })
                    .unwrap();
                assert!(sample.selection.is_none());
            }
            assert_eq!(writes.get(), 1);
            assert_eq!(local.document.borrow().as_str(), "nihao");
        }
    }

    #[test]
    fn round33_literal_checks_frame_and_session_after_key_focus_cancel_and_mode_change() {
        use cloudleaf_types::InputMode;
        for event in [
            InputEvent::Key(Key::Backspace),
            InputEvent::FocusLost,
            InputEvent::Key(Key::Escape),
            InputEvent::SetMode(InputMode::English),
        ] {
            let local = LocalHost::new(Host::new().unwrap()).unwrap();
            type_text(&local, "nihao");
            let old = local
                .host
                .capture_literal(&local.host.engine.borrow().frame())
                .unwrap();
            local
                .process(event, None, &|_| panic!("这些事件不提交文本"))
                .unwrap();
            let frame = local.host.engine.borrow().frame();
            assert!(
                local
                    .confirm_literal(&old, &|_| panic!("旧帧不写入"))
                    .is_err()
            );
            assert_eq!(local.host.engine.borrow().frame(), frame);
            if !matches!(event, InputEvent::Key(Key::Backspace)) {
                assert!(local.host.capture_literal(&frame).is_none());
            }
        }
        let first = LocalHost::new(Host::new().unwrap()).unwrap();
        let second = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&first, "nihao");
        type_text(&second, "nihao");
        let frame = first.host.engine.borrow().frame();
        assert_eq!(frame, second.host.engine.borrow().frame());
        let action = first.host.capture_literal(&frame).unwrap();
        assert!(
            second
                .confirm_literal(&action, &|_| panic!("不同会话不能写入"))
                .is_err()
        );
        first.reset().unwrap();
        assert!(
            first
                .confirm_literal(&action, &|_| panic!("旧 epoch 不能写入"))
                .is_err()
        );
    }

    #[test]
    fn round33_literal_refuses_stale_settings_dictionary_and_dual_engine_frames() {
        let local = scheme_local();
        type_text(&local, "nihao");
        let frame = local.host.engine.borrow().frame();
        let old = local.host.capture_literal(&frame).unwrap();
        let mut wrong_lexicon = old.clone();
        wrong_lexicon.lexicon = None;
        let mut dirty = local.host.projection.borrow_mut();
        dirty.handle(InputEvent::Key(Key::Backspace));
        drop(dirty);
        assert!(
            local
                .confirm_literal(&old, &|_| panic!("投影与执行帧不一致"))
                .is_err()
        );
        assert_eq!(local.host.engine.borrow().frame(), frame);
        local
            .host
            .projection
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('o')));
        assert_eq!(
            local.host.engine.borrow().frame().preedit,
            local.host.projection.borrow().frame().preedit
        );
        assert!(
            local
                .confirm_literal(&wrong_lexicon, &|_| panic!("活动词典不一致"))
                .is_err()
        );

        let settings = cloudleaf_settings::InputPreferences {
            mixed_input: true,
            page_size: 2,
            max_candidates: 10,
            ..Default::default()
        };
        assert!(settings::apply(&local, &settings).unwrap().is_none());
        local
            .switch_scheme(cloudleaf_input::SchemeConfig {
                scheme: cloudleaf_input::PinyinScheme::AbbreviatedPinyin,
                ..Default::default()
            })
            .unwrap();
        assert!(
            local
                .confirm_literal(&old, &|_| panic!("设置变更后的旧帧不能提交"))
                .is_err()
        );
        local
            .process(InputEvent::Key(Key::Escape), None, &|_| {
                panic!("取消不写入")
            })
            .unwrap();
        assert!(settings::apply(&local, &settings).unwrap().is_some());
        type_text(&local, "nihao002.750kg");
        let next = local
            .host
            .capture_literal(&local.host.engine.borrow().frame())
            .unwrap();
        local
            .confirm_literal(&next, &|document| {
                assert_eq!(document, "nihao002.750kg");
                CommitOutcome::Applied
            })
            .unwrap();
        assert_eq!(local.document.borrow().as_str(), "nihao002.750kg");
    }

    #[test]
    #[ignore = "需要本地固定 CC-CEDICT 和 lexical 模型"]
    fn round33_literal_fixed_review23_full_frame_and_preservation() {
        use std::env::var;
        let (host, _, count) = super::super::input_review::load_host_k(
            &var("CLOUDLEAF_R33_LITERAL_RUNTIME").unwrap(),
            "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431",
            Some((
                &var("CLOUDLEAF_R33_LITERAL_LEXICAL").unwrap(),
                "36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5",
            )),
            10,
        )
        .unwrap();
        assert_eq!(count, 123_544);
        let local = LocalHost::new(host).unwrap();
        let settings = cloudleaf_settings::InputPreferences {
            mixed_input: true,
            max_candidates: 10,
            ..Default::default()
        };
        settings::apply(&local, &settings).unwrap().unwrap();
        type_text(&local, "tiandaoETA");
        let frame = local.host.engine.borrow().frame();
        assert_eq!(frame.candidates.len(), 10);
        assert!(frame.candidates.iter().all(|row| row.text != frame.preedit));
        assert_eq!(frame.candidates[0].text, "天道ETA");
        assert_eq!(frame.candidates[4].text, "填到ETA");
        let old = local.host.capture_literal(&frame).unwrap();
        let (_, selected) = local
            .process(InputEvent::Key(Key::Enter), None, &|document| {
                assert_eq!(document, "天道ETA");
                CommitOutcome::Applied
            })
            .unwrap();
        assert!(selected.selection.is_some());
        assert!(
            local
                .confirm_literal(&old, &|_| panic!("不能提交已确认的帧"))
                .is_err()
        );
        for raw in [
            "tiandaoETA",
            "nihao002.750kg",
            "chaxunZX-42",
            "a.b+c@example.org",
        ] {
            type_text(&local, raw);
            let frame = local.host.engine.borrow().frame();
            assert_eq!(frame.preedit, raw);
            let action = local.host.capture_literal(&frame).unwrap();
            let mut expected = local.document.borrow().clone();
            expected.push_str(raw);
            local
                .confirm_literal(&action, &|document| {
                    assert_eq!(document, expected);
                    assert!(local.host.engine.borrow().pending_selection().is_none());
                    CommitOutcome::Applied
                })
                .unwrap();
            assert_eq!(local.document.borrow().as_str(), expected);
        }
    }

    #[test]
    #[ignore = "需要固定 CC-CEDICT、lexical 和已审核 Witten–Bell 字符模型"]
    fn round34_actual_host_experimental_candidate_transactions() {
        use cloudleaf_search::augmentation::CandidateSource;
        use std::env::var;

        const RAW: &str = "menkouyouyibalansan";
        const TARGET: &str = "门口有一把蓝伞";
        const RUNTIME_SHA: &str =
            "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431";
        const LEXICAL_SHA: &str =
            "36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5";
        const CHARACTER_SHA: &str =
            "516d78a23786470c5ba7c1c7ee45e82c80eaaccd7eb1e3b541faf55d8f93b44b";
        let mut args = vec![
            var("CLOUDLEAF_R33_LITERAL_RUNTIME").unwrap(),
            RUNTIME_SHA.to_owned(),
            var("CLOUDLEAF_R33_LITERAL_LEXICAL").unwrap(),
            LEXICAL_SHA.to_owned(),
        ];
        let (base, fixed, epoch_cost) = {
            let (local, _) =
                configured_host(&translation::LaunchOptions::parse(&args).unwrap()).unwrap();
            type_text(&local, RAW);
            assert!(
                local
                    .host
                    .engine
                    .borrow()
                    .search_diagnostic()
                    .unwrap()
                    .experiment
                    .is_none()
            );
            let frame = local.host.engine.borrow().frame();
            assert!(frame.candidates.iter().all(|row| row.text != TARGET));
            (
                frame,
                local.host.recovery_budget.charge().fixed_bytes,
                local.host.epoch_cost,
            )
        };
        args.extend([
            "--experimental-candidates".to_owned(),
            "context".to_owned(),
            var("CLOUDLEAF_R34_CHARACTER").unwrap(),
            CHARACTER_SHA.to_owned(),
        ]);
        let (local, _) =
            configured_host(&translation::LaunchOptions::parse(&args).unwrap()).unwrap();
        assert!(local.host.context.borrow().is_none() && local.host.manager.borrow().is_none());
        assert_eq!(local.host.epoch_cost, epoch_cost);
        let experimental_fixed = local.host.recovery_budget.charge().fixed_bytes;
        assert!(experimental_fixed > fixed);
        type_text(&local, RAW);
        let frame = local.host.engine.borrow().frame();
        let mut first = frame.candidates[0].clone();
        assert_ne!(first.id, base.candidates[0].id);
        first.id.clone_from(&base.candidates[0].id);
        assert_eq!(first, base.candidates[0]);
        let candidate = frame
            .candidates
            .iter()
            .find(|row| row.text == TARGET)
            .expect("研究候选须真实进入帧");
        {
            let engine = local.host.engine.borrow();
            let diagnostic = engine.search_diagnostic().unwrap();
            let experiment = diagnostic.experiment.as_ref().unwrap();
            assert_eq!(diagnostic.snapshot_version, RUNTIME_SHA);
            assert_eq!(experiment.character_version.as_deref(), Some(CHARACTER_SHA));
            let path = diagnostic
                .paths
                .iter()
                .find(|path| path.candidate_id == candidate.id)
                .unwrap();
            assert_eq!(
                path.provenance.as_ref().unwrap().representative,
                CandidateSource::Character
            );
            assert!(!path.edges.is_empty());
            assert_eq!(path.edges.first().unwrap().start, 0);
            assert_eq!(path.edges.last().unwrap().end, RAW.len());
            println!("CANDIDATE {}", candidate.text);
            println!("PATH {path:?}");
            println!("EXPERIMENT {experiment:?}");
            println!(
                "HOST_CAPACITY stable_fixed={fixed} experimental_fixed={experimental_fixed} epoch_cost={epoch_cost:?}"
            );
        }
        let select = |frame: &InputFrame| {
            let candidate = frame
                .candidates
                .iter()
                .find(|row| row.text == TARGET)
                .unwrap();
            (frame.revision, candidate.id.clone())
        };
        let stale = select(&frame);
        let (moved, _) = local
            .process(InputEvent::Key(Key::Left), None, &|_| {
                panic!("光标移动不能提交")
            })
            .unwrap();
        assert_ne!(stale.0, moved.revision);
        assert!(
            local
                .process(InputEvent::Key(Key::Space), Some(stale), &|_| panic!(
                    "旧帧不能写入"
                ))
                .is_err()
        );
        let (failed, attempt) = local
            .process(
                InputEvent::Key(Key::Space),
                Some(select(&moved)),
                &|document| {
                    assert_eq!(document, TARGET);
                    assert!(local.host.engine.borrow().pending_selection().is_none());
                    assert!(local.host.projection.borrow().pending_selection().is_none());
                    CommitOutcome::NotApplied
                },
            )
            .unwrap();
        let rejected = attempt.commit.unwrap();
        assert_eq!(rejected.text, TARGET);
        assert_eq!(failed.preedit, RAW);
        assert_eq!(local.host.engine.borrow().failed_commit(), Some(&rejected));
        assert!(local.document.borrow().is_empty());
        assert!(
            local
                .process(
                    InputEvent::CommitSucceeded { id: rejected.id },
                    None,
                    &|_| panic!("迟到确认不能写入")
                )
                .is_err()
        );
        let (_, retry) = local
            .process(InputEvent::RetryCommit, None, &|document| {
                assert_eq!(document, TARGET);
                CommitOutcome::Applied
            })
            .unwrap();
        assert!(retry.selection.is_none());
        let retry = retry.commit.unwrap();
        assert_eq!(retry.text, TARGET);
        assert_ne!(retry.id, rejected.id);
        assert_eq!(local.document.borrow().as_str(), TARGET);
        assert!(
            local
                .process(
                    InputEvent::CommitSucceeded { id: retry.id },
                    None,
                    &|_| panic!("重复确认不能写入")
                )
                .is_err()
        );
        println!(
            "TRANSACTION NotApplied {rejected:?}; explicit Retry Applied {retry:?}; late and duplicate rejected"
        );

        type_text(&local, RAW);
        let frame = local.host.engine.borrow().frame();
        let previous = select(&frame);
        let mut external_document = local.document.borrow().clone();
        external_document.push_str(TARGET);
        let (_, unknown) = local
            .process(
                InputEvent::Key(Key::Enter),
                Some(previous.clone()),
                &|document| {
                    assert_eq!(document, external_document);
                    CommitOutcome::Unknown
                },
            )
            .unwrap();
        assert!(unknown.selection.is_none());
        assert_eq!(local.document.borrow().as_str(), TARGET);
        assert!(local.retained.borrow().contains(TARGET));
        assert!(local.retained.borrow().contains(RAW));
        assert!(local.host.quarantined.get());
        assert!(
            local
                .process(InputEvent::RetryCommit, None, &|_| panic!(
                    "Unknown 不能重放"
                ))
                .is_err()
        );
        let epoch = local.host.epoch.get();
        *local.document.borrow_mut() = external_document.clone();
        local.reset().unwrap();
        assert_ne!(local.host.epoch.get(), epoch);
        type_text(&local, RAW);
        assert!(
            local
                .process(InputEvent::Key(Key::Enter), Some(previous), &|_| panic!(
                    "跨会话旧帧不能写入"
                ))
                .is_err()
        );
        assert_eq!(local.document.borrow().as_str(), external_document);
        println!(
            "TRANSACTION Unknown {:?}; no replay; epoch {} to {}; external write verified once",
            unknown.commit.unwrap(),
            epoch,
            local.host.epoch.get()
        );

        for navigation in [None, Some(Key::Down), Some(Key::PageDown)] {
            let (selected, _) = if let Some(key) = navigation {
                local
                    .process(InputEvent::Key(key), None, &|_| panic!("导航不能写入"))
                    .unwrap()
            } else {
                (local.host.engine.borrow().frame(), Sample::default())
            };
            let (index, key) = match navigation {
                None => (selected.highlighted.unwrap(), Key::Space),
                Some(Key::Down) => (selected.highlighted.unwrap(), Key::Enter),
                Some(Key::PageDown) => {
                    assert!(selected.page_start > 0);
                    (selected.page_start, Key::Char('1'))
                }
                _ => unreachable!(),
            };
            let text = &selected.candidates[index].text;
            let expected = format!("{}{text}", local.document.borrow());
            let (_, sample) = local
                .process(InputEvent::Key(key), None, &|document| {
                    assert_eq!(document, expected);
                    CommitOutcome::Applied
                })
                .unwrap();
            assert!(sample.selection.is_none());
            assert_eq!(sample.commit.unwrap().text, *text);
            type_text(&local, RAW);
        }
        let literal = local
            .host
            .capture_literal(&local.host.engine.borrow().frame())
            .unwrap();
        let expected = format!("{}{RAW}", local.document.borrow());
        assert_eq!(
            local
                .confirm_literal(&literal, &|document| {
                    assert_eq!(document, expected);
                    assert!(local.host.engine.borrow().pending_selection().is_none());
                    CommitOutcome::Applied
                })
                .unwrap(),
            CommitOutcome::Applied
        );
        type_text(&local, RAW);
        let (_, _) = local
            .process(InputEvent::Key(Key::Escape), None, &|_| {
                panic!("取消不能写入")
            })
            .unwrap();
        assert!(local.host.engine.borrow().frame().preedit.is_empty());
        println!("ACTIONS Space Down+Enter PageDown+1 literal Escape");

        type_text(&local, RAW);
        let previous = select(&local.host.engine.borrow().frame());
        for engine in [&local.host.engine, &local.host.projection] {
            engine
                .borrow_mut()
                .configure_experimental_strategy(ExperimentalStrategy::Stable)
                .unwrap();
        }
        let restored = local.host.engine.borrow().frame();
        assert!(
            local
                .host
                .engine
                .borrow()
                .search_diagnostic()
                .unwrap()
                .experiment
                .is_none()
        );
        assert_eq!(
            InputFrame {
                revision: restored.revision,
                ..base
            },
            restored
        );
        assert!(
            local
                .process(InputEvent::Key(Key::Enter), Some(previous), &|_| panic!(
                    "禁用后旧策略不能写入"
                ))
                .is_err()
        );
        println!(
            "RESTORED default-frame-equivalent no-replay persistent-learning=none native-window=not-run TSF=not-run"
        );
    }

    #[test]
    #[ignore = "需要固定 CC-CEDICT、lexical 和已审核 Witten–Bell 字符模型"]
    fn round35_actual_host_deep_request_cancel_publish_and_commit() {
        use deep::Status;
        use std::{env::var, thread, time::Duration};

        const RAW: &str = "menkouyouyibalansan";
        const TARGET: &str = "门口有一把蓝伞";
        let measured_keys = |local: &LocalHost, mode: &str| {
            for (index, key) in RAW.chars().enumerate() {
                let (_, sample) = local
                    .process(InputEvent::Key(Key::Char(key)), None, &|_| {
                        panic!("按键样本不能自动写入")
                    })
                    .unwrap();
                println!(
                    "REALTIME_HOST_STAGE mode={mode} event={index} core_ns={} projection_ns={} comparison_ns={} transaction_ns={} frame_ns={}",
                    sample.core_ns,
                    sample.projection_ns,
                    sample.comparison_ns,
                    sample.transaction_ns,
                    sample.frame_ns
                );
            }
        };
        let mut args = vec![
            var("CLOUDLEAF_R33_LITERAL_RUNTIME").unwrap(),
            "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431".into(),
            var("CLOUDLEAF_R33_LITERAL_LEXICAL").unwrap(),
            "36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5".into(),
        ];
        let ordinary = {
            let (local, _) =
                configured_host(&translation::LaunchOptions::parse(&args).unwrap()).unwrap();
            measured_keys(&local, "stable");
            assert_eq!(local.deep_status(), None);
            assert!(local.start_deep().is_err());
            local.host.engine.borrow().frame()
        };
        args.extend([
            "--experimental-candidates".into(),
            "realtime".into(),
            var("CLOUDLEAF_R34_CHARACTER").unwrap(),
            "516d78a23786470c5ba7c1c7ee45e82c80eaaccd7eb1e3b541faf55d8f93b44b".into(),
        ]);
        let (local, _) =
            configured_host(&translation::LaunchOptions::parse(&args).unwrap()).unwrap();
        assert!(local.host.context.borrow().is_none() && local.host.manager.borrow().is_none());
        let no_write = |_: &str| panic!("深度候选动作不能自动写入");
        let wait = |expected| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while matches!(
                local.deep_status(),
                Some(Status::Running | Status::Cancelling)
            ) {
                assert!(Instant::now() < deadline, "固定词典深度任务超时");
                local.poll_deep();
                thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(local.deep_status(), Some(expected));
        };
        let reenter = || {
            local
                .process(InputEvent::Key(Key::Escape), None, &no_write)
                .unwrap();
            type_text(&local, RAW);
            local.host.engine.borrow().frame()
        };
        let candidate = |frame: &InputFrame| {
            (
                frame.revision,
                frame
                    .candidates
                    .iter()
                    .find(|c| c.text == TARGET)
                    .unwrap()
                    .id
                    .clone(),
            )
        };

        measured_keys(&local, "realtime");
        let fast = local.host.engine.borrow().frame();
        assert!(fast.candidates.iter().all(|c| c.text != TARGET));
        assert_eq!(fast.candidates.len(), ordinary.candidates.len());
        local.start_deep().unwrap();
        assert_eq!(local.deep_status(), Some(Status::Running));
        assert!(local.start_deep().is_err());
        assert!(local.publish_deep().is_err());
        // 固定长句让后台先进入查询，再测量给出取消信号后的停止时间。
        thread::sleep(Duration::from_millis(3));
        local.cancel_deep();
        assert_eq!(local.deep_status(), Some(Status::Cancelling));
        wait(Status::Cancelled);
        assert!(local.start_deep().is_err());
        assert_eq!(local.host.engine.borrow().frame(), fast);

        let fast = reenter();
        local.start_deep().unwrap();
        wait(Status::Ready);
        assert_eq!(local.host.engine.borrow().frame(), fast);
        local
            .process(InputEvent::Key(Key::Left), None, &no_write)
            .unwrap();
        assert!(local.publish_deep().is_err());
        assert_eq!(local.host.engine.borrow().frame().preedit, RAW);

        let fast = reenter();
        local.start_deep().unwrap();
        wait(Status::Ready);
        assert_eq!(local.host.engine.borrow().frame(), fast);
        let expanded = local.publish_deep().unwrap();
        assert_eq!(local.deep_status(), Some(Status::Published));
        assert_ne!(expanded.revision, fast.revision);
        assert!(local.publish_deep().is_err());
        let (old_revision, old_id) = (fast.revision, fast.candidates[0].id.clone());
        assert!(
            local
                .process(
                    InputEvent::Key(Key::Enter),
                    Some((old_revision, old_id)),
                    &no_write
                )
                .is_err()
        );
        let (_, failed) = local
            .process(
                InputEvent::Key(Key::Space),
                Some(candidate(&expanded)),
                &|document| {
                    assert_eq!(document, TARGET);
                    CommitOutcome::NotApplied
                },
            )
            .unwrap();
        assert_eq!(failed.commit.as_ref().unwrap().text, TARGET);
        assert!(failed.selection.is_none());
        let (_, applied) = local
            .process(InputEvent::RetryCommit, None, &|document| {
                assert_eq!(document, TARGET);
                CommitOutcome::Applied
            })
            .unwrap();
        assert!(applied.selection.is_none());
        assert_ne!(
            applied.commit.as_ref().unwrap().id,
            failed.commit.unwrap().id
        );
        assert_eq!(local.document.borrow().as_str(), TARGET);
        println!(
            "REALTIME_HOST_STAGE mode=deep_applied event=retry core_ns={} projection_ns={} comparison_ns={} transaction_ns={} frame_ns={}",
            applied.core_ns,
            applied.projection_ns,
            applied.comparison_ns,
            applied.transaction_ns,
            applied.frame_ns
        );

        reenter();
        local.start_deep().unwrap();
        local
            .process(InputEvent::Key(Key::Backspace), None, &no_write)
            .unwrap();
        wait(Status::Cancelled);
        assert!(local.publish_deep().is_err());
        for invalidate in [
            InputEvent::FocusLost,
            InputEvent::SetMode(cloudleaf_types::InputMode::English),
            InputEvent::Key(Key::PageDown),
        ] {
            reenter();
            local.start_deep().unwrap();
            wait(Status::Ready);
            local.process(invalidate, None, &no_write).unwrap();
            assert!(local.publish_deep().is_err());
            local
                .process(InputEvent::Activate, None, &no_write)
                .unwrap();
            local
                .process(
                    InputEvent::SetMode(cloudleaf_types::InputMode::Chinese),
                    None,
                    &no_write,
                )
                .unwrap();
        }
        reenter();
        local.start_deep().unwrap();
        wait(Status::Ready);
        local.set_deep_user_generation(Some(2));
        assert!(local.publish_deep().is_err());
        reenter();
        local.start_deep().unwrap();
        wait(Status::Ready);
        local.set_deep_preferences_revision(2);
        assert!(local.publish_deep().is_err());

        reenter();
        local.start_deep().unwrap();
        wait(Status::Ready);
        let expanded = local.publish_deep().unwrap();
        let previous = candidate(&expanded);
        let (_, unknown) = local
            .process(InputEvent::Key(Key::Enter), Some(previous.clone()), &|_| {
                CommitOutcome::Unknown
            })
            .unwrap();
        assert!(unknown.selection.is_none());
        assert!(local.start_deep().is_err());
        assert!(
            local
                .process(InputEvent::RetryCommit, None, &no_write)
                .is_err()
        );
        local.reset().unwrap();
        type_text(&local, RAW);
        assert!(
            local
                .process(InputEvent::Key(Key::Enter), Some(previous), &no_write)
                .is_err()
        );
        assert_eq!(local.document.borrow().as_str(), TARGET);

        local.start_deep().unwrap();
        local.shutdown_deep();
        for sut in [&local.host.engine, &local.host.projection] {
            sut.borrow_mut()
                .configure_experimental_strategy(ExperimentalStrategy::Stable)
                .unwrap();
        }
        let final_frame = local.host.engine.borrow().frame();
        assert_eq!(
            final_frame,
            InputFrame {
                revision: final_frame.revision,
                ..ordinary
            }
        );
        assert!(local.start_deep().is_err());
        println!(
            "REALTIME fixed_dictionary=passed deep_request=passed automatic_publish=none Applied=passed NotApplied=passed Unknown=isolated retention=passed learning=none TSF=not-run"
        );
    }

    #[test]
    fn actual_host_controller_commit_once_stale_selection_and_original_fallback() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        assert!(local.host.context.borrow().is_none() && local.host.manager.borrow().is_none());
        type_text(&local, "nihao");
        let old = local.host.engine.borrow().frame();
        let writes = Cell::new(0);
        let sink = |_: &str| {
            writes.set(writes.get() + 1);
            CommitOutcome::Applied
        };
        local
            .process(
                InputEvent::Key(Key::Space),
                Some((old.revision, old.candidates[0].id.clone())),
                &sink,
            )
            .unwrap();
        assert_eq!(local.document.borrow().as_str(), "你好");
        assert_eq!(writes.get(), 1);
        assert!(
            local
                .process(
                    InputEvent::Key(Key::Space),
                    Some((old.revision, old.candidates[0].id.clone())),
                    &sink
                )
                .is_err()
        );
        assert_eq!(writes.get(), 1);
        type_text(&local, "qz");
        local
            .process(InputEvent::Key(Key::Enter), None, &sink)
            .unwrap();
        assert_eq!(local.document.borrow().as_str(), "你好qz");
    }
    #[test]
    fn unknown_blocks_replay_and_explicit_new_epoch_rejects_old_candidate() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        let old = local.host.engine.borrow().frame();
        let epoch = local.host.epoch.get();
        let writes = Cell::new(0);
        let sink = |_: &str| {
            writes.set(writes.get() + 1);
            CommitOutcome::Unknown
        };
        local
            .process(InputEvent::Key(Key::Space), None, &sink)
            .unwrap();
        assert_eq!(writes.get(), 1);
        assert!(local.host.quarantined.get());
        assert_eq!(
            local.host.engine.borrow().frame().state,
            cloudleaf_types::InputState::Committing
        );
        assert!(
            local
                .process(InputEvent::Key(Key::Space), None, &sink)
                .is_err()
        );
        assert!(local.process(InputEvent::FocusLost, None, &sink).is_err());
        assert_eq!(writes.get(), 1);
        assert!(local.retained.borrow().contains("nihao"));
        local.reset().unwrap();
        assert!(local.host.epoch.get() > epoch);
        assert!(
            local
                .process(
                    InputEvent::Key(Key::Space),
                    Some((old.revision, old.candidates[0].id.clone())),
                    &sink
                )
                .is_err()
        );
        assert_eq!(writes.get(), 1);
        assert!(!local.host.quarantined.get());
    }

    #[test]
    fn not_applied_keeps_original_and_a_later_explicit_selection_can_commit_once() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        let writes = Cell::new(0);
        let (frame, _) = local
            .process(InputEvent::Key(Key::Space), None, &|_| {
                writes.set(writes.get() + 1);
                CommitOutcome::NotApplied
            })
            .unwrap();
        assert_eq!(frame.preedit, "nihao");
        assert!(local.document.borrow().is_empty());
        assert!(!local.host.quarantined.get());
        assert_eq!(writes.get(), 1);
        local
            .process(InputEvent::RetryCommit, None, &|_| {
                writes.set(writes.get() + 1);
                CommitOutcome::Applied
            })
            .unwrap();
        assert_eq!(local.document.borrow().as_str(), "你好");
        assert_eq!(writes.get(), 2);
    }
    #[test]
    fn child_edit_focus_then_host_deactivation_preserves_raw_and_closes_candidates() {
        let view = Rc::new(Window::new(
            LocalHost::new(Host::new().unwrap()).unwrap(),
            TranslationController::new(None, Default::default()),
        ));
        type_text(&view.local, "nihao");
        let frame = view.local.host.engine.borrow().frame();
        *view.ui.borrow_mut() = Some(
            CandidateUi::isolated(view.local.host.clone(), frame, Rc::new(|_, _| Ok(()))).unwrap(),
        );
        // 安全：隐藏窗口使用实际WndProc；只向本测试创建的父子HWND发送焦点/激活消息。
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).unwrap().0);
            let class = w!("CloudleafRound17ChildFocusRegression");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&wc), 0);
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                770,
                580,
                None,
                None,
                Some(instance),
                Some(Rc::as_ptr(&view).cast()),
            )
            .unwrap();
            // SetFocus 返回上一个焦点 HWND；首次设置时可能为空，核对实际焦点。
            let _ = SetFocus(Some(window));
            assert_eq!(GetFocus(), window);
            let _ = SetFocus(Some(view.document.get()));
            assert_eq!(GetFocus(), view.document.get());
            assert_eq!(view.local.host.engine.borrow().frame().preedit, "nihao");
            SendMessageW(
                window,
                WM_ACTIVATE,
                Some(WPARAM(WA_INACTIVE as usize)),
                Some(LPARAM(0)),
            );
            let after = view.local.host.engine.borrow().frame();
            let retained = view.local.retained.borrow().clone();
            let candidates_closed = view.ui.borrow().is_none();
            DestroyWindow(window).unwrap();
            let mut quit = MSG::default();
            let _ = PeekMessageW(&mut quit, None, WM_QUIT, WM_QUIT, PM_REMOVE);
            UnregisterClassW(class, Some(instance)).unwrap();
            assert!(
                after.preedit.is_empty(),
                "整窗失活必须取消旧组合，而不是依赖父窗仍有键盘焦点"
            );
            assert_eq!(retained, "nihao");
            assert!(candidates_closed);
            assert!(view.local.document.borrow().is_empty());
        }
    }

    #[test]
    fn isolated_window_and_child_do_not_inherit_external_ime() {
        use windows::Win32::UI::Input::Ime::{ImmGetContext, ImmReleaseContext};
        let view = Rc::new(Window::new(
            LocalHost::new(Host::new().unwrap()).unwrap(),
            TranslationController::new(None, Default::default()),
        ));
        // 安全：检查本测试隐藏父子窗口的上下文；不切换用户布局或其他窗口的输入法。
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).unwrap().0);
            let class = w!("CloudleafRound17OwnImeRegression");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&wc), 0);
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                770,
                580,
                None,
                None,
                Some(instance),
                Some(Rc::as_ptr(&view).cast()),
            )
            .unwrap();
            let mut inherited = Vec::new();
            for hwnd in [window, view.document.get()] {
                let context = ImmGetContext(hwnd);
                inherited.push(!context.is_invalid());
                if !context.is_invalid() {
                    assert!(ImmReleaseContext(hwnd, context).as_bool());
                }
            }
            DestroyWindow(window).unwrap();
            let mut quit = MSG::default();
            let _ = PeekMessageW(&mut quit, None, WM_QUIT, WM_QUIT, PM_REMOVE);
            UnregisterClassW(class, Some(instance)).unwrap();
            assert_eq!(
                inherited,
                [false, false],
                "隔离键盘入口不得再把拼音交给系统输入法"
            );
        }
    }

    #[test]
    fn repeated_focus_loss_and_unknown_preserve_each_unacknowledged_raw_input() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        type_text(&local, "nihao");
        local
            .process(InputEvent::FocusLost, None, &|_| CommitOutcome::Applied)
            .unwrap();
        assert!(local.retained.borrow().contains("nihao"));
        local
            .process(InputEvent::Activate, None, &|_| CommitOutcome::Applied)
            .unwrap();
        type_text(&local, "zhongguo");
        local
            .process(InputEvent::FocusLost, None, &|_| CommitOutcome::Applied)
            .unwrap();
        assert!(local.retained.borrow().contains("nihao"));
        assert!(local.retained.borrow().contains("zhongguo"));
        local
            .process(InputEvent::Activate, None, &|_| CommitOutcome::Applied)
            .unwrap();
        type_text(&local, "woaini");
        local
            .process(InputEvent::Key(Key::Space), None, &|_| {
                CommitOutcome::Unknown
            })
            .unwrap();
        assert!(local.host.quarantined.get());
        for raw in ["nihao", "zhongguo", "woaini"] {
            assert!(
                local.retained.borrow().contains(raw),
                "尚未确认的旧材料不能被后续失焦或Unknown覆盖：{raw}"
            );
        }
        local.reset().unwrap();
        assert!(
            local.retained.borrow().is_empty(),
            "明确新会话才确认并清除旧保全材料"
        );
    }

    #[test]
    fn retained_capacity_failure_quarantines_before_clearing_current_composition() {
        let local = LocalHost::new(Host::new().unwrap()).unwrap();
        *local.retained.borrow_mut() = "x".repeat(16384);
        type_text(&local, "nihao");
        let before = local.host.engine.borrow().frame();
        let projected_before = local.host.projection.borrow().frame();
        let result = local.process(InputEvent::FocusLost, None, &|_| CommitOutcome::Applied);
        assert!(result.is_err());
        assert!(local.host.quarantined.get());
        assert_eq!(local.retained.borrow().as_str(), "x".repeat(16384));
        assert_eq!(local.host.engine.borrow().frame(), before);
        assert_eq!(local.host.projection.borrow().frame(), projected_before);
        assert_eq!(before.preedit, "nihao");
        assert!(local.document.borrow().is_empty());
    }

    fn scheme_local() -> LocalHost {
        let snapshot = Arc::new(SearchSnapshot::from_verified_tsv("# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\nnihao\tni hao\t你好\t\tunknown\t\tmechanical\tnihao\tMIT\nnonghu\tnong hu\t农户\t\tunknown\t\tmechanical\tnonghu\tMIT\nzhongguo\tzhong guo\t中国\t\tunknown\t\tmechanical\tzhongguo\tMIT\nni0\tni\t你\t\tunknown\t\tmechanical\tni0\tMIT\nni1\tni\t尼\t\tunknown\t\tmechanical\tni1\tMIT\nni2\tni\t泥\t\tunknown\t\tmechanical\tni2\tMIT\nni3\tni\t拟\t\tunknown\t\tmechanical\tni3\tMIT\nni4\tni\t逆\t\tunknown\t\tmechanical\tni4\tMIT\nni5\tni\t匿\t\tunknown\t\tmechanical\tni5\tMIT\nni6\tni\t妮\t\tunknown\t\tmechanical\tni6\tMIT\nni7\tni\t霓\t\tunknown\t\tmechanical\tni7\tMIT\nni8\tni\t腻\t\tunknown\t\tmechanical\tni8\tMIT\nni9\tni\t溺\t\tunknown\t\tmechanical\tni9\tMIT\nni10\tni\t呢\t\tunknown\t\tmechanical\tni10\tMIT\nni11\tni\t旎\t\tunknown\t\tmechanical\tni11\tMIT\n", "87fc5f6e465ef421da4428b4e0fa08c88907b850c932b9b8690294d3fac53ded").unwrap());
        let config = cloudleaf_search::Config {
            ranker: cloudleaf_search::Ranker::Structural,
            method: cloudleaf_search::Method::PositionDag,
            output_k: 10,
            max_input_bytes: 64,
            max_letters: 64,
            ..Default::default()
        };
        LocalHost::new(Host::with_search(snapshot, config, InputConfig::default(), false).unwrap())
            .unwrap()
    }

    #[test]
    fn scheme_switch_preserves_raw_cursor_and_rejects_the_old_candidate() {
        let local = scheme_local();
        type_text(&local, "nihao");
        local
            .process(InputEvent::Key(Key::Left), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        let before = local.host.engine.borrow().frame();
        let config = cloudleaf_input::SchemeConfig {
            scheme: cloudleaf_input::PinyinScheme::AbbreviatedPinyin,
            ..Default::default()
        };
        let after = local.switch_scheme(config.clone()).unwrap();
        assert_eq!(after.preedit, before.preedit);
        assert_eq!(after.cursor, before.cursor);
        assert!(after.revision > before.revision);
        assert_eq!(local.host.engine.borrow().pinyin_scheme(), Some(&config));
        assert_eq!(
            local.host.projection.borrow().pinyin_scheme(),
            Some(&config)
        );
        assert!(
            local
                .process(
                    InputEvent::Key(Key::Space),
                    Some((before.revision, before.candidates[0].id.clone())),
                    &|_| panic!("旧候选不能写文档")
                )
                .is_err()
        );
        assert!(local.document.borrow().is_empty());
    }

    #[test]
    fn failed_or_unknown_commit_blocks_settings_without_partial_change() {
        for outcome in [CommitOutcome::NotApplied, CommitOutcome::Unknown] {
            let local = scheme_local();
            type_text(&local, "nihao");
            local
                .process(InputEvent::Key(Key::Space), None, &|_| outcome)
                .unwrap();
            let actual = local.host.engine.borrow().frame();
            let projected = local.host.projection.borrow().frame();
            let config = cloudleaf_input::SchemeConfig {
                scheme: cloudleaf_input::PinyinScheme::AbbreviatedPinyin,
                ..Default::default()
            };
            assert!(local.switch_scheme(config).is_err());
            assert_eq!(local.host.engine.borrow().frame(), actual);
            assert_eq!(local.host.projection.borrow().frame(), projected);
            assert_eq!(
                local.host.engine.borrow().pinyin_scheme(),
                Some(&cloudleaf_input::SchemeConfig::default())
            );
            assert!(local.document.borrow().is_empty());
        }
    }

    #[test]
    fn projection_preflight_failure_never_changes_the_first_engine() {
        let local = scheme_local();
        type_text(&local, "nihao");
        local
            .host
            .projection
            .borrow_mut()
            .handle(InputEvent::Key(Key::Space));
        let actual = local.host.engine.borrow().frame();
        let projected = local.host.projection.borrow().frame();
        let config = cloudleaf_input::SchemeConfig {
            scheme: cloudleaf_input::PinyinScheme::AbbreviatedPinyin,
            ..Default::default()
        };
        assert!(local.switch_scheme(config).is_err());
        assert_eq!(local.host.engine.borrow().frame(), actual);
        assert_eq!(local.host.projection.borrow().frame(), projected);
    }

    #[test]
    fn configured_host_keeps_page_selection_in_the_real_input_core() {
        let local = scheme_local();
        type_text(&local, "ni");
        let before = local.host.engine.borrow().frame();
        assert_eq!(before.candidates.len(), 10);
        local
            .process(InputEvent::Key(Key::PageDown), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        let paged = local.host.engine.borrow().frame();
        assert_eq!(paged.page_start, 5);
        let expected = paged.candidates[6].text.clone();
        local
            .process(InputEvent::Key(Key::Char('2')), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        assert_eq!(local.document.borrow().as_str(), expected);
        assert_eq!(local.host.engine.borrow().frame().preedit, "");
    }

    #[test]
    fn dictionary_swap_defers_composition_and_unknown_then_invalidates_old_owners() {
        let local = scheme_local();
        let (base, _) = local.host.engine.borrow().search_resources().unwrap();
        let bound = local.resource_bounds.unwrap();
        let substituted = Arc::new(
            base.with_user_layer(
                "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n",
                &std::collections::BTreeMap::new(),
            ).unwrap()
        );
        assert_ne!(base.version(), substituted.version());
        type_text(&local, "nihao");
        local
            .process(InputEvent::Key(Key::Left), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        let composing = local.host.engine.borrow().frame();
        let former_candidate = composing.candidates[0].id.clone();
        let former_literal = local.host.capture_literal(&composing).unwrap();
        assert!(
            resources::install(&local, bound, &substituted, None, || {
                panic!("有组合时不得确认新资源")
            })
            .unwrap()
            .is_none()
        );
        assert_eq!(local.host.engine.borrow().frame(), composing);

        local
            .process(InputEvent::Key(Key::Space), None, &|_| {
                CommitOutcome::Unknown
            })
            .unwrap();
        assert!(
            resources::install(&local, bound, &substituted, None, || {
                panic!("Unknown 只能由原有确认流程处置")
            })
            .unwrap()
            .is_none()
        );
        assert!(local.host.quarantined.get());
        assert!(local.retained.borrow().contains("nihao"));
        assert!(local.document.borrow().is_empty());

        local.reset().unwrap();
        let capture = Captured::new(&local, Direction::EnZh, "original").unwrap();
        let before = local.host.engine.borrow().revision();
        assert!(
            resources::install(&local, bound, &substituted, None, || Err(
                "后端未确认".into()
            ))
            .is_err()
        );
        assert_eq!(
            local.host.engine.borrow().search_snapshot_version(),
            Some(base.version())
        );
        assert_eq!(local.host.engine.borrow().revision(), before);
        assert!(capture.current(&local, "original", before));

        let new = resources::install(&local, bound, &substituted, None, || Ok(()))
            .unwrap()
            .unwrap();
        assert!(!capture.current(&local, "original", before));
        assert_eq!(new.revision, before + 1);
        assert_eq!(new, local.host.projection.borrow().frame());
        type_text(&local, "nihao");
        let current = local.host.engine.borrow().frame();
        assert_ne!(current.candidates[0].id, former_candidate);
        let selected = local.process(
            InputEvent::Key(Key::Enter),
            Some((composing.revision, former_candidate)),
            &|_| panic!("旧候选不能写入新资源"),
        );
        assert!(selected.is_err());
        assert!(
            local
                .confirm_literal(&former_literal, &|_| panic!("旧原文身份不能写入新词典会话"))
                .is_err()
        );
        assert!(local.document.borrow().is_empty());
    }

    #[test]
    fn hot_settings_preserve_composition_cursor_and_apply_exact_candidate_limits() {
        use cloudleaf_settings::{InputFuzzyPair, InputPreferences, InputScheme};
        let local = scheme_local();
        let previous = local.host.engine.borrow().search_resources().unwrap().0;
        type_text(&local, "nihao");
        local
            .process(InputEvent::Key(Key::Left), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        let composing = local.host.engine.borrow().frame();
        let preferences = InputPreferences {
            scheme: InputScheme::Abbreviated,
            fuzzy_pairs: vec![InputFuzzyPair::NL],
            correction: true,
            mixed_input: true,
            page_size: 2,
            max_candidates: 4,
            ..InputPreferences::default()
        };
        assert!(settings::apply(&local, &preferences).unwrap().is_none());
        assert_eq!(local.host.engine.borrow().frame(), composing);
        assert_eq!(local.host.projection.borrow().frame(), composing);
        local
            .process(InputEvent::Key(Key::Escape), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        let before = local.host.engine.borrow().frame();
        let captured = Captured::new(&local, Direction::EnZh, "original").unwrap();
        assert!(captured.current(&local, "original", before.revision));
        let applied = settings::apply(&local, &preferences).unwrap().unwrap();
        assert!(!captured.current(&local, "original", before.revision));
        assert_eq!(applied.page_size, 2);
        assert_eq!(applied.revision, before.revision + 1);
        assert_eq!(local.host.projection.borrow().frame(), applied);
        for engine in [&local.host.engine, &local.host.projection] {
            let engine = engine.borrow();
            assert!(engine.mixed_input_enabled());
            assert_eq!(engine.pinyin_scheme(), Some(&preferences.scheme_config()));
            assert!(Arc::ptr_eq(
                &previous,
                &engine.search_resources().unwrap().0
            ));
        }

        type_text(&local, "ni");
        let first_page = local.host.engine.borrow().frame();
        assert_eq!(first_page.candidates.len(), 4);
        assert!(local.document.borrow().is_empty());
    }

    #[test]
    fn hot_settings_live_receipt_reports_deferral_application_and_corrupt_file_rollback() {
        use cloudleaf_settings::{
            RuntimeSettingsReason, RuntimeSettingsStatus, read_runtime_receipts,
        };
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "cloudleaf-host-settings-{}-{nonce}",
            std::process::id()
        ));
        let local = scheme_local();
        let repository = InputPreferencesRepository::new(directory.clone());
        let mut observed =
            settings::Runtime::start(directory.clone(), repository.load().unwrap()).unwrap();
        let wait =
            |observed: &mut settings::Runtime, expected: RuntimeSettingsStatus, revision: u64| {
                let started = std::time::Instant::now();
                loop {
                    observed.tick(&local);
                    let receipts = read_runtime_receipts(&directory).unwrap();
                    if let Some(receipt) = receipts.into_iter().find(|receipt| {
                        receipt.status == expected && receipt.active.revision == revision
                    }) {
                        return receipt;
                    }
                    assert!(started.elapsed() < Duration::from_secs(5), "状态回执超时");
                    std::thread::sleep(Duration::from_millis(15));
                }
            };
        let initial = wait(&mut observed, RuntimeSettingsStatus::Applied, 1);
        assert_eq!(initial.generation, 1);
        type_text(&local, "nihao");
        let composing = local.host.engine.borrow().frame();
        let config = cloudleaf_settings::InputPreferences {
            page_size: 2,
            max_candidates: 4,
            ..Default::default()
        };
        let saved = repository.save(&config).unwrap();
        let deferred = wait(&mut observed, RuntimeSettingsStatus::Deferred, 1);
        assert_eq!(deferred.pending_revision, Some(saved.revision));
        assert_eq!(local.host.engine.borrow().frame(), composing);
        local
            .process(InputEvent::Key(Key::Escape), None, &|_| {
                CommitOutcome::Applied
            })
            .unwrap();
        let applied = wait(
            &mut observed,
            RuntimeSettingsStatus::Applied,
            saved.revision,
        );
        assert_eq!(applied.active, saved);
        assert_eq!(applied.generation, 2);
        assert_eq!(initial.dictionary_version, applied.dictionary_version);
        assert_eq!(local.host.engine.borrow().frame().page_size, 2);
        std::fs::write(directory.join("input-settings.json"), b"{").unwrap();
        let rejected = wait(
            &mut observed,
            RuntimeSettingsStatus::Rejected,
            applied.active.revision,
        );
        assert_eq!(rejected.active, applied.active);
        assert_eq!(rejected.generation, applied.generation);
        assert_eq!(rejected.reason, Some(RuntimeSettingsReason::RecoveredFile));
        assert_eq!(local.host.engine.borrow().frame().page_size, 2);
        assert_eq!(local.host.projection.borrow().frame().page_size, 2);
        drop(observed);
        let started = std::time::Instant::now();
        while !read_runtime_receipts(&directory).unwrap().is_empty() {
            assert!(started.elapsed() < Duration::from_secs(5), "设置回执未关闭");
            std::thread::sleep(Duration::from_millis(15));
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn hot_settings_hold_unknown_through_recovery_without_replaying_document() {
        let local = scheme_local();
        type_text(&local, "nihao");
        local
            .process(InputEvent::Key(Key::Space), None, &|_| {
                CommitOutcome::Unknown
            })
            .unwrap();
        let unknown = local.host.engine.borrow().frame();
        let preferences = cloudleaf_settings::InputPreferences {
            page_size: 2,
            max_candidates: 4,
            ..Default::default()
        };
        assert!(settings::apply(&local, &preferences).unwrap().is_none());
        assert_eq!(local.host.engine.borrow().frame(), unknown);
        assert!(local.host.quarantined.get());
        assert!(local.document.borrow().is_empty());
        local.reset().unwrap();
        assert!(settings::apply(&local, &preferences).unwrap().is_some());
        assert!(local.document.borrow().is_empty());
    }

    #[test]
    fn hot_settings_invalid_search_capacity_leaves_both_engines_untouched() {
        let local = scheme_local();
        let before = local.host.engine.borrow().frame();
        let preferences = cloudleaf_settings::InputPreferences {
            page_size: 2,
            max_candidates: 25,
            ..Default::default()
        };
        assert_eq!(
            settings::apply(&local, &preferences).unwrap_err(),
            cloudleaf_settings::RuntimeSettingsReason::IncompatibleHost
        );
        assert_eq!(local.host.engine.borrow().frame(), before);
        assert_eq!(local.host.projection.borrow().frame(), before);
    }

    #[test]
    fn selection_proof_is_returned_only_after_applied_and_retry_has_new_identity() {
        let local = scheme_local();
        type_text(&local, "nihao");
        let (_, rejected) = local
            .process(InputEvent::Key(Key::Space), None, &|_| {
                CommitOutcome::NotApplied
            })
            .unwrap();
        assert!(rejected.selection.is_none());
        let failed = local
            .host
            .engine
            .borrow()
            .pending_selection()
            .unwrap()
            .clone();
        assert!(local.document.borrow().is_empty());
        let (_, applied) = local
            .process(InputEvent::RetryCommit, None, &|_| CommitOutcome::Applied)
            .unwrap();
        let selected = applied.selection.unwrap();
        assert_ne!(selected.commit_id, failed.commit_id);
        assert_eq!(selected.entries, failed.entries);
        assert_eq!(selected.candidate_id, failed.candidate_id);
        assert!(local.host.engine.borrow().pending_selection().is_none());
        let before = local.document.borrow().clone();
        assert!(
            local
                .process(
                    InputEvent::CommitSucceeded {
                        id: failed.commit_id
                    },
                    None,
                    &|_| { panic!("迟到确认不能再次调用写入端") }
                )
                .is_err()
        );
        assert_eq!(*local.document.borrow(), before);

        let unknown = scheme_local();
        type_text(&unknown, "nihao");
        let (_, uncertain) = unknown
            .process(InputEvent::Key(Key::Space), None, &|_| {
                CommitOutcome::Unknown
            })
            .unwrap();
        assert!(uncertain.selection.is_none());
        assert!(unknown.host.quarantined.get());
        assert!(unknown.document.borrow().is_empty());
        assert!(
            unknown
                .process(InputEvent::RetryCommit, None, &|_| {
                    panic!("Unknown不能自动重放或产生学习凭据")
                })
                .is_err()
        );
        assert!(unknown.retained.borrow().contains("nihao"));
    }
}
