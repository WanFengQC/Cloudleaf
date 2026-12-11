//! 会话与编辑事务；TSF 锁内只操作内存与宿主文本。
use super::{
    boundary, budget,
    candidate::CandidateUi,
    ownership::{Ledger, NativeEnvelope, Outcome, OwnedEvent},
    recovery::RecoveryWindow,
    watchdog::{Detection, Watchdog},
};
#[cfg(test)]
use cloudleaf_dictionary::{Dictionary, PROTOTYPE_TSV};
use cloudleaf_input::{
    ExperimentalStrategy, InputConfig, InputEngine, LanguageSnapshot, SearchCapacityBounds,
    SearchSnapshot,
};
use cloudleaf_types::{
    CommitOutcome, EventResult, InputEvent, InputFrame, InputMode, Key, KeyDisposition,
    utf8_to_utf16_offset,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{E_FAIL, E_UNEXPECTED, RECT},
    System::{
        Com::CoTaskMemFree,
        Threading::GetCurrentThreadId,
        Variant::{VARIANT, VT_EMPTY, VT_UNKNOWN, VariantClear},
    },
    UI::TextServices::*,
};
use windows_core::{Error, Interface, Result, implement};
#[path = "native_mode.rs"]
mod native_mode;
#[path = "native_runtime.rs"]
pub(super) mod native_runtime;
#[path = "native_translation.rs"]
pub(super) mod native_translation;

pub(crate) fn candidate_panel_executable() -> windows_core::Result<std::path::PathBuf> {
    native_translation::panel_executable()
}

pub(crate) fn candidate_settings_directory() -> windows_core::Result<std::path::PathBuf> {
    native_runtime::settings_directory()
}

pub(crate) const QUEUE_LIMIT: usize = 32;
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
pub(crate) type Shared = Rc<Host>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CandidatePresentation {
    pub annotations: bool,
    pub definitions: bool,
    pub definition_generation: u64,
}

impl Default for CandidatePresentation {
    fn default() -> Self {
        Self {
            annotations: true,
            definitions: true,
            definition_generation: 0,
        }
    }
}

struct PendingWrite {
    epoch: u64,
    action: &'static str,
    planned: EventResult,
    outcome: Outcome,
    native: Option<NativeEnvelope>,
}
pub(crate) struct Host {
    // 固定对象预算凭证本身持有模块租约，避免 Host 另计同一存活边界。
    recovery_budget: Arc<budget::Reservation>,
    pub(super) search_resource_bounds: Option<SearchCapacityBounds>,
    epoch_cost: (usize, usize),
    epoch_budget: RefCell<Option<(u64, Arc<budget::Reservation>)>>,
    pending_write: RefCell<Option<PendingWrite>>,
    native_runtime: RefCell<Option<native_runtime::Runtime>>,
    pub(super) candidate_presentation: Cell<CandidatePresentation>,
    pub(super) native_shortcuts: RefCell<Option<super::translation_menu::Shortcuts>>,
    native_translation: RefCell<Option<native_translation::NativeTranslation>>,
    #[cfg(test)]
    translation_fixture: RefCell<Option<(std::path::PathBuf, Option<std::path::PathBuf>)>>,
    pub owner: u32,
    pub epoch: Cell<u64>,
    pub engine: RefCell<InputEngine>,
    projection: RefCell<InputEngine>,
    // 即使服务停用，外部 COM 引用仍可保留 Host 和实际索引。
    native_snapshot_reservation: RefCell<[Option<Arc<budget::Reservation>>; 2]>,
    instance: u64,
    native_sequence: Cell<u64>,
    owned: RefCell<Ledger>,
    watchdog: RefCell<Option<Watchdog>>,
    recovery: RefCell<Option<Rc<RecoveryWindow>>>,
    scope_proof: Cell<Option<Instant>>,
    native_scheduled: Cell<bool>,
    native_callback: Cell<u64>,
    active_owned: Cell<Option<u64>>,
    draining_native: Cell<bool>,
    pub context: RefCell<Option<ITfContext>>,
    pub composition: RefCell<Option<ITfComposition>>,
    pub manager: RefCell<Option<ITfThreadMgr>>,
    pub client: Cell<u32>,
    pub ui: RefCell<Option<CandidateUi>>,
    queue: RefCell<VecDeque<Operation>>,
    scheduled: Cell<bool>,
    pending_layout: RefCell<Option<(u64, Instant)>>,
    next_operation: Cell<u64>,
    layout_cookie: Cell<Option<u32>>,
    text_cookie: Cell<Option<u32>>,
    retry_layout: Cell<bool>,
    unknown_text: Cell<bool>,
    pub quarantined: Cell<bool>,
    pub ending: Cell<bool>,
    pub(crate) display_attribute_atom: Cell<Option<u32>>,
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop_platform();
    }
}
#[derive(Clone)]
pub(super) struct LiteralAction {
    session: u64,
    epoch: u64,
    revision: u64,
    lexicon: Option<String>,
}
impl LiteralAction {
    fn available(frame: &InputFrame) -> bool {
        frame.mode == InputMode::Chinese && !frame.preedit.is_empty()
    }
}

#[derive(Clone)]
enum Operation {
    #[cfg(test)]
    Key(Key),
    NativeKey(NativeEnvelope),
    Select(u64, String),
    Literal(LiteralAction),
    Refresh,
    Cancel,
    Owned(u64),
}
struct RestoreFlag<'a> {
    flag: &'a Cell<bool>,
    previous: bool,
    epoch: Option<(&'a Cell<u64>, u64)>,
}
impl<'a> RestoreFlag<'a> {
    fn set(flag: &'a Cell<bool>, value: bool) -> Self {
        Self {
            flag,
            previous: flag.replace(value),
            epoch: None,
        }
    }

    fn set_in_epoch(flag: &'a Cell<bool>, value: bool, epoch: &'a Cell<u64>) -> Self {
        Self {
            flag,
            previous: flag.replace(value),
            epoch: Some((epoch, epoch.get())),
        }
    }
}
impl Drop for RestoreFlag<'_> {
    fn drop(&mut self) {
        if self
            .epoch
            .is_none_or(|(current, expected)| current.get() == expected)
        {
            self.flag.set(self.previous);
        }
    }
}
fn same_semantics(actual: &EventResult, planned: &EventResult) -> bool {
    let mut planned = planned.clone();
    planned.frame.revision = actual.frame.revision;
    if let (Some(actual), Some(planned)) = (&actual.commit, &mut planned.commit) {
        planned.id = actual.id;
    }
    actual == &planned
}
/// 从固定的已加载原型字段推导保守容量；所有输入/候选上界均来自现有核心约定。
#[cfg(test)]
fn recovery_cost() -> (usize, usize) {
    static COST: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
    *COST.get_or_init(|| {
        let mut largest_fields = 0;
        let mut largest_text = 64;
        for row in PROTOTYPE_TSV.lines().skip(2) {
            let columns: Vec<_> = row.split('\t').collect();
            if columns.len() == 6 {
                largest_fields = largest_fields.max(
                    [0, 2, 4, 5]
                        .iter()
                        .map(|index| columns[*index].len())
                        .sum::<usize>(),
                );
                largest_text = largest_text.max(columns[2].len());
            }
        }
        // String 使用两倍字段容量并逐分配计入32字节元数据；候选向量按128个槽覆盖增长。
        let candidate =
            std::mem::size_of::<cloudleaf_types::Candidate>() + largest_fields * 2 + 4 * 32;
        let event =
            std::mem::size_of::<OwnedEvent>() + 128 * candidate + 128 + largest_text * 2 + 256;
        // 同时覆盖 ledger、执行克隆、候选UI/两引擎帧和跨外调临时副本。
        let fixed = event * (QUEUE_LIMIT * 2 + 16) + 8192;
        // 包括来源数字/格式/原因、UTF8构建副本、UTF16转换及EDIT内拷贝，不使用平均文本长度。
        let text = (4096 + QUEUE_LIMIT * (1024 + largest_text * 2)) * 32;
        (text, fixed)
    })
}
fn checked_cost(value: Option<usize>) -> Result<usize> {
    value.ok_or_else(|| Error::new(E_FAIL, "搜索恢复容量溢出"))
}

fn search_recovery_cost(bounds: SearchCapacityBounds) -> Result<((usize, usize), usize, usize)> {
    // 上界为有效字节/结构容量；再为String增长与每次分配留出原有保守余量。
    let frame_bytes = checked_cost(
        bounds
            .max_frame_bytes
            .checked_mul(2)
            .and_then(|value| value.checked_add(bounds.max_candidates.checked_mul(4 * 32)?))
            .and_then(|value| value.checked_add(128)),
    )?;
    let diagnostic_bytes = checked_cost(
        bounds
            .max_diagnostic_bytes
            .checked_mul(2)
            .and_then(|value| {
                value.checked_add(
                    bounds
                        .max_candidates
                        .checked_mul(bounds.max_input_bytes)?
                        .checked_mul(4 * 32)?,
                )
            })
            .and_then(|value| value.checked_add(256)),
    )?;
    let largest_text = bounds.max_candidate_text_bytes.max(bounds.max_input_bytes);
    let event = checked_cost(
        std::mem::size_of::<OwnedEvent>()
            .checked_add(frame_bytes)
            .and_then(|value| value.checked_add(largest_text.checked_mul(2)?))
            .and_then(|value| value.checked_add(256)),
    )?;
    let fixed = checked_cost(
        event
            .checked_mul(QUEUE_LIMIT * 2 + 16)
            .and_then(|value| value.checked_add(8192)),
    )?;
    let text = checked_cost(
        largest_text
            .checked_mul(2)
            .and_then(|value| value.checked_add(1024))
            .and_then(|value| value.checked_mul(QUEUE_LIMIT))
            .and_then(|value| value.checked_add(4096))
            .and_then(|value| value.checked_mul(32)),
    )?;
    Ok(((text, fixed), frame_bytes, diagnostic_bytes))
}

impl Host {
    #[cfg(test)]
    pub fn new() -> Result<Shared> {
        let dictionary =
            Dictionary::from_tsv(PROTOTYPE_TSV).map_err(|_| Error::from_hresult(E_FAIL))?;
        let projection = InputEngine::new(dictionary.clone());
        let fixed =
            std::mem::size_of::<Self>() + super::recovery::fixed_cost() + PROTOTYPE_TSV.len() * 32;
        Self::from_engines(
            InputEngine::new(dictionary),
            projection,
            fixed,
            recovery_cost(),
            None,
        )
    }

    pub fn with_search(
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        config: InputConfig,
        managed_resources: bool,
    ) -> Result<Shared> {
        let dictionary_bytes = snapshot.estimated_bytes();
        let engine = InputEngine::with_search(snapshot.clone(), search_config.clone(), config)
            .map_err(|_| Error::new(E_FAIL, "输入搜索配置无效"))?;
        let projection = InputEngine::with_search(snapshot, search_config, config)
            .map_err(|_| Error::new(E_FAIL, "投影搜索配置无效"))?;
        Self::from_search_engines(engine, projection, dictionary_bytes, managed_resources)
    }

    pub fn with_language(
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        language: Arc<LanguageSnapshot>,
        config: InputConfig,
        managed_resources: bool,
    ) -> Result<Shared> {
        Self::with_experiment(
            snapshot,
            search_config,
            language,
            config,
            managed_resources,
            ExperimentalStrategy::Stable,
        )
    }

    pub fn with_experiment(
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        language: Arc<LanguageSnapshot>,
        config: InputConfig,
        managed_resources: bool,
        experiment: ExperimentalStrategy,
    ) -> Result<Shared> {
        let research_bytes = match &experiment {
            ExperimentalStrategy::Context { character, .. }
            | ExperimentalStrategy::Combined { character } => character.estimated_bytes(),
            ExperimentalStrategy::Realtime { character, .. } => {
                character.estimated_bytes() + 2 * cloudleaf_input::MAX_DEEP_SNAPSHOT_BYTES
            }
            ExperimentalStrategy::Stable | ExperimentalStrategy::Assisted => 0,
        };
        let fixed_bytes = checked_cost(
            snapshot
                .estimated_bytes()
                .checked_add(language.estimated_bytes())
                .and_then(|bytes| bytes.checked_add(research_bytes)),
        )?;
        let mut engine = InputEngine::with_language(
            snapshot.clone(),
            search_config.clone(),
            language.clone(),
            None,
            config,
        )
        .map_err(|_| Error::new(E_FAIL, "输入语言配置无效"))?;
        let mut projection =
            InputEngine::with_language(snapshot, search_config, language, None, config)
                .map_err(|_| Error::new(E_FAIL, "投影语言配置无效"))?;
        if !matches!(experiment, ExperimentalStrategy::Stable) {
            projection.set_deep_candidate_capture(false);
            engine
                .configure_experimental_strategy(experiment.clone())
                .map_err(|_| Error::new(E_FAIL, "输入实验策略配置无效"))?;
            projection
                .configure_experimental_strategy(experiment)
                .map_err(|_| Error::new(E_FAIL, "投影实验策略配置无效"))?;
        }
        Self::from_search_engines(engine, projection, fixed_bytes, managed_resources)
    }

    fn from_search_engines(
        engine: InputEngine,
        projection: InputEngine,
        dictionary_bytes: usize,
        managed_resources: bool,
    ) -> Result<Shared> {
        let mut bounds = engine
            .search_capacity_bounds()
            .ok_or_else(|| Error::new(E_FAIL, "缺少搜索容量约定"))?;
        if managed_resources {
            let managed = SearchSnapshot::managed_resource_capacity_bounds();
            bounds.max_candidate_text_bytes = bounds
                .max_candidate_text_bytes
                .max(managed.max_candidate_text_bytes);
            bounds.max_frame_bytes = bounds.max_frame_bytes.max(managed.max_frame_bytes);
            bounds.max_diagnostic_bytes = bounds
                .max_diagnostic_bytes
                .max(managed.max_diagnostic_bytes);
        }
        let (epoch_cost, frame_bytes, diagnostic_bytes) = search_recovery_cost(bounds)?;
        // 快照与两份持久诊断按Host保守计费，事件FIFO只复制frame，不重复计诊断。
        let fixed = checked_cost(
            std::mem::size_of::<Self>()
                .checked_add(super::recovery::fixed_cost())
                .and_then(|value| value.checked_add(dictionary_bytes))
                // 两个引擎的待选来源、明确重试和平台短暂副本，最多64条稳定ID/指纹。
                .and_then(|value| value.checked_add(128 * 1024))
                // 两个引擎各自持有有界音节转移缓存，切换方案时无需扩大总预算。
                .and_then(|value| value.checked_add(engine.search_cache_capacity_bytes()))
                .and_then(|value| value.checked_add(projection.search_cache_capacity_bytes()))
                .and_then(|value| value.checked_add(frame_bytes.checked_mul(2)?))
                .and_then(|value| value.checked_add(diagnostic_bytes.checked_mul(2)?)),
        )?;
        Self::from_engines(engine, projection, fixed, epoch_cost, Some(bounds))
    }

    fn from_engines(
        engine: InputEngine,
        projection: InputEngine,
        fixed: usize,
        epoch_cost: (usize, usize),
        search_resource_bounds: Option<SearchCapacityBounds>,
    ) -> Result<Shared> {
        if !budget::can_reserve_host(fixed) {
            return Err(Error::new(E_FAIL, "模块恢复固定对象预算已满"));
        }
        let recovery_budget = budget::reserve_host(fixed)
            .map(Arc::new)
            .ok_or_else(|| Error::new(E_FAIL, "模块恢复固定对象预算已满"))?;
        Ok(Rc::new(Self {
            recovery_budget,
            search_resource_bounds,
            epoch_cost,
            epoch_budget: RefCell::new(None),
            pending_write: RefCell::new(None),
            native_runtime: RefCell::new(None),
            candidate_presentation: Cell::new(CandidatePresentation::default()),
            native_shortcuts: RefCell::new(None),
            native_translation: RefCell::new(None),
            #[cfg(test)]
            translation_fixture: RefCell::new(None),
            // 安全：只读取线程标识，没有外部资源。
            owner: unsafe { GetCurrentThreadId() },
            epoch: Cell::new(1),
            engine: RefCell::new(engine),
            projection: RefCell::new(projection),
            native_snapshot_reservation: RefCell::new([None, None]),
            instance: NEXT_INSTANCE
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                    value.checked_add(1)
                })
                .map_err(|_| Error::from_hresult(E_UNEXPECTED))?,
            native_sequence: Cell::new(1),
            owned: RefCell::new(Ledger::new()),
            watchdog: RefCell::new(None),
            recovery: RefCell::new(None),
            scope_proof: Cell::new(None),
            native_scheduled: Cell::new(false),
            native_callback: Cell::new(1),
            active_owned: Cell::new(None),
            draining_native: Cell::new(false),
            context: RefCell::new(None),
            composition: RefCell::new(None),
            manager: RefCell::new(None),
            client: Cell::new(0),
            ui: RefCell::new(None),
            queue: RefCell::new(VecDeque::new()),
            scheduled: Cell::new(false),
            pending_layout: RefCell::new(None),
            next_operation: Cell::new(1),
            layout_cookie: Cell::new(None),
            text_cookie: Cell::new(None),
            retry_layout: Cell::new(false),
            unknown_text: Cell::new(false),
            quarantined: Cell::new(false),
            ending: Cell::new(false),
            display_attribute_atom: Cell::new(None),
        }))
    }
    pub fn check(&self) -> Result<()> {
        // 安全：只比较本线程标识。
        if unsafe { GetCurrentThreadId() } != self.owner {
            return Err(Error::from_hresult(E_UNEXPECTED));
        }
        if let Some(window) = self.recovery.borrow().as_ref() {
            let handle = window.repair()?;
            if let Some(monitor) = self.watchdog.borrow().as_ref() {
                monitor.set_window(handle);
            }
        }
        Ok(())
    }
    pub fn recovery_reservation(&self) -> Arc<budget::Reservation> {
        self.recovery_budget.clone()
    }
    fn reserve_epoch(&self) -> bool {
        let epoch = self.epoch.get();
        if self
            .epoch_budget
            .borrow()
            .as_ref()
            .is_some_and(|(source, _)| *source == epoch)
        {
            return true;
        }
        let (text, fixed) = self.epoch_cost;
        if !budget::can_reserve_batch(text, fixed) {
            return false;
        }
        let Some(reservation) = budget::reserve_batch(text, fixed) else {
            return false;
        };
        *self.epoch_budget.borrow_mut() = Some((epoch, Arc::new(reservation)));
        true
    }
    fn cache_flight(
        &self,
        epoch: u64,
        native: Option<NativeEnvelope>,
        planned: &EventResult,
    ) -> Result<()> {
        let reservation = self
            .epoch_budget
            .borrow()
            .as_ref()
            .filter(|(source, _)| *source == epoch)
            .map(|(_, token)| token.clone());
        if let Some(window) = self.recovery.borrow().as_ref() {
            window.cache_flight(
                epoch,
                native,
                planned,
                reservation.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            )?;
        }
        Ok(())
    }
    fn flight_phase(&self, epoch: u64, sequence: u64, phase: Outcome) -> Result<()> {
        if let Some(window) = self.recovery.borrow().as_ref() {
            window.flight_phase(epoch, sequence, phase)?;
        }
        Ok(())
    }
    pub fn start_platform(self: &Shared) -> Result<()> {
        self.check()?;
        super::watchdog::reap();
        super::recovery::reap();
        if self
            .watchdog
            .borrow()
            .as_ref()
            .is_some_and(Watchdog::healthy)
            && self.recovery.borrow().is_some()
        {
            return Ok(());
        }
        self.stop_platform();
        let window = Rc::new(RecoveryWindow::new(Rc::downgrade(self), self.instance)?);
        let monitor = Watchdog::start().map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        window.bind_completion(monitor.completion())?;
        window.bind_monitor(monitor.signals())?;
        monitor.set_window(window.handle());
        *self.recovery.borrow_mut() = Some(window);
        *self.watchdog.borrow_mut() = Some(monitor);
        Ok(())
    }
    #[cfg(not(test))]
    pub(super) fn start_native_runtime(&self) {
        let runtime = native_runtime::Runtime::start(self).ok();
        self.native_runtime.replace(runtime);
    }

    #[cfg(test)]
    pub(super) fn start_native_runtime(&self) {}

    pub(super) fn poll_native_runtime(self: &Shared) {
        self.poll_native_translation();
        let translation_busy = self.native_translation_busy();
        let settings = self.native_runtime.borrow_mut().as_mut().map(|runtime| {
            runtime.tick(self, translation_busy);
            (
                runtime.candidate_presentation(),
                runtime.translation_shortcuts(),
            )
        });
        if let Some((presentation, shortcuts)) = settings {
            self.set_candidate_presentation(presentation);
            self.update_native_shortcuts(shortcuts);
        }
    }

    pub(super) fn set_candidate_presentation(&self, presentation: CandidatePresentation) {
        if self.candidate_presentation.replace(presentation) != presentation {
            let view = self
                .ui
                .borrow()
                .as_ref()
                .map(CandidateUi::presentation_target);
            if let Some(view) = view {
                view(presentation);
            }
        }
    }

    pub(super) fn update_native_shortcuts(
        &self,
        settings: cloudleaf_settings::TranslationShortcuts,
    ) {
        if self
            .native_shortcuts
            .borrow()
            .as_ref()
            .is_none_or(|current| current.requested() == settings)
        {
            return;
        }
        let current = self.native_shortcuts.borrow_mut().take();
        if let Some(mut keys) = current {
            let manager = self.manager.borrow().clone();
            let client = self.client.get();
            keys.apply(client, settings);
            if self.manager.borrow().as_ref() == manager.as_ref()
                && self.client.get() == client
                && self.native_shortcuts.borrow().is_none()
            {
                self.native_shortcuts.replace(Some(keys));
            }
        }
    }

    pub(super) fn native_shortcut_notice(&self) -> Option<&'static str> {
        self.native_shortcuts
            .borrow()
            .as_ref()
            .filter(|keys| keys.rejected())
            .map(|_| "部分翻译快捷键未能注册，请检查冲突")
    }

    pub(super) fn native_resource_notice(&self) -> &'static str {
        self.native_runtime.borrow().as_ref().map_or(
            "资源状态不可用，使用当前快照",
            native_runtime::Runtime::resource_status,
        )
    }

    pub fn stop_platform(&self) {
        self.cancel_native_translation();
        let shortcuts = self.native_shortcuts.borrow_mut().take();
        drop(shortcuts);
        self.native_runtime.borrow_mut().take();
        self.candidate_presentation
            .set(CandidatePresentation::default());
        if !self.owned.borrow().is_empty() || self.pending_write.borrow().is_some() {
            self.isolate_owned("服务停止，尚未确认的输入保留在模块恢复材料中");
            if self.offer_recovery("服务停止，尚未确认的输入保留在模块恢复材料中")
            {
                self.owned.borrow_mut().clear();
                self.pending_write.borrow_mut().take();
                self.epoch_budget.borrow_mut().take();
            }
        }
        let monitor = self.watchdog.borrow_mut().take();
        let window = self.recovery.borrow_mut().take();
        if let Some(monitor) = monitor {
            let completed = monitor.completion();
            monitor.stop();
            if let Some(window) = window {
                super::recovery::retire(window, completed);
            }
            drop(monitor);
        } else if let Some(window) = window {
            super::recovery::retire(
                window,
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            );
        }
    }
    fn offer_recovery(&self, reason: &str) -> bool {
        let events = self.owned.borrow().snapshot();
        let pending = self.pending_write.borrow();
        if events.is_empty() && pending.is_none() {
            return true;
        }
        let epoch = events
            .first()
            .map(|event| event.native.epoch)
            .or_else(|| pending.as_ref().map(|pending| pending.epoch))
            .unwrap();
        let mut material = super::ownership::recovery_material(reason, &events);
        if let Some(pending) = pending.as_ref() {
            material.push_str(&format!(
                "\r\n同步平台操作={} instance={} epoch={} state={:?}（{}）\r\n",
                pending.action,
                self.instance,
                pending.epoch,
                pending.outcome,
                if pending.native.is_some() {
                    "真实原生同步路径"
                } else {
                    "不是原生按键信封"
                }
            ));
            if let Some(native) = &pending.native {
                material.push_str(&format!("真实原生信封 instance={} epoch={} sequence={} repeat={} 原始键={:?} VK={} LPARAM={:X} layout={:X} modifiers={:X}\r\n",native.instance,native.epoch,native.sequence,native.repeat,native.key,native.wparam,native.lparam,native.layout,native.modifiers));
            }
            if matches!(pending.outcome, Outcome::Started | Outcome::NotApplied) {
                material.push_str(&format!(
                    "计划文本（未确认应用）：{}\r\n",
                    pending
                        .planned
                        .commit
                        .as_ref()
                        .map_or(pending.planned.frame.preedit.as_str(), |commit| commit
                            .text
                            .as_str())
                ));
            } else {
                material.push_str("结果未知，可能已经写入；禁止自动重试。\r\n");
                material.push_str(&format!(
                    "计划目标（可能已写入，不是可重试的未应用文本）：{}\r\n",
                    pending
                        .planned
                        .commit
                        .as_ref()
                        .map_or(pending.planned.frame.preedit.as_str(), |commit| commit
                            .text
                            .as_str())
                ));
            }
        }
        drop(pending);
        let reservation = self
            .epoch_budget
            .borrow()
            .as_ref()
            .filter(|(source, _)| *source == epoch)
            .map(|(_, reservation)| reservation.clone());
        let window = self.recovery.borrow().clone();
        let transferred = reservation.is_some_and(|reservation| {
            window.is_some_and(|window| window.offer_reserved(epoch, material, reservation))
        });
        if !transferred {
            self.quarantined.set(true);
        }
        transferred
    }
    fn isolate_owned(&self, reason: &str) {
        self.unknown_text.set(true);
        self.native_callback
            .set(self.native_callback.get().saturating_add(1));
        self.native_scheduled.set(false);
        if !self.owned.borrow().is_empty() {
            self.owned.borrow_mut().isolate();
        } else {
            self.owned.borrow_mut().clear();
        }
        self.queue
            .borrow_mut()
            .retain(|operation| !matches!(operation, Operation::Owned(_)));
        self.quarantined.set(true);
        if let Some(pending) = self.pending_write.borrow_mut().as_mut() {
            pending.outcome = if matches!(pending.outcome, Outcome::Writing | Outcome::Unknown) {
                Outcome::Unknown
            } else {
                Outcome::NotApplied
            };
        }
        self.scope_proof.set(None);
        self.offer_recovery(reason);
    }
    pub fn watchdog_notice(self: &Shared) -> Result<()> {
        self.check()?;
        let detection = self.watchdog.borrow().as_ref().map(Watchdog::detection);
        if detection.is_some_and(|state| state != Detection::Healthy) {
            if detection == Some(Detection::Unknown) {
                self.unknown_text.set(true);
            }
            self.isolate_owned("独立监测已检测超时或监测故障；宿主恢复须由 STA 完成");
        }
        Ok(())
    }
    pub fn discard_recovery(self: &Shared) -> Result<()> {
        self.check()?;
        if let Some((epoch, _)) = self.epoch_budget.borrow().as_ref()
            && let Some(window) = self.recovery.borrow().as_ref()
        {
            window.discard_epoch(*epoch)?;
        }
        self.owned.borrow_mut().clear();
        self.pending_write.borrow_mut().take();
        self.epoch_budget.borrow_mut().take();
        self.unknown_text.set(true);
        let context = self.context.borrow().clone();
        self.invalidate()?;
        self.focus(context)
    }
    fn scope_current(&self) -> bool {
        self.scope_proof
            .get()
            .is_some_and(|proof| proof.elapsed() < Duration::from_millis(100))
    }
    pub fn native_probe(&self, key: Option<Key>) -> Result<bool> {
        self.check()?;
        if self.quarantined.get() {
            return Ok(key == Some(Key::Escape));
        }
        if !self.owned.borrow().is_empty() {
            return Ok(true);
        }
        let Some(key) = key else {
            return Ok(false);
        };
        if self
            .watchdog
            .borrow()
            .as_ref()
            .is_some_and(Watchdog::healthy)
            && self.scope_current()
        {
            return Ok(self.owned.borrow().len() < QUEUE_LIMIT
                && matches!(
                    self.projection.borrow().key_disposition(key),
                    KeyDisposition::Handle
                ));
        }
        self.disposition(key)
    }
    pub fn native_key(
        self: &Shared,
        w: windows::Win32::Foundation::WPARAM,
        l: windows::Win32::Foundation::LPARAM,
    ) -> Result<bool> {
        self.check()?;
        self.watchdog_notice()?;
        let key = super::keys::normalize(w, l);
        if self.quarantined.get() {
            if key == Some(Key::Escape) {
                self.discard_recovery()?;
                return Ok(true);
            }
            return Ok(false);
        }
        if self.owned.borrow().front().is_some_and(|event| {
            event.native.epoch != self.epoch.get()
                || !matches!(
                    event.outcome,
                    Outcome::Queued | Outcome::Started | Outcome::Writing
                )
        }) {
            self.isolate_owned("旧会话材料尚未交付恢复窗口，新事件未被接管");
            return Ok(false);
        }
        let owns = key.is_some_and(|key| {
            matches!(
                self.projection.borrow().key_disposition(key),
                KeyDisposition::Handle
            )
        });
        if !owns {
            self.native_barrier()?;
            // 原生命令可能改变选区/旧range。先结束自己的组合，绝不擦除宿主新增字符。
            if self.composition.borrow().is_some() {
                let context = self.context.borrow().clone();
                self.unknown_text.set(true);
                self.invalidate()?;
                self.focus(context)?;
            }
            return Ok(false);
        }
        if self
            .recovery
            .borrow()
            .as_ref()
            .is_some_and(|window| !window.can_offer())
        {
            self.isolate_owned("恢复材料达到容量上限，新事件未被接管");
            return Ok(false);
        }
        if !self
            .watchdog
            .borrow()
            .as_ref()
            .is_some_and(Watchdog::healthy)
        {
            return Ok(false);
        }
        if self.owned.borrow().len() >= QUEUE_LIMIT || self.queue.borrow().len() >= QUEUE_LIMIT {
            self.isolate_owned("接管队列已满，新原生事件未被接管");
            return Ok(false);
        }
        if !self.scope_current() {
            self.native_barrier()?;
            let native = NativeEnvelope::capture(
                self.instance,
                self.epoch.get(),
                self.native_sequence.get(),
                key.unwrap(),
                w,
                l,
            );
            let handled = self.key_action(key.unwrap(), Operation::NativeKey(native))?;
            return Ok(handled);
        }
        let sequence = self.native_sequence.get();
        let next = sequence
            .checked_add(1)
            .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?;
        let native = NativeEnvelope::capture(
            self.instance,
            self.epoch.get(),
            sequence,
            key.unwrap(),
            w,
            l,
        );
        if !self.owned.borrow().can_accept(&native) {
            self.isolate_owned("原生信封未通过入队验证，新事件未被接管");
            return Ok(false);
        }
        if !self.reserve_epoch() {
            self.isolate_owned("模块共享恢复预算已满，新事件未被接管；原材料保持完整");
            return Ok(false);
        }
        // 此处是实际 OnKeyDown 的 ownership 决策；之后才修改投影引擎。
        self.native_sequence.set(next);
        let planned = self
            .projection
            .borrow_mut()
            .handle(InputEvent::Key(native.key));
        if let Some(commit) = &planned.commit {
            self.projection
                .borrow_mut()
                .handle(InputEvent::CommitSucceeded { id: commit.id });
        }
        let event = OwnedEvent {
            native,
            planned,
            outcome: Outcome::Queued,
            admitted: Instant::now(),
        };
        self.cache_flight(
            event.native.epoch,
            Some(event.native.clone()),
            &event.planned,
        )?;
        self.owned
            .borrow_mut()
            .push(event)
            .map_err(|_| Error::from_hresult(E_FAIL))?;
        self.queue
            .borrow_mut()
            .push_back(Operation::Owned(sequence));
        if let Err(_error) = self.schedule_native() {
            self.isolate_owned("异步编辑会话申请失败，已接管输入保留供恢复");
        }
        Ok(true)
    }
    fn native_barrier(self: &Shared) -> Result<()> {
        if self.owned.borrow().is_empty() {
            return Ok(());
        }
        let context = self
            .context
            .borrow()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let called = Rc::new(Cell::new(false));
        let edit: ITfEditSession = NativeDrain {
            host: self.clone(),
            context: context.clone(),
            epoch: self.epoch.get(),
            callback: self.native_callback.get(),
            called: called.clone(),
        }
        .into();
        // 安全：同步锁优先于 TSF 已排异步锁，因此显式按 FIFO 排空全部先前所有权。
        let result = unsafe {
            context.RequestEditSession(self.client.get(), &edit, TF_ES_READWRITE | TF_ES_SYNC)
        }
        .and_then(|hr| hr.ok());
        called.set(true);
        if result.is_err() || !self.owned.borrow().is_empty() {
            self.isolate_owned("原生命令 barrier 未完成，旧输入隔离保全；原命令不被文本化");
        }
        Ok(())
    }
    fn schedule_native(self: &Shared) -> Result<()> {
        if self.native_scheduled.replace(true) {
            return Ok(());
        }
        let context = self
            .context
            .borrow()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let event = self
            .owned
            .borrow()
            .snapshot()
            .first()
            .cloned()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let monitor = self.watchdog.borrow();
        if !monitor.as_ref().is_some_and(|monitor| {
            monitor.begin(
                event.native.sequence,
                Duration::from_millis(500).saturating_sub(event.admitted.elapsed()),
            )
        }) {
            self.native_scheduled.set(false);
            return Err(Error::from_hresult(E_FAIL));
        }
        drop(monitor);
        let edit: ITfEditSession = NativeDrain {
            host: self.clone(),
            context: context.clone(),
            epoch: self.epoch.get(),
            callback: self.native_callback.get(),
            called: Rc::new(Cell::new(false)),
        }
        .into();
        // 安全：原始消息已取得 ownership，回调拥有 Host，所有文字仅留在 STA 的有界 ledger。
        unsafe {
            context
                .RequestEditSession(
                    self.client.get(),
                    &edit,
                    TF_ES_READWRITE | TF_ES_ASYNCDONTCARE,
                )
                .and_then(|hr| hr.ok())
        }
    }
    pub fn disposition(&self, key: Key) -> Result<bool> {
        self.check()?;
        if self.context.borrow().is_none() {
            return Ok(false);
        }
        if self.quarantined.get() || self.layout_expired() {
            return Ok(key == Key::Escape);
        }
        if self.scheduled.get() || !self.queue.borrow().is_empty() {
            return Ok(false);
        }
        Ok(matches!(
            self.engine
                .try_borrow()
                .map_err(|_| Error::from_hresult(E_UNEXPECTED))?
                .key_disposition(key),
            KeyDisposition::Handle
        ))
    }
    pub fn focus(self: &Shared, context: Option<ITfContext>) -> Result<()> {
        self.check()?;
        if *self.context.borrow() == context {
            return Ok(());
        }
        let previous_epoch = self.epoch.get();
        self.invalidate()?;
        let epoch = previous_epoch
            .checked_add(1)
            .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?;
        if self.epoch.get() != epoch {
            return Err(Error::from_hresult(windows::Win32::Foundation::E_ABORT));
        }
        *self.context.borrow_mut() = context.clone();
        if let Some(context) = context {
            let observer: ITfTextLayoutSink = LayoutObserver {
                host: Rc::downgrade(self),
                epoch: self.epoch.get(),
                _lease: super::service::Lease::new(),
            }
            .into();
            // 安全：订阅当前 apartment 的 context，弱引用不会形成 COM 循环。
            let subscribed = unsafe {
                context
                    .cast::<ITfSource>()
                    .and_then(|source| source.AdviseSink(&ITfTextLayoutSink::IID, &observer))
            };
            let cookie = match subscribed {
                Ok(cookie) => cookie,
                Err(error) => {
                    if self.epoch.get() == epoch {
                        self.context.borrow_mut().take();
                    }
                    return Err(error);
                }
            };
            if self.epoch.get() != epoch {
                // 安全：订阅期间重入切换焦点，只撤销本次旧 context 的 cookie。
                unsafe {
                    let _ = context
                        .cast::<ITfSource>()
                        .and_then(|source| source.UnadviseSink(cookie));
                }
                return Err(Error::from_hresult(windows::Win32::Foundation::E_ABORT));
            }
            self.layout_cookie.set(Some(cookie));
            let observer: ITfTextEditSink = TextObserver {
                host: Rc::downgrade(self),
                epoch,
                _lease: super::service::Lease::new(),
            }
            .into();
            // 安全：同 context 的文本/选区/属性编辑通知仅在所属 STA 内接收。
            let text_cookie = unsafe {
                context
                    .cast::<ITfSource>()?
                    .AdviseSink(&ITfTextEditSink::IID, &observer)
            };
            match text_cookie {
                Ok(cookie) if self.epoch.get() == epoch => self.text_cookie.set(Some(cookie)),
                Ok(cookie) => {
                    unsafe {
                        let _ = context
                            .cast::<ITfSource>()
                            .and_then(|source| source.UnadviseSink(cookie));
                    }
                    return Err(Error::from_hresult(E_FAIL));
                }
                Err(error) => {
                    self.invalidate()?;
                    return Err(error);
                }
            }
            self.engine.borrow_mut().handle(InputEvent::Activate);
            self.projection.borrow_mut().handle(InputEvent::Activate);
        }
        Ok(())
    }
    pub fn invalidate(self: &Shared) -> Result<()> {
        self.invalidate_mode(true)
    }
    fn invalidate_mode(self: &Shared, synchronous_cleanup: bool) -> Result<()> {
        self.check()?;
        self.cancel_native_translation();
        if let Some(runtime) = self.native_runtime.borrow().as_ref() {
            runtime.invalidate_learning();
        }
        self.epoch.set(
            self.epoch
                .get()
                .checked_add(1)
                .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?,
        );
        self.queue.borrow_mut().clear();
        self.scheduled.set(false);
        self.pending_layout.borrow_mut().take();
        self.engine.borrow_mut().handle(InputEvent::FocusLost);
        self.projection.borrow_mut().handle(InputEvent::FocusLost);
        self.scope_proof.set(None);
        self.native_scheduled.set(false);
        self.native_callback.set(
            self.native_callback
                .get()
                .checked_add(1)
                .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?,
        );
        if !self.owned.borrow().is_empty() {
            self.owned.borrow_mut().isolate();
        } else {
            self.owned.borrow_mut().clear();
            if self.pending_write.borrow().is_none() {
                self.epoch_budget.borrow_mut().take();
            }
        }
        if let Some(pending) = self.pending_write.borrow_mut().as_mut() {
            pending.outcome = if matches!(pending.outcome, Outcome::Writing | Outcome::Unknown) {
                Outcome::Unknown
            } else {
                Outcome::NotApplied
            };
        }
        if let Some(sequence) = self.active_owned.take()
            && let Some(monitor) = self.watchdog.borrow().as_ref()
        {
            monitor.cancel(sequence);
        }
        if (!self.owned.borrow().is_empty() || self.pending_write.borrow().is_some())
            && self.offer_recovery("焦点或生命周期改变，未完成输入未自动移交其他文档")
        {
            // 材料已由独立窗口取得所有权；没有窗口或容量失败时保留 ledger 并拒绝新接管。
            self.owned.borrow_mut().clear();
            self.pending_write.borrow_mut().take();
            self.epoch_budget.borrow_mut().take();
        }
        let erase = !self.unknown_text.replace(false);
        self.quarantined.set(false);
        let ui = self.ui.borrow_mut().take();
        let composition = self.composition.borrow_mut().take();
        let context = self.context.borrow_mut().take();
        let cookie = self.layout_cookie.take();
        let text_cookie = self.text_cookie.take();
        let client = self.client.get();
        self.retry_layout.set(false);
        // 所有旧资源先一次性脱离 Host；清理外调即使重入，也不会取走新 epoch 的资源。
        if let Some(mut ui) = ui {
            ui.close();
        }
        let mut failure = None;
        if let (Some(context), Some(cookie)) = (&context, text_cookie) {
            // 安全：文本 sink 与布局 sink 独立撤销，任何失败不跳过其他旧资源。
            unsafe {
                if let Err(error) = context
                    .cast::<ITfSource>()
                    .and_then(|source| source.UnadviseSink(cookie))
                {
                    failure = Some(error);
                }
            }
        }
        if let (Some(context), Some(cookie)) = (&context, cookie) {
            // 安全：先使 epoch 失效再撤销旧 context 的布局 sink。
            unsafe {
                if let Err(error) = context
                    .cast::<ITfSource>()
                    .and_then(|source| source.UnadviseSink(cookie))
                {
                    failure = Some(error);
                }
            }
        }
        if let (Some(composition), Some(context)) = (composition, context) {
            let executed = Rc::new(Cell::new(false));
            let cleanup: ITfEditSession = Cleanup {
                context: Some(context.clone()),
                composition: composition.clone(),
                erase,
                clear_attribute: erase && self.display_attribute_atom.get().is_some(),
                called: executed.clone(),
                deadline: None,
                _lease: super::service::Lease::new(),
            }
            .into();
            // 安全：清理只持有旧组合，独立于新会话队列；迟到回调不能写新文档。
            unsafe {
                let sync = if synchronous_cleanup {
                    context
                        .RequestEditSession(client, &cleanup, TF_ES_READWRITE | TF_ES_SYNC)
                        .and_then(|hr| hr.ok())
                } else {
                    Err(Error::from_hresult(TS_E_SYNCHRONOUS))
                };
                let ran = executed.replace(true);
                let result = if ran {
                    sync
                } else {
                    let safe: ITfEditSession = Cleanup {
                        context: None,
                        composition,
                        erase: false,
                        clear_attribute: false,
                        called: Rc::new(Cell::new(false)),
                        deadline: Some(Instant::now() + Duration::from_millis(500)),
                        _lease: super::service::Lease::new(),
                    }
                    .into();
                    context
                        .RequestEditSession(client, &safe, TF_ES_READWRITE | TF_ES_ASYNCDONTCARE)
                        .and_then(|hr| hr.ok())
                };
                if failure.is_none() {
                    failure = result.err();
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
    #[cfg(test)]
    pub fn key(self: &Shared, key: Key) -> Result<bool> {
        self.key_action(key, Operation::Key(key))
    }
    fn key_action(self: &Shared, key: Key, action: Operation) -> Result<bool> {
        if self.layout_expired() {
            self.quarantined.set(true);
        }
        if !self.disposition(key)? {
            return Ok(false);
        }
        if key == Key::Escape && self.quarantined.get() {
            self.invalidate()?;
            return Ok(true);
        }
        if self.queue.borrow().len() >= QUEUE_LIMIT {
            self.quarantined.set(true);
            return Err(Error::from_hresult(E_FAIL));
        }
        let Some(context) = self.context.borrow().clone() else {
            return Ok(false);
        };
        let executed = Rc::new(Cell::new(false));
        let called = Rc::new(Cell::new(false));
        let epoch = self.epoch.get();
        let edit: ITfEditSession = KeyEdit {
            host: self.clone(),
            context: context.clone(),
            epoch,
            action,
            executed: executed.clone(),
            called: called.clone(),
        }
        .into();
        self.scheduled.set(true);
        // 安全：按键只允许同步写锁；回调运行之前不改核心或队列，拒锁原生键透传。
        let requested = unsafe {
            context.RequestEditSession(self.client.get(), &edit, TF_ES_READWRITE | TF_ES_SYNC)
        };
        // 同步申请返回后封闭回调，即使违约宿主保留对象也不能迟到处理已透传原生键。
        called.set(true);
        if epoch == self.epoch.get() {
            self.scheduled.set(false);
        }
        if executed.get() {
            if !matches!(requested, Ok(hr) if hr.is_ok()) {
                self.quarantined.set(true);
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub(super) fn capture_literal(&self, frame: &InputFrame) -> Option<LiteralAction> {
        let engine = self.engine.borrow();
        if self.quarantined.get()
            || !LiteralAction::available(frame)
            || frame.revision != engine.revision()
            || engine.key_disposition(Key::Enter) != KeyDisposition::Handle
        {
            return None;
        }
        Some(LiteralAction {
            session: self.instance,
            epoch: self.epoch.get(),
            revision: frame.revision,
            lexicon: engine.search_snapshot_version().map(str::to_owned),
        })
    }

    fn prepare_literal(&self, action: &LiteralAction) -> Result<(EventResult, EventResult)> {
        use windows::Win32::Foundation::E_INVALIDARG;
        self.check()?;
        if self.quarantined.get()
            || action.session != self.instance
            || action.epoch != self.epoch.get()
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let mut actual = self.engine.borrow_mut();
        let mut projected = self.projection.borrow_mut();
        let first = actual.frame();
        let mut second = projected.frame();
        let projected_revision = second.revision;
        second.revision = first.revision;
        if !LiteralAction::available(&first)
            || action.revision != first.revision
            || actual.search_snapshot_version() != action.lexicon.as_deref()
            || projected.search_snapshot_version() != action.lexicon.as_deref()
            || first != second
            || actual.key_disposition(Key::Enter) != KeyDisposition::Handle
            || projected.key_disposition(Key::Enter) != KeyDisposition::Handle
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let result = actual.confirm_literal(action.revision, "");
        let projection = projected.confirm_literal(projected_revision, "");
        if !same_semantics(&result, &projection) {
            self.quarantined.set(true);
            return Err(Error::from_hresult(E_FAIL));
        }
        if result.commit.is_none() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        Ok((result, projection))
    }

    pub(super) fn select_literal(
        self: &Shared,
        context: &ITfContext,
        action: LiteralAction,
    ) -> Result<()> {
        self.check()?;
        if self.context.borrow().as_ref() != Some(context) || action.epoch != self.epoch.get() {
            return Err(Error::from_hresult(E_FAIL));
        }
        self.native_barrier()?;
        if self.context.borrow().as_ref() != Some(context)
            || action.epoch != self.epoch.get()
            || self.quarantined.get()
            || self.scheduled.get()
            || !self.queue.borrow().is_empty()
        {
            return Err(Error::from_hresult(E_FAIL));
        }
        self.sync_operation(Operation::Literal(action))
    }

    pub fn select(self: &Shared, revision: u64, id: String) -> Result<()> {
        self.check()?;
        self.native_barrier()?;
        if self.quarantined.get() || self.scheduled.get() || !self.queue.borrow().is_empty() {
            return Err(Error::from_hresult(E_FAIL));
        }
        self.sync_operation(Operation::Select(revision, id))
    }
    pub fn cancel(self: &Shared) -> Result<()> {
        self.check()?;
        self.native_barrier()?;
        if self.quarantined.get() {
            return self.invalidate();
        }
        if self.queue.borrow().len() >= QUEUE_LIMIT {
            return Err(Error::from_hresult(E_FAIL));
        }
        if self.scheduled.get() && self.pending_layout.borrow().is_none() {
            self.queue.borrow_mut().push_back(Operation::Cancel);
            Ok(())
        } else {
            self.sync_operation(Operation::Cancel)
        }
    }
    fn sync_operation(self: &Shared, action: Operation) -> Result<()> {
        let context = self
            .context
            .borrow()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let epoch = self.epoch.get();
        let executed = Rc::new(Cell::new(false));
        let called = Rc::new(Cell::new(false));
        let edit: ITfEditSession = KeyEdit {
            host: self.clone(),
            epoch,
            context: context.clone(),
            action,
            executed: executed.clone(),
            called: called.clone(),
        }
        .into();
        self.scheduled.set(true);
        // 安全：候选和独立取消不允许延迟写；未授锁不会改变核心。
        let result = unsafe {
            context.RequestEditSession(self.client.get(), &edit, TF_ES_READWRITE | TF_ES_SYNC)
        }
        .and_then(|hr| hr.ok());
        called.set(true);
        if epoch == self.epoch.get() {
            self.scheduled.set(false);
        }
        result?;
        if executed.get() {
            Ok(())
        } else {
            Err(Error::from_hresult(E_FAIL))
        }
    }
    fn layout_expired(&self) -> bool {
        self.pending_layout
            .borrow()
            .as_ref()
            .is_some_and(|(_, start)| start.elapsed() > Duration::from_millis(500))
    }
    fn schedule(self: &Shared) -> Result<()> {
        if self.scheduled.replace(true) {
            return Ok(());
        }
        let Some(context) = self.context.borrow().clone() else {
            self.scheduled.set(false);
            return Ok(());
        };
        let edit: ITfEditSession = Edit {
            host: self.clone(),
            epoch: self.epoch.get(),
            context: context.clone(),
            operation: self.next_operation.get(),
        }
        .into();
        let operation = self.next_operation.get();
        self.next_operation.set(
            operation
                .checked_add(1)
                .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?,
        );
        *self.pending_layout.borrow_mut() = Some((operation, Instant::now()));
        // 安全：接口属于本 apartment，回调对象拥有全部状态，TSF 管理引用和写锁。
        let result = unsafe {
            context.RequestEditSession(
                self.client.get(),
                &edit,
                TF_ES_READWRITE | TF_ES_ASYNCDONTCARE,
            )
        };
        match result {
            Ok(hr) if hr.is_ok() => Ok(()),
            Ok(hr) => {
                self.scheduled.set(false);
                self.pending_layout.borrow_mut().take();
                self.quarantined.set(true);
                Err(Error::from_hresult(hr))
            }
            Err(e) => {
                self.scheduled.set(false);
                self.pending_layout.borrow_mut().take();
                self.quarantined.set(true);
                Err(e)
            }
        }
    }
    fn run(self: &Shared, context: &ITfContext, ec: u32, epoch: u64) -> Result<()> {
        self.check()?;
        if epoch != self.epoch.get() || self.context.borrow().as_ref() != Some(context) {
            return Ok(());
        }
        loop {
            if self.quarantined.get() || epoch != self.epoch.get() {
                break;
            }
            if matches!(self.queue.borrow().front(), Some(Operation::Owned(_)))
                && !self.draining_native.get()
            {
                break;
            }
            let Some(op) = self.queue.borrow_mut().pop_front() else {
                break;
            };
            let projected_action = match &op {
                #[cfg(test)]
                Operation::Key(key) => Some(InputEvent::Key(*key)),
                Operation::NativeKey(native) => Some(InputEvent::Key(native.key)),
                Operation::Cancel => Some(InputEvent::Key(Key::Escape)),
                _ => None,
            };
            let projected_selection = match &op {
                Operation::Select(revision, id) => Some((*revision, id.clone())),
                _ => None,
            };
            let owned_operation = matches!(op, Operation::Owned(_));
            let mut projected_literal = None;
            let synchronous_native = match &op {
                Operation::NativeKey(native) => Some(native.clone()),
                _ => None,
            };
            let result = match op {
                Operation::Owned(sequence) => {
                    if !scope_allows_input(context, ec)? {
                        self.isolate_owned("执行前输入scope失效，暂停并保留队首事件");
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    if epoch != self.epoch.get() || self.context.borrow().as_ref() != Some(context)
                    {
                        return Ok(());
                    }
                    let record = self.owned.borrow_mut().start(sequence)?;
                    self.flight_phase(epoch, sequence, Outcome::Started)?;
                    if record.native.instance != self.instance || record.native.epoch != epoch {
                        self.isolate_owned("所有权身份不匹配，拒绝旧会话写入");
                        return Err(Error::from_hresult(E_UNEXPECTED));
                    }
                    let started = self
                        .watchdog
                        .borrow()
                        .as_ref()
                        .is_some_and(|monitor| monitor.start_operation(sequence));
                    if !started {
                        self.isolate_owned("队首编辑事务已超时或失效");
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    self.active_owned.set(Some(sequence));
                    let result = self
                        .engine
                        .borrow_mut()
                        .handle(InputEvent::Key(record.native.key));
                    if !result.handled || !same_semantics(&result, &record.planned) {
                        self.isolate_owned("执行引擎与投影不一致，已接管原事件未被静默丢弃");
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    result
                }
                #[cfg(test)]
                Operation::Key(k) => self.engine.borrow_mut().handle(InputEvent::Key(k)),
                Operation::NativeKey(native) => {
                    self.engine.borrow_mut().handle(InputEvent::Key(native.key))
                }
                Operation::Select(r, id) => self.engine.borrow_mut().select_candidate(r, &id),
                Operation::Literal(action) => {
                    let (result, projection) = self.prepare_literal(&action)?;
                    projected_literal = Some(projection);
                    result
                }
                Operation::Cancel => self
                    .engine
                    .borrow_mut()
                    .handle(InputEvent::Key(Key::Escape)),
                Operation::Refresh => {
                    let frame = self.engine.borrow().frame();
                    self.update_ui(context, ec, frame)?;
                    continue;
                }
            };
            if result.error.is_some() {
                return Err(Error::from_hresult(
                    windows::Win32::Foundation::E_INVALIDARG,
                ));
            }
            if !owned_operation {
                let is_literal = projected_literal.is_some();
                let projected = if let Some(literal) = projected_literal {
                    Some(literal)
                } else if let Some(event) = projected_action {
                    Some(self.projection.borrow_mut().handle(event))
                } else {
                    projected_selection.as_ref().map(|(_, id)| {
                        let revision = self.projection.borrow().frame().revision;
                        self.projection.borrow_mut().select_candidate(revision, id)
                    })
                };
                // 投影只模拟未来接管语义，不发布帧、不学习、不确认宿主写入。
                if let Some(projected) = projected {
                    // 旧隔离可令两个命名空间计数不同，但任何语义差异仍须在写入前隔离。
                    if !same_semantics(&result, &projected) {
                        self.isolate_owned("同步事务投影语义不一致，禁止写入目标文档");
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    if let Some(commit) = projected.commit {
                        self.projection
                            .borrow_mut()
                            .handle(InputEvent::CommitSucceeded { id: commit.id });
                    }
                }
                self.cache_flight(epoch, synchronous_native.clone(), &result)?;
                *self.pending_write.borrow_mut() = Some(PendingWrite {
                    epoch,
                    action: if is_literal {
                        "显式原文"
                    } else if projected_selection.is_some() {
                        "候选 Finalize"
                    } else if matches!(projected_action, Some(InputEvent::Key(Key::Escape))) {
                        "同步取消/删除"
                    } else {
                        "同步按键"
                    },
                    planned: result.clone(),
                    outcome: Outcome::Started,
                    native: synchronous_native,
                });
            }
            let outcome = self.render(context, ec, &result);
            // 外部 COM 可重入焦点通知；旧事务不能确认新会话或继续消费新队列。
            if epoch != self.epoch.get() {
                return Ok(());
            }
            if !owned_operation {
                if let Err((classification, _)) = &outcome {
                    if let Some(pending) = self.pending_write.borrow_mut().as_mut() {
                        pending.outcome = if *classification == CommitOutcome::NotApplied {
                            Outcome::NotApplied
                        } else {
                            Outcome::Unknown
                        };
                    }
                    self.offer_recovery("同步平台操作失败，未完成材料保留供用户核对");
                } else {
                    let sequence = self
                        .pending_write
                        .borrow()
                        .as_ref()
                        .and_then(|pending| pending.native.as_ref())
                        .map_or(0, |native| native.sequence);
                    self.flight_phase(epoch, sequence, Outcome::Applied)?;
                    self.pending_write.borrow_mut().take();
                    if self.owned.borrow().is_empty() {
                        self.epoch_budget.borrow_mut().take();
                    }
                }
            }
            if let Some(sequence) = self.active_owned.get() {
                if outcome.is_ok()
                    && !self
                        .watchdog
                        .borrow()
                        .as_ref()
                        .is_some_and(|monitor| monitor.finish(sequence))
                {
                    self.unknown_text.set(true);
                    self.isolate_owned("独立检测已使事务失效，不能在返回后伪造 Applied");
                    return Err(Error::from_hresult(E_FAIL));
                }
                if let Err((classification, _)) = &outcome {
                    let _ = self.owned.borrow_mut().fail(
                        sequence,
                        if *classification == CommitOutcome::NotApplied {
                            Outcome::NotApplied
                        } else {
                            Outcome::Unknown
                        },
                    );
                }
            }
            if outcome.is_ok() {
                self.unknown_text.set(false);
            }
            if let Some(commit) = result.commit {
                match outcome {
                    Ok(()) => {
                        self.unknown_text.set(false);
                        let selection = self.engine.borrow().pending_selection().cloned();
                        self.engine
                            .borrow_mut()
                            .handle(InputEvent::CommitSucceeded { id: commit.id });
                        if self.native_runtime.borrow().is_some()
                            && let Some(selection) =
                                selection.filter(|chosen| chosen.commit_id == commit.id)
                            && let Ok(true) = scope_allows(context, ec, true)
                            && self.epoch.get() == epoch
                            && let Some(runtime) = self.native_runtime.borrow().as_ref()
                        {
                            runtime.record_selection(&selection);
                        }
                    }
                    Err((CommitOutcome::NotApplied, e)) => {
                        self.engine
                            .borrow_mut()
                            .handle(InputEvent::CommitFailed { id: commit.id });
                        self.quarantined.set(true);
                        return Err(e);
                    }
                    Err((_, e)) => {
                        self.unknown_text.set(true);
                        self.quarantined.set(true);
                        return Err(e);
                    }
                }
            } else if let Err((_, e)) = outcome {
                self.quarantined.set(true);
                if self.active_owned.get().is_some() {
                    self.isolate_owned("已接管事件写入失败，恢复材料保留");
                }
                return Err(e);
            }
            if let Some(sequence) = self.active_owned.take() {
                self.owned.borrow_mut().applied(sequence)?;
                self.flight_phase(epoch, sequence, Outcome::Applied)?;
                let next = self.owned.borrow().front().cloned();
                if next.is_none() {
                    self.epoch_budget.borrow_mut().take();
                }
                if let Some(next) = next
                    && !self.watchdog.borrow().as_ref().is_some_and(|monitor| {
                        monitor.begin(
                            next.native.sequence,
                            Duration::from_millis(500).saturating_sub(next.admitted.elapsed()),
                        )
                    })
                {
                    self.isolate_owned("下一条所有权事件已过期或监测失效");
                    return Err(Error::from_hresult(E_FAIL));
                }
            }
            let frame = self.engine.borrow().frame();
            self.update_ui(context, ec, frame)?;
        }
        if epoch == self.epoch.get() {
            self.scheduled.set(false);
        }
        Ok(())
    }
    fn render(
        self: &Shared,
        context: &ITfContext,
        ec: u32,
        result: &EventResult,
    ) -> std::result::Result<(), (CommitOutcome, Error)> {
        self.render_with_proof(context, ec, result, || true)
    }

    fn render_with_proof(
        self: &Shared,
        context: &ITfContext,
        ec: u32,
        result: &EventResult,
        before_write: impl FnOnce() -> bool,
    ) -> std::result::Result<(), (CommitOutcome, Error)> {
        let mut before_write = Some(before_write);
        let mut attempted = false;
        let epoch = self.epoch.get();
        let current = || -> Result<()> {
            if self.epoch.get() != epoch || self.context.borrow().as_ref() != Some(context) {
                return Err(Error::from_hresult(windows::Win32::Foundation::E_ABORT));
            }
            if self.active_owned.get().is_some()
                && !self
                    .watchdog
                    .borrow()
                    .as_ref()
                    .is_some_and(Watchdog::healthy)
            {
                return Err(Error::from_hresult(E_FAIL));
            }
            Ok(())
        };
        let mut begin_write = || -> Result<()> {
            // 空文本删除与普通写入共用不确定性边界，失败后旧 range 绝不自动擦除。
            if attempted {
                return Ok(());
            }
            if before_write.take().is_none_or(|validate| !validate()) {
                return Err(Error::from_hresult(windows::Win32::Foundation::E_ABORT));
            }
            attempted = true;
            self.unknown_text.set(true);
            let synchronous_sequence = self
                .pending_write
                .borrow()
                .as_ref()
                .and_then(|pending| pending.native.as_ref())
                .map_or(0, |native| native.sequence);
            self.flight_phase(
                epoch,
                self.active_owned.get().unwrap_or(synchronous_sequence),
                Outcome::Writing,
            )?;
            if let Some(pending) = self.pending_write.borrow_mut().as_mut() {
                pending.outcome = Outcome::Writing;
            }
            if let Some(sequence) = self.active_owned.get() {
                self.owned.borrow_mut().writing(sequence)?;
                if !self
                    .watchdog
                    .borrow()
                    .as_ref()
                    .is_some_and(|monitor| monitor.writing(sequence))
                {
                    return Err(Error::from_hresult(E_FAIL));
                }
            }
            Ok(())
        };
        let mut action = || -> Result<()> {
            // 安全：写会话内操作同 apartment COM；RefCell 引用不跨 COM 外调。
            unsafe {
                let status = context.GetStatus()?;
                current()?;
                if status.dwDynamicFlags & TS_SD_READONLY != 0 {
                    return Err(Error::from_hresult(E_FAIL));
                }
                let composition = self.composition.borrow().clone();
                let range = if let Some(c) = &composition {
                    let range = c.GetRange()?;
                    current()?;
                    range
                } else {
                    let mut s = [TF_SELECTION::default()];
                    let mut n = 0;
                    let selected = context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut s, &mut n);
                    let range = s[0].range.take();
                    selected?;
                    current()?;
                    if n != 1 {
                        return Err(Error::from_hresult(E_FAIL));
                    }
                    range.ok_or_else(|| Error::from_hresult(E_FAIL))?
                };
                let text = result
                    .commit
                    .as_ref()
                    .map_or(result.frame.preedit.as_str(), |c| c.text.as_str());
                if text.is_empty() {
                    if let Some(c) = composition {
                        begin_write()?;
                        if self.display_attribute_atom.get().is_some() {
                            super::display_attribute::clear_from_range(context, ec, &range);
                        }
                        range.SetText(ec, 0, &[])?;
                        current()?;
                        // 成功删除后仍须证明结束组合成功；失败保留组合供无擦除清理。
                        self.composition.borrow_mut().take();
                        let _ending = RestoreFlag::set(&self.ending, true);
                        let ended = c.EndComposition(ec);
                        if ended.is_err()
                            && epoch == self.epoch.get()
                            && self.context.borrow().as_ref() == Some(context)
                        {
                            *self.composition.borrow_mut() = Some(c);
                        }
                        ended?;
                        current()?;
                    }
                    return Ok(());
                }
                if composition.is_none() {
                    // StartComposition也是宿主外调，保守地先跨越可能写入边界。
                    begin_write()?;
                    let sink: ITfCompositionSink = CompositionObserver {
                        host: Rc::downgrade(self),
                        epoch: self.epoch.get(),
                        _lease: super::service::Lease::new(),
                    }
                    .into();
                    let creator = context.cast::<ITfContextComposition>()?;
                    current()?;
                    let c = creator.StartComposition(ec, &range, &sink)?;
                    if let Err(error) = current() {
                        // 安全：迟到的新组合仅在旧锁内结束，不能安装到新 epoch 的 Host。
                        let _ = c.EndComposition(ec);
                        return Err(error);
                    }
                    *self.composition.borrow_mut() = Some(c);
                }
                let utf16: Vec<u16> = text.encode_utf16().collect();
                begin_write()?;
                range.SetText(ec, 0, &utf16)?;
                current()?;
                // 仅在活动组合期间写入显示属性，最终提交前清除属性以免残留在已提交正文中。
                if result.commit.is_some() {
                    if self.display_attribute_atom.get().is_some() {
                        super::display_attribute::clear_from_range(context, ec, &range);
                    }
                } else {
                    super::display_attribute::apply_to_range(
                        context,
                        ec,
                        &range,
                        self.display_attribute_atom.get(),
                    );
                }
                let caret = range.Clone()?;
                current()?;
                caret.Collapse(ec, TF_ANCHOR_START)?;
                current()?;
                let cursor = if result.commit.is_some() {
                    utf16.len()
                } else {
                    utf8_to_utf16_offset(text, result.frame.cursor)
                        .map_err(|_| Error::from_hresult(E_FAIL))?
                };
                let mut shifted = 0;
                caret.ShiftStart(ec, cursor as i32, &mut shifted, std::ptr::null())?;
                current()?;
                caret.Collapse(ec, TF_ANCHOR_START)?;
                current()?;
                if shifted != cursor as i32 {
                    return Err(Error::from_hresult(E_FAIL));
                }
                let s = TF_SELECTION {
                    range: std::mem::ManuallyDrop::new(Some(caret)),
                    style: TF_SELECTIONSTYLE {
                        ase: TF_AE_NONE,
                        fInterimChar: false.into(),
                    },
                };
                let selected = context.SetSelection(ec, std::slice::from_ref(&s));
                drop(std::mem::ManuallyDrop::into_inner(s.range));
                selected?;
                current()?;
                if result.commit.is_some() {
                    let c = self.composition.borrow_mut().take();
                    if let Some(c) = c {
                        self.ending.set(true);
                        let r = c.EndComposition(ec);
                        self.ending.set(false);
                        if r.is_err() && epoch == self.epoch.get() {
                            *self.composition.borrow_mut() = Some(c);
                        }
                        r?;
                        current()?;
                    }
                }
            }
            Ok(())
        };
        action().map_err(|e| {
            (
                if attempted {
                    CommitOutcome::Unknown
                } else {
                    CommitOutcome::NotApplied
                },
                e,
            )
        })
    }
    fn update_ui(self: &Shared, context: &ITfContext, ec: u32, frame: InputFrame) -> Result<()> {
        let epoch = self.epoch.get();
        let current = || -> Result<()> {
            if epoch != self.epoch.get() || self.context.borrow().as_ref() != Some(context) {
                return Err(Error::from_hresult(windows::Win32::Foundation::E_ABORT));
            }
            Ok(())
        };
        current()?;
        if frame.preedit.is_empty()
            || (frame.candidates.is_empty() && self.capture_literal(&frame).is_none())
        {
            let old = self.ui.borrow_mut().take();
            if let Some(mut ui) = old {
                ui.close();
            }
            return Ok(());
        }
        let mut ui = self.ui.borrow_mut().take();
        let has_manager = self.manager.borrow().is_some();
        if ui.is_none() && has_manager {
            ui = Some(CandidateUi::new(
                self.clone(),
                context.clone(),
                frame.clone(),
            )?);
            current()?;
        }
        if let Some(present) = ui.as_mut()
            && present.application_drawn()
        {
            // 应用自绘没有屏幕定位依赖；宿主尚无原生文字布局时仍更新 COM 列表。
            present.update(frame, RECT::default())?;
            current()?;
            self.retry_layout.set(false);
            *self.ui.borrow_mut() = ui;
            return Ok(());
        }
        let composition = self.composition.borrow().clone();
        let mut rect = RECT::default();
        let mut clipped = false.into();
        let mut dpi = 0;
        // 安全：布局输出引用为有效局部值，读取当前锁内自己的组合范围。
        if let Some(c) = composition {
            let layout = (|| -> Result<()> {
                unsafe {
                    let view = context.GetActiveView()?;
                    current()?;
                    let range = c.GetRange()?;
                    current()?;
                    view.GetTextExt(ec, &range, &mut rect, &mut clipped)?;
                    current()?;
                    // 不可见的组合也可能成功返回零矩形，不能把候选定位到屏幕原点。
                    if rect == RECT::default() {
                        return Err(Error::from_hresult(TS_E_NOLAYOUT));
                    }
                    // 使用文档 HWND 对应的 DPI 意识和数值，避免改变宿主线程的 DPI 上下文。
                    if let Ok(window) = view.GetWnd() {
                        current()?;
                        dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(window);
                    }
                    Ok(())
                }
            })();
            current()?;
            if let Err(error) = layout {
                if error.code() != TS_E_NOLAYOUT {
                    return Err(error);
                }
                self.retry_layout.set(true);
                if let Some(mut present) = ui {
                    present.close();
                }
                return Ok(());
            }
        }
        self.retry_layout.set(false);
        let mut ui = match ui {
            Some(ui) => ui,
            None => CandidateUi::new(self.clone(), context.clone(), frame.clone())?,
        };
        current()?;
        ui.update_for_document(frame, rect, dpi)?;
        current()?;
        *self.ui.borrow_mut() = Some(ui);
        Ok(())
    }
}
#[implement(ITfTextLayoutSink, Agile = false)]
struct LayoutObserver {
    host: std::rc::Weak<Host>,
    epoch: u64,
    _lease: super::service::Lease,
}
#[implement(ITfTextEditSink, Agile = false)]
struct TextObserver {
    host: std::rc::Weak<Host>,
    epoch: u64,
    _lease: super::service::Lease,
}
impl ITfTextEditSink_Impl for TextObserver_Impl {
    fn OnEndEdit(
        &self,
        context: windows_core::Ref<ITfContext>,
        _ec: u32,
        _record: windows_core::Ref<ITfEditRecord>,
    ) -> Result<()> {
        boundary(|| {
            let Some(host) = self.host.upgrade() else {
                return Ok(());
            };
            host.check()?;
            if self.epoch != host.epoch.get() || context.as_ref() != host.context.borrow().as_ref()
            {
                return Ok(());
            }
            host.scope_proof.set(None);
            // 安全：官方接口在通知内按 client 识别刚完成的写会话；失败不得误认自身编辑。
            let own = unsafe { context.as_ref().unwrap().InWriteSession(host.client.get()) };
            if self.epoch != host.epoch.get() || context.as_ref() != host.context.borrow().as_ref()
            {
                return Ok(());
            }
            if matches!(own, Ok(value) if value.as_bool()) {
                return Ok(());
            }
            // 不读取外部正文；任何非本事务的文本/选区/属性编辑都结束旧组合且禁止擦范围。
            host.unknown_text.set(true);
            host.isolate_owned("目标应用修改了文本、选区或属性，旧组合不再安全可写");
            host.invalidate_mode(false)?;
            Ok(())
        })
    }
}
impl ITfTextLayoutSink_Impl for LayoutObserver_Impl {
    fn OnLayoutChange(
        &self,
        _context: windows_core::Ref<ITfContext>,
        code: TfLayoutCode,
        _view: windows_core::Ref<ITfContextView>,
    ) -> Result<()> {
        boundary(|| {
            let Some(host) = self.host.upgrade() else {
                return Ok(());
            };
            host.check()?;
            if self.epoch != host.epoch.get() {
                return Ok(());
            }
            if code == TF_LC_DESTROY {
                return host.invalidate();
            }
            if host.retry_layout.get() && !host.quarantined.get() {
                if host.queue.borrow().len() >= QUEUE_LIMIT {
                    host.quarantined.set(true);
                    return Err(Error::from_hresult(E_FAIL));
                }
                if !host
                    .queue
                    .borrow()
                    .iter()
                    .any(|op| matches!(op, Operation::Refresh))
                {
                    host.queue.borrow_mut().push_back(Operation::Refresh);
                }
                host.schedule()?;
            }
            Ok(())
        })
    }
}
#[implement(ITfEditSession, Agile = false)]
struct Edit {
    host: Shared,
    epoch: u64,
    context: ITfContext,
    operation: u64,
}
#[implement(ITfEditSession, Agile = false)]
struct NativeDrain {
    host: Shared,
    context: ITfContext,
    epoch: u64,
    callback: u64,
    called: Rc<Cell<bool>>,
}
impl ITfEditSession_Impl for NativeDrain_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        boundary(|| {
            self.host.check()?;
            if self.called.replace(true)
                || self.epoch != self.host.epoch.get()
                || self.callback != self.host.native_callback.get()
                || self.host.context.borrow().as_ref() != Some(&self.context)
            {
                return Ok(());
            }
            // 安全：仅在授予的写锁中重新检查 readonly 和输入 scope。
            let allowed = unsafe { self.context.GetStatus()?.dwDynamicFlags & TS_SD_READONLY == 0 }
                && scope_allows_input(&self.context, ec)?;
            if !allowed {
                self.host
                    .isolate_owned("目标输入范围已改变，不向 readonly/password 区域写入");
                return Err(Error::from_hresult(E_FAIL));
            }
            self.host.scope_proof.set(Some(Instant::now()));
            let _draining = RestoreFlag::set(&self.host.draining_native, true);
            let result = self.host.run(&self.context, ec, self.epoch);
            if self.epoch == self.host.epoch.get() {
                self.host.native_scheduled.set(false);
                self.host.native_callback.set(
                    self.host
                        .native_callback
                        .get()
                        .checked_add(1)
                        .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?,
                );
                if result.is_err() {
                    self.host
                        .isolate_owned("异步事务失败或结果未知，未完成事件仅供用户核对恢复");
                }
            }
            result
        })
    }
}
#[implement(ITfEditSession, Agile = false)]
struct KeyEdit {
    host: Shared,
    epoch: u64,
    context: ITfContext,
    action: Operation,
    executed: Rc<Cell<bool>>,
    called: Rc<Cell<bool>>,
}
impl ITfEditSession_Impl for KeyEdit_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        boundary(|| {
            self.host.check()?;
            if self.called.replace(true) {
                return Ok(());
            }
            if self.epoch != self.host.epoch.get()
                || self.host.context.borrow().as_ref() != Some(&self.context)
            {
                return Ok(());
            }
            // 安全：授锁后的只读状态检查先于核心处理；拒绝 readonly 时不吃键。
            if unsafe { self.context.GetStatus()?.dwDynamicFlags & TS_SD_READONLY != 0 } {
                return Ok(());
            }
            if !scope_allows_input(&self.context, ec)? || self.epoch != self.host.epoch.get() {
                return Ok(());
            }
            self.host.scope_proof.set(Some(Instant::now()));
            if !self.host.reserve_epoch() {
                return Err(Error::new(
                    E_FAIL,
                    "模块共享恢复预算已满，未取得同步操作所有权",
                ));
            }
            if let Operation::NativeKey(native) = &self.action {
                if !self.host.owned.borrow().can_accept(native)
                    || native.sequence != self.host.native_sequence.get()
                    || native.epoch != self.epoch
                {
                    return Err(Error::from_hresult(E_FAIL));
                }
                self.host.native_sequence.set(
                    native
                        .sequence
                        .checked_add(1)
                        .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?,
                );
            }
            self.executed.set(true);
            self.host.queue.borrow_mut().push_back(self.action.clone());
            let result = self.host.run(&self.context, ec, self.epoch);
            if result
                .as_ref()
                .is_err_and(|error| error.code() != windows::Win32::Foundation::E_INVALIDARG)
                && self.epoch == self.host.epoch.get()
            {
                self.host.quarantined.set(true);
            }
            result
        })
    }
}
struct OwnedVariant(VARIANT);
impl Drop for OwnedVariant {
    fn drop(&mut self) {
        // 安全：GetValue 返回的 VARIANT 所有权仅由本包装持有且只清理一次。
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}
fn scope_allows_input(context: &ITfContext, ec: u32) -> Result<bool> {
    scope_allows(context, ec, false)
}
fn scope_allows(context: &ITfContext, ec: u32, sensitive: bool) -> Result<bool> {
    // 安全：当前 context 的同步编辑锁有效；只读取选择范围的输入范围属性，不读取文本。
    unsafe {
        let property = context.GetAppProperty(&GUID_PROP_INPUTSCOPE)?;
        let mut selection = [TF_SELECTION::default()];
        let mut fetched = 0;
        let selected = context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched);
        let range = selection[0].range.take();
        selected?;
        let Some(range) = range.filter(|_| fetched == 1) else {
            return Ok(false);
        };
        let value = OwnedVariant(property.GetValue(ec, &range)?);
        let inner = &value.0.Anonymous.Anonymous;
        if inner.vt == VT_EMPTY {
            return Ok(true);
        }
        if inner.vt != VT_UNKNOWN {
            return Ok(false);
        }
        let Some(unknown) = inner.Anonymous.punkVal.as_ref() else {
            return Ok(false);
        };
        let scope: ITfInputScope = unknown.cast()?;
        let mut buffer = std::ptr::null_mut();
        let mut count = 0;
        let result = scope.GetInputScopes(&mut buffer, &mut count);
        let allowed = result.is_ok()
            && count <= 1024
            && (count == 0 || !buffer.is_null())
            && (count == 0
                || !std::slice::from_raw_parts(buffer, count as usize)
                    .iter()
                    .any(|scope| {
                        *scope == IS_PASSWORD
                            || sensitive
                                && [
                                    IS_PRIVATE,
                                    IS_NUMERIC_PASSWORD,
                                    IS_NUMERIC_PIN,
                                    IS_ALPHANUMERIC_PIN,
                                    IS_ALPHANUMERIC_PIN_SET,
                                ]
                                .contains(scope)
                    }));
        CoTaskMemFree(Some(buffer.cast()));
        result?;
        Ok(allowed)
    }
}
impl ITfEditSession_Impl for Edit_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        self.host.check()?;
        if self.epoch != self.host.epoch.get()
            || self
                .host
                .pending_layout
                .borrow()
                .as_ref()
                .map(|(id, _)| *id)
                != Some(self.operation)
        {
            return Ok(());
        }
        if self.host.layout_expired() {
            self.host.pending_layout.borrow_mut().take();
            self.host.scheduled.set(false);
            self.host.quarantined.set(true);
            return Err(Error::from_hresult(E_FAIL));
        }
        self.host.pending_layout.borrow_mut().take();
        let result = boundary(|| self.host.run(&self.context, ec, self.epoch));
        if self.epoch == self.host.epoch.get() {
            self.host.scheduled.set(false);
            if result.is_err() {
                self.host.quarantined.set(true);
            }
        }
        result
    }
}
#[implement(ITfCompositionSink, Agile = false)]
struct CompositionObserver {
    host: std::rc::Weak<Host>,
    epoch: u64,
    _lease: super::service::Lease,
}
impl ITfCompositionSink_Impl for CompositionObserver_Impl {
    fn OnCompositionTerminated(
        &self,
        ec: u32,
        composition: windows_core::Ref<ITfComposition>,
    ) -> Result<()> {
        boundary(|| {
            if let Some(h) = self.host.upgrade() {
                h.check()?;
                if self.epoch == h.epoch.get() && !h.ending.get() {
                    if ec != 0
                        && h.display_attribute_atom.get().is_some()
                        && let Some(comp) = composition.as_ref()
                        && let Some(context) = h.context.borrow().clone()
                        && let Ok(range) = unsafe { comp.GetRange() }
                    {
                        super::display_attribute::clear_from_range(&context, ec, &range);
                    }
                    h.composition.borrow_mut().take();
                    h.invalidate()?;
                }
            }
            Ok(())
        })
    }
}
#[implement(ITfEditSession, Agile = false)]
struct Cleanup {
    context: Option<ITfContext>,
    composition: ITfComposition,
    erase: bool,
    clear_attribute: bool,
    called: Rc<Cell<bool>>,
    deadline: Option<Instant>,
    _lease: super::service::Lease,
}
impl ITfEditSession_Impl for Cleanup_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        boundary(|| {
            if self.called.replace(true) {
                return Ok(());
            }
            if self
                .deadline
                .is_some_and(|deadline| Instant::now() > deadline)
            {
                return Err(Error::from_hresult(E_FAIL));
            }
            // 安全：旧 context 授予写锁，只操作此回调独占的旧组合；unknown 态不触碰范围。
            unsafe {
                if self.erase || self.clear_attribute {
                    let range = self.composition.GetRange()?;
                    if self.clear_attribute
                        && let Some(context) = self.context.as_ref()
                    {
                        super::display_attribute::clear_from_range(context, ec, &range);
                    }
                    if self.erase {
                        range.SetText(ec, 0, &[])?;
                    }
                }
                self.composition.EndComposition(ec)
            }
        })
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "render_tests.rs"]
mod render_tests;

#[path = "input_review.rs"]
mod input_review;
pub(crate) use input_review::run as review_input_host;
pub(crate) use input_review::run_with_language as review_language_host;

#[path = "isolated_input.rs"]
mod isolated_input;
pub(crate) use isolated_input::benchmark as benchmark_input_host;
pub(crate) use isolated_input::review_resources as review_language_resources;
pub(crate) use isolated_input::review_settings as review_settings_host;
pub(crate) use isolated_input::run as interactive_input_host;
