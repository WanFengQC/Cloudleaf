//! 候选内容只来自核心帧，原生窗口不取得输入焦点。
use super::{
    PROFILE_ID, boundary,
    session::{Host, LiteralAction, Shared},
};
use cloudleaf_types::InputFrame;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{TextServices::*, WindowsAndMessaging::*},
};
use windows_core::{BSTR, Error, GUID, Interface, PCWSTR, Result, implement};

#[path = "candidate_accessibility.rs"]
mod accessibility;
#[path = "candidate_definition.rs"]
mod definition;

pub(super) use definition::reap_definition;

const DEFINITION_TIMER: usize = 1;
const DEFINITION_ROWS: usize = 6;

type IsolatedSelection = Rc<dyn Fn(u64, String) -> Result<()>>;

#[derive(Clone, Copy)]
struct Geometry {
    width: i32,
    row: i32,
    top: i32,
    margin: i32,
}

impl Geometry {
    const DEFAULT_DPI: u32 = 96;

    fn new(dpi: u32) -> Self {
        let scale = |pixels| ((i64::from(pixels) * i64::from(dpi) + 48) / 96) as i32;
        Self {
            width: scale(360),
            row: scale(30),
            top: scale(4),
            margin: scale(8),
        }
    }

    fn row_bounds(self, row: usize, client_width: i32) -> RECT {
        let top = self.top + row as i32 * self.row;
        RECT {
            left: self.margin,
            right: (client_width - self.margin).min(self.width - self.margin),
            top,
            bottom: top + self.row,
        }
    }

    fn place(self, anchor: RECT, rows: usize, work: Option<RECT>) -> RECT {
        let wanted_height = 2 * self.top + self.row * rows as i32;
        let (left, top, width, height) = match work {
            Some(area) if area.left < area.right && area.top < area.bottom => {
                let width = self.width.min(area.right - area.left);
                let height = wanted_height.min(area.bottom - area.top);
                let below = i64::from(anchor.bottom) + i64::from(height);
                let top = if below <= i64::from(area.bottom) {
                    anchor.bottom
                } else if anchor.top.saturating_sub(height) >= area.top {
                    anchor.top - height
                } else {
                    anchor.bottom.clamp(area.top, area.bottom - height)
                };
                (
                    anchor.left.clamp(area.left, area.right - width),
                    top.clamp(area.top, area.bottom - height),
                    width,
                    height,
                )
            }
            _ => (anchor.left, anchor.bottom, self.width, wanted_height),
        };
        RECT {
            left,
            top,
            right: left.saturating_add(width),
            bottom: top.saturating_add(height),
        }
    }
}

fn footer_row(frame: &InputFrame) -> usize {
    if frame.candidates.is_empty() {
        0
    } else {
        frame.page_size
    }
}

struct View {
    _lease: super::service::Lease,
    host: Weak<Host>,
    context: Option<ITfContext>,
    local_select: Option<IsolatedSelection>,
    epoch: u64,
    frame: RefCell<InputFrame>,
    literal: RefCell<Option<LiteralAction>>,
    selected: Cell<usize>,
    explicit_selection: Cell<Option<(u64, usize)>>,
    application_drawn: Cell<bool>,
    closed: Cell<bool>,
    shown: Cell<bool>,
    window: Cell<HWND>,
    geometry: Cell<Geometry>,
    accessible: accessibility::State,
    anchor: Cell<Option<RECT>>,
    details: RefCell<Option<Details>>,
    presentation: Cell<super::session::CandidatePresentation>,
}
struct Details {
    revision: u64,
    source: cloudleaf_input::TranslationSourceIdentity,
    task: Option<definition::Task>,
    text: String,
    scroll: i32,
}

impl View {
    fn has_definition_action(&self) -> bool {
        self.presentation.get().definitions
            && self.context.is_some()
            && !self.frame.borrow().candidates.is_empty()
    }

    fn set_presentation(&self, presentation: super::session::CandidatePresentation) {
        let previous = self.presentation.replace(presentation);
        if previous.definitions != presentation.definitions
            || previous.definition_generation != presentation.definition_generation
        {
            self.close_details();
        }
        self.accessible.invalidate();
        let _ = self.place();
        self.accessible
            .refresh(self.window.get(), accessibility::selection(self));
    }

    fn definition_row(&self) -> usize {
        footer_row(&self.frame.borrow()) + usize::from(self.literal.borrow().is_some())
    }

    fn place(&self) -> Result<()> {
        let Some(anchor) = self.anchor.get() else {
            return Ok(());
        };
        let window = self.window.get();
        if window.is_invalid() {
            return Err(Error::from_hresult(E_FAIL));
        }
        let rows = self.definition_row()
            + usize::from(self.has_definition_action())
            + if self.details.borrow().is_some() {
                DEFINITION_ROWS
            } else {
                0
            };
        // 安全：只调整当前候选 HWND 的大小，继续拒绝激活。
        unsafe {
            let monitor = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work = GetMonitorInfoW(monitor, &mut info)
                .as_bool()
                .then_some(info.rcWork);
            let rect = self.geometry.get().place(anchor, rows, work);
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE,
            )?;
            let _ = InvalidateRect(Some(window), None, true);
        }
        Ok(())
    }

    fn close_details(&self) {
        if self.details.borrow_mut().take().is_some() && !self.window.get().is_invalid() {
            // 安全：定时器属于此候选窗口，没有后台线程调用 HWND。
            unsafe {
                let _ = KillTimer(Some(self.window.get()), DEFINITION_TIMER);
            }
        }
    }

    fn toggle_details(&self) -> Result<()> {
        self.toggle_details_from(
            super::session::candidate_settings_directory,
            super::session::candidate_panel_executable,
        )
    }

    fn toggle_details_from(
        &self,
        directory: impl FnOnce() -> Result<std::path::PathBuf>,
        executable: impl FnOnce() -> Result<std::path::PathBuf>,
    ) -> Result<()> {
        use cloudleaf_translation_ipc::IpcError;
        let host = self.valid()?;
        if !self.has_definition_action() || self.application_drawn.get() || !self.shown.get() {
            return Err(Error::from_hresult(E_FAIL));
        }
        if self.details.borrow().is_some() {
            self.close_details();
            return self.place();
        }
        let (revision, candidate, text) = {
            let frame = self.frame.borrow();
            let selected = frame
                .candidates
                .get(self.selected.get())
                .ok_or_else(|| Error::from_hresult(E_FAIL))?;
            (frame.revision, selected.id.clone(), selected.text.clone())
        };
        let source = {
            let engine = host.engine.borrow();
            if engine.revision() != revision {
                return Err(Error::from_hresult(E_FAIL));
            }
            engine.translation_source_identity(Some(candidate))
        };
        let started = directory()
            .and_then(|directory| executable().map(|executable| (executable, directory)))
            .map_err(|_| IpcError::WorkerStartFailed)
            .and_then(|(executable, directory)| {
                definition::Task::start(executable, directory, text)
            });
        let (mut task, mut text) = match started {
            Ok(task) => (Some(task), "正在核验研究索引并查询释义…".into()),
            Err(IpcError::Busy) => (None, "上一条释义正在结束，请稍后重试".into()),
            Err(_) => (None, "无法打开候选释义资源".into()),
        };
        // 安全：只为实际发起的单项任务建立本窗口的有界轮询。
        if task.is_some()
            && unsafe { SetTimer(Some(self.window.get()), DEFINITION_TIMER, 100, None) } == 0
        {
            task = None;
            text = "无法启动候选释义更新".into();
        }
        *self.details.borrow_mut() = Some(Details {
            revision,
            source,
            task,
            text,
            scroll: 0,
        });
        self.place()
    }

    fn poll_details(&self) -> Result<()> {
        use cloudleaf_translation_ipc::{CandidateDefinitionOutcome, IpcError};
        let host = self.valid()?;
        let mut details = self.details.borrow_mut();
        let Some(detail) = details.as_mut() else {
            return Ok(());
        };
        let result = {
            let engine = host.engine.borrow();
            if engine.revision() != detail.revision
                || engine.translation_source_identity(detail.source.candidate_id.clone())
                    != detail.source
            {
                drop(engine);
                drop(details);
                self.close_details();
                return self.place();
            }
            detail.task.as_ref().and_then(definition::Task::result)
        };
        let Some(result) = result else {
            return Ok(());
        };
        detail.task.take();
        detail.text = match result {
            Ok(CandidateDefinitionOutcome::Ready { contents }) => contents,
            Ok(CandidateDefinitionOutcome::Empty) => "研究索引中没有对应释义".into(),
            Ok(CandidateDefinitionOutcome::Disabled) => {
                "候选释义未启用。可在设置中心的词语释义页设置研究索引。".into()
            }
            Ok(CandidateDefinitionOutcome::Unavailable) => {
                "无法读取语义索引。请检查资源路径及访问权限。".into()
            }
            Ok(CandidateDefinitionOutcome::InvalidResource) => "语义索引格式或哈希不符。".into(),
            Err(IpcError::Timeout) => "释义查询超时，候选仍可正常选择。".into(),
            Err(_) => "候选释义进程不可用。".into(),
        };
        let window = self.window.get();
        drop(details);
        // 安全：消息处理仍在当前窗口所有者线程。
        unsafe {
            let _ = KillTimer(Some(window), DEFINITION_TIMER);
            let _ = InvalidateRect(Some(window), None, true);
        }
        self.accessible.description_changed(self);
        Ok(())
    }

    fn valid(&self) -> Result<Shared> {
        if self.closed.get() {
            return Err(Error::from_hresult(E_FAIL));
        }
        let h = self
            .host
            .upgrade()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        h.check()?;
        if h.epoch.get() != self.epoch {
            return Err(Error::from_hresult(E_FAIL));
        }
        Ok(h)
    }
    fn finalize_literal(&self) -> Result<()> {
        let action = self
            .literal
            .borrow()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let host = self.valid()?;
        let context = self
            .context
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        host.select_literal(context, action)
    }

    fn com_count(&self, frame: &InputFrame) -> usize {
        frame.candidates.len()
            + usize::from(self.application_drawn.get() && self.literal.borrow().is_some())
    }

    fn finalize_com(&self) -> Result<()> {
        let selected = if let Some((revision, index)) = self.explicit_selection.get() {
            let frame = self.frame.borrow();
            if revision != frame.revision {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            if index == frame.candidates.len() && index < self.com_count(&frame) {
                drop(frame);
                return self.finalize_literal();
            }
            index
        } else {
            self.selected.get()
        };
        self.finalize(selected)
    }

    fn finalize(&self, selected: usize) -> Result<()> {
        let frame = self.frame.borrow();
        let id = frame
            .candidates
            .get(selected)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?
            .id
            .clone();
        let revision = frame.revision;
        drop(frame);
        let h = self.valid()?;
        if let Some(select) = &self.local_select {
            select(revision, id)
        } else {
            h.select(revision, id)
        }
    }
}

pub(crate) struct CandidateUi {
    view: Rc<View>,
    _element: Option<ITfUIElement>,
    manager: Option<ITfUIElementMgr>,
    id: u32,
    class: Vec<u16>,
    instance: HINSTANCE,
}
struct BegunElement<'a> {
    manager: ITfUIElementMgr,
    id: u32,
    active: bool,
    view: &'a View,
}
impl Drop for BegunElement<'_> {
    fn drop(&mut self) {
        if self.active {
            self.view.closed.set(true);
            // 安全：成功 Begin 后的每个提前返回都唯一地结束 element。
            unsafe {
                let _ = self.manager.EndUIElement(self.id);
            }
        }
    }
}
impl CandidateUi {
    pub fn new(host: Shared, context: ITfContext, frame: InputFrame) -> Result<Self> {
        let view = Rc::new(View {
            _lease: super::service::Lease::new(),
            epoch: host.epoch.get(),
            host: Rc::downgrade(&host),
            context: Some(context),
            local_select: None,
            selected: Cell::new(frame.highlighted.unwrap_or(0)),
            frame: RefCell::new(frame),
            literal: RefCell::new(None),
            explicit_selection: Cell::new(None),
            application_drawn: Cell::new(false),
            closed: Cell::new(false),
            shown: Cell::new(true),
            window: Cell::new(HWND::default()),
            geometry: Cell::new(Geometry::new(Geometry::DEFAULT_DPI)),
            accessible: accessibility::State::default(),
            anchor: Cell::new(None),
            details: RefCell::new(None),
            presentation: Cell::new(host.candidate_presentation.get()),
        });
        let behavior: ITfCandidateListUIElementBehavior = Element { view: view.clone() }.into();
        let element: ITfUIElement = behavior.into();
        let thread_manager = host
            .manager
            .borrow()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let manager = thread_manager.cast::<ITfUIElementMgr>()?;
        let mut show = true.into();
        let mut id = 0;
        // 安全：本线程 COM 对象和有效输出变量，BeginUIElement 可以同步调用 element。
        unsafe {
            if let Err(error) = manager.BeginUIElement(&element, &mut show, &mut id) {
                view.closed.set(true);
                return Err(error);
            }
        }
        let mut begun = BegunElement {
            manager: manager.clone(),
            id,
            active: true,
            view: &view,
        };
        view.valid()?;
        view.application_drawn.set(!show.as_bool());
        view.shown.set(show.as_bool());
        let (class, instance) = create_window(&view, host.owner, id)?;
        begun.active = false;
        drop(begun);
        Ok(Self {
            view,
            _element: Some(element),
            manager: Some(manager),
            id,
            class,
            instance,
        })
    }
    pub(crate) fn isolated(
        host: Shared,
        frame: InputFrame,
        select: IsolatedSelection,
    ) -> Result<Self> {
        let view = Rc::new(View {
            _lease: super::service::Lease::new(),
            epoch: host.epoch.get(),
            host: Rc::downgrade(&host),
            context: None,
            local_select: Some(select),
            selected: Cell::new(frame.highlighted.unwrap_or(0)),
            frame: RefCell::new(frame),
            literal: RefCell::new(None),
            explicit_selection: Cell::new(None),
            application_drawn: Cell::new(false),
            closed: Cell::new(false),
            shown: Cell::new(true),
            window: Cell::new(HWND::default()),
            geometry: Cell::new(Geometry::new(Geometry::DEFAULT_DPI)),
            accessible: accessibility::State::default(),
            anchor: Cell::new(None),
            details: RefCell::new(None),
            presentation: Cell::new(host.candidate_presentation.get()),
        });
        let (class, instance) = create_window(&view, host.owner, 0)?;
        Ok(Self {
            view,
            _element: None,
            manager: None,
            id: 0,
            class,
            instance,
        })
    }
    pub fn application_drawn(&self) -> bool {
        self.view.application_drawn.get()
    }

    pub(super) fn presentation_target(
        &self,
    ) -> impl FnOnce(super::session::CandidatePresentation) + use<> {
        let view = Rc::clone(&self.view);
        move |presentation| view.set_presentation(presentation)
    }

    pub fn update(&mut self, frame: InputFrame, rect: RECT) -> Result<()> {
        self.update_for_document(frame, rect, 0)
    }

    pub fn update_for_document(&mut self, frame: InputFrame, rect: RECT, dpi: u32) -> Result<()> {
        let host = self.view.valid()?;
        if self.view.window.get().is_invalid() {
            return Err(Error::from_hresult(E_FAIL));
        }
        let literal = if self.manager.is_some() {
            host.capture_literal(&frame)
        } else {
            None
        };
        let changed = *self.view.frame.borrow() != frame
            || self.view.literal.borrow().is_some() != literal.is_some();
        if changed {
            self.view.accessible.invalidate();
            self.view.close_details();
        }
        *self.view.literal.borrow_mut() = literal;
        self.view.selected.set(
            self.view
                .explicit_selection
                .get()
                .filter(|&(revision, index)| {
                    revision == frame.revision && index < self.view.com_count(&frame)
                })
                .map_or_else(|| frame.highlighted.unwrap_or(0), |(_, index)| index),
        );
        *self.view.frame.borrow_mut() = frame;
        // 安全：window 在本对象拥有的生命周期内有效；不激活、不改变宿主焦点。
        unsafe {
            if let Some(manager) = &self.manager {
                manager.UpdateUIElement(self.id)?;
            }
            self.view.valid()?;
            if self.application_drawn() {
                return Ok(());
            }
            let window = self.view.window.get();
            if window.is_invalid() {
                return Err(Error::from_hresult(E_FAIL));
            }
            let geometry = Geometry::new(if dpi == 0 { Geometry::DEFAULT_DPI } else { dpi });
            self.view.geometry.set(geometry);
            self.view.anchor.set(Some(rect));
            self.view.place()?;
            let _ = ShowWindow(
                window,
                if self.view.shown.get() {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_HIDE
                },
            );
            if changed {
                self.view
                    .accessible
                    .refresh(window, accessibility::selection(&self.view));
            }
        }
        Ok(())
    }
    pub fn close(&mut self) {
        if self.view.closed.replace(true) {
            return;
        }
        self.view.accessible.show(false);
        self.view.close_details();
        // 安全：先销毁窗口释放 userdata，再注销独占 class，最后结束 UI element。
        unsafe {
            if !self.view.window.get().is_invalid() {
                let _ = DestroyWindow(self.view.window.replace(HWND::default()));
            }
            let _ = UnregisterClassW(PCWSTR(self.class.as_ptr()), Some(self.instance));
            if let Some(manager) = &self.manager {
                let _ = manager.EndUIElement(self.id);
            }
        }
    }
}
fn create_window(view: &Rc<View>, owner: u32, id: u32) -> Result<(Vec<u16>, HINSTANCE)> {
    // 安全：只获取当前进程模块，不转移句柄所有权。
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let class: Vec<u16> = format!("CloudleafCandidate_{}_{}", owner, id)
        .encode_utf16()
        .chain([0])
        .collect();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: PCWSTR(class.as_ptr()),
        hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
        ..Default::default()
    };
    // 安全：class 字符串活至注销；userdata 借用由本对象保持的 Rc，绝不转移所有权。
    unsafe {
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let data = Rc::as_ptr(view);
        let window = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP | WS_BORDER,
            0,
            0,
            300,
            180,
            None,
            None,
            Some(instance),
            Some(data.cast()),
        );
        match window {
            Ok(w) => view.window.set(w),
            Err(e) => {
                let _ = UnregisterClassW(PCWSTR(class.as_ptr()), Some(instance));
                return Err(e);
            }
        }
    }
    Ok((class, instance))
}

impl Drop for CandidateUi {
    fn drop(&mut self) {
        self.close();
    }
}

#[implement(ITfCandidateListUIElementBehavior, Agile = false)]
struct Element {
    view: Rc<View>,
}
impl ITfUIElement_Impl for Element_Impl {
    fn GetDescription(&self) -> Result<BSTR> {
        boundary(|| {
            self.view.valid()?;
            Ok(BSTR::from("云笺 Cloudleaf 原型候选"))
        })
    }
    fn GetGUID(&self) -> Result<GUID> {
        boundary(|| {
            self.view.valid()?;
            Ok(PROFILE_ID)
        })
    }
    fn Show(&self, show: windows_core::BOOL) -> Result<()> {
        boundary(|| {
            self.view.valid()?;
            let show = show.as_bool() && !self.view.application_drawn.get();
            self.view.shown.set(show);
            // 安全：窗口由本线程创建，ShowWindow 不获取焦点。
            unsafe {
                let _ = ShowWindow(
                    self.view.window.get(),
                    if show { SW_SHOWNOACTIVATE } else { SW_HIDE },
                );
            }
            Ok(())
        })
    }
    fn IsShown(&self) -> Result<windows_core::BOOL> {
        boundary(|| {
            self.view.valid()?;
            Ok(self.view.shown.get().into())
        })
    }
}
impl ITfCandidateListUIElement_Impl for Element_Impl {
    fn GetUpdatedFlags(&self) -> Result<u32> {
        boundary(|| {
            self.view.valid()?;
            Ok(TF_CLUIE_COUNT
                | TF_CLUIE_STRING
                | TF_CLUIE_SELECTION
                | TF_CLUIE_PAGEINDEX
                | TF_CLUIE_CURRENTPAGE
                | TF_CLUIE_DOCUMENTMGR)
        })
    }
    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        boundary(|| {
            self.view.valid()?;
            // 安全：同 apartment 的 context 接口仍由 View 持有。
            unsafe {
                self.view
                    .context
                    .as_ref()
                    .ok_or_else(|| Error::from_hresult(E_FAIL))?
                    .GetDocumentMgr()
            }
        })
    }
    fn GetCount(&self) -> Result<u32> {
        boundary(|| {
            self.view.valid()?;
            Ok(self.view.com_count(&self.view.frame.borrow()) as u32)
        })
    }
    fn GetSelection(&self) -> Result<u32> {
        boundary(|| {
            self.view.valid()?;
            Ok(self.view.selected.get() as u32)
        })
    }
    fn GetString(&self, index: u32) -> Result<BSTR> {
        boundary(|| {
            self.view.valid()?;
            let frame = self.view.frame.borrow();
            let index = index as usize;
            if index == frame.candidates.len() && index < self.view.com_count(&frame) {
                return Ok(BSTR::from(format!("提交原文：{}", frame.preedit).as_str()));
            }
            frame
                .candidates
                .get(index)
                .map(|c| BSTR::from(c.text.as_str()))
                .ok_or_else(|| Error::from_hresult(E_INVALIDARG))
        })
    }
    fn GetPageIndex(&self, index: *mut u32, size: u32, count: *mut u32) -> Result<()> {
        boundary(|| {
            self.view.valid()?;
            if count.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            let f = self.view.frame.borrow();
            let pages = self.view.com_count(&f).div_ceil(f.page_size) as u32;
            // 安全：COM 调用约定指定输出缓冲区至少 size 个元素；先校验可空规则。
            unsafe {
                *count = pages;
                if index.is_null() {
                    return Ok(());
                }
                for n in 0..size.min(pages) {
                    *index.add(n as usize) = n * f.page_size as u32;
                }
            }
            if size < pages {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            Ok(())
        })
    }
    fn SetPageIndex(&self, index: *const u32, count: u32) -> Result<()> {
        boundary(|| {
            self.view.valid()?;
            let f = self.view.frame.borrow();
            let pages = self.view.com_count(&f).div_ceil(f.page_size) as u32;
            if count != pages || (count != 0 && index.is_null()) {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            // 安全：读取调用方声明的 count 个索引，固定分页不可被平台重排。
            unsafe {
                for n in 0..count {
                    if *index.add(n as usize) != n * f.page_size as u32 {
                        return Err(Error::from_hresult(E_INVALIDARG));
                    }
                }
            }
            Ok(())
        })
    }
    fn GetCurrentPage(&self) -> Result<u32> {
        boundary(|| {
            self.view.valid()?;
            let f = self.view.frame.borrow();
            Ok((self.view.selected.get() / f.page_size) as u32)
        })
    }
}

impl ITfCandidateListUIElementBehavior_Impl for Element_Impl {
    fn SetSelection(&self, index: u32) -> Result<()> {
        boundary(|| {
            self.view.valid()?;
            let frame = self.view.frame.borrow();
            let index = index as usize;
            if index >= self.view.com_count(&frame) {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            self.view.selected.set(index);
            self.view
                .explicit_selection
                .set(Some((frame.revision, index)));
            Ok(())
        })
    }
    fn Finalize(&self) -> Result<()> {
        boundary(|| self.view.finalize_com())
    }
    fn Abort(&self) -> Result<()> {
        boundary(|| self.view.valid()?.cancel())
    }
}

fn draw_details(dc: HDC, head: RECT, bottom: i32, line: i32, details: &mut Details) {
    if bottom <= head.bottom + line {
        return;
    }
    let mut nav = RECT {
        top: head.bottom,
        bottom: (head.bottom + line).min(bottom),
        ..head
    };
    let mut view = RECT {
        top: nav.bottom,
        bottom: (bottom - 4).max(nav.bottom),
        ..nav
    };
    let mut text: Vec<u16> = details.text.encode_utf16().collect();
    // 安全：只绘制候选窗口当前绘画区，剪裁后还原现有 GDI 状态。
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        let mut measure = view;
        DrawTextW(
            dc,
            &mut text,
            &mut measure,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
        );
        let extent = (measure.bottom - view.bottom).max(0);
        let page = (view.bottom - view.top).max(1);
        details.scroll = details.scroll.clamp(0, extent);
        if extent > 0 {
            let total = (extent + page - 1) / page + 1;
            let current = if details.scroll == extent {
                total
            } else {
                details.scroll / page + 1
            };
            let mut nav_text: Vec<u16> = format!("‹ 上页      {current} / {total}      下页 ›")
                .encode_utf16()
                .collect();
            DrawTextW(
                dc,
                &mut nav_text,
                &mut nav,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
        } else {
            view.top = nav.top;
        }
        IntersectClipRect(dc, view.left, view.top, view.right, view.bottom);
        view.top -= details.scroll;
        view.bottom = view.top + (measure.bottom - measure.top).max(page);
        DrawTextW(dc, &mut text, &mut view, DT_WORDBREAK | DT_NOPREFIX);
        let _ = RestoreDC(dc, saved);
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    boundary(|| {
        // 安全：创建消息携带 View 的借用指针，CandidateUi 保证销毁窗口后才释放 Rc。
        unsafe {
            if message == WM_NCCREATE {
                let create = &*(l.0 as *const CREATESTRUCTW);
                SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
            }
            let ptr = GetWindowLongPtrW(window, GWLP_USERDATA) as *const View;
            if message == WM_NCDESTROY {
                if !ptr.is_null() {
                    (&*ptr).accessible.show(false);
                    (&*ptr).close_details();
                    (&*ptr).window.set(HWND::default());
                }
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                return Ok(DefWindowProcW(window, message, w, l));
            }
            if !ptr.is_null() {
                // 安全：窗口存活时 CandidateUi 保有 Rc；额外强引用保护同步 COM 重入销毁窗口的路径。
                Rc::increment_strong_count(ptr);
                let view = Rc::from_raw(ptr);
                if message == WM_SHOWWINDOW {
                    let visible = w.0 != 0 && view.shown.get() && !view.application_drawn.get();
                    view.accessible.show(visible);
                    if !visible {
                        view.close_details();
                    }
                }
                if message == WM_TIMER && w.0 == DEFINITION_TIMER {
                    if let Err(error) = view.poll_details() {
                        view.close_details();
                        return Err(error);
                    }
                    return Ok(LRESULT(0));
                }
                if message == WM_GETOBJECT && l.0 as i32 == OBJID_CLIENT.0 {
                    return view.accessible.client(&view, w);
                }
                if message == WM_MOUSEACTIVATE {
                    return Ok(LRESULT(MA_NOACTIVATE as isize));
                }
                if message == WM_MOUSEWHEEL
                    && let Some(details) = view.details.borrow_mut().as_mut()
                {
                    let delta = (w.0 >> 16) as i16;
                    let line = view.geometry.get().row;
                    details.scroll = details
                        .scroll
                        .saturating_sub(i32::from(delta.signum()) * line);
                    let _ = InvalidateRect(Some(window), None, true);
                    return Ok(LRESULT(0));
                }
                if message == WM_LBUTTONUP {
                    let x = (l.0 & 0xffff) as i16 as i32;
                    let y = ((l.0 >> 16) & 0xffff) as i16 as i32;
                    let mut client = RECT::default();
                    GetClientRect(window, &mut client)?;
                    let geometry = view.geometry.get();
                    let first = geometry.row_bounds(0, client.right);
                    // 仅实际绘制的当前页行可选，边距不能映射到下一页。
                    if !(first.left..first.right).contains(&x)
                        || y < first.top
                        || y >= client.bottom
                    {
                        return Ok(LRESULT(0));
                    }
                    let definition = geometry.row_bounds(view.definition_row(), client.right);
                    if view.has_definition_action()
                        && !view.application_drawn.get()
                        && (definition.top..definition.bottom).contains(&y)
                    {
                        view.toggle_details()?;
                        return Ok(LRESULT(0));
                    }
                    if y >= definition.bottom
                        && let Some(details) = view.details.borrow_mut().as_mut()
                    {
                        let page = (client.bottom - definition.bottom - geometry.row - 4).max(1);
                        details.scroll = if x >= client.right / 2 {
                            details.scroll.saturating_add(page)
                        } else {
                            details.scroll.saturating_sub(page)
                        };
                        let _ = InvalidateRect(Some(window), None, true);
                        return Ok(LRESULT(0));
                    }
                    let f = view.frame.borrow();
                    let footer = geometry.row_bounds(footer_row(&f), client.right);
                    if view.literal.borrow().is_some() && (footer.top..footer.bottom).contains(&y) {
                        drop(f);
                        if view.shown.get() {
                            view.finalize_literal()?;
                        }
                        return Ok(LRESULT(0));
                    }
                    let row = ((y - geometry.top) / geometry.row) as usize;
                    let n = f.page_start + row;
                    let valid = row < f.page_size && n < f.candidates.len();
                    drop(f);
                    if valid {
                        view.selected.set(n);
                        view.finalize(n)?;
                    }
                    return Ok(LRESULT(0));
                }
                if message == WM_PAINT {
                    let mut client = RECT::default();
                    GetClientRect(window, &mut client)?;
                    let geometry = view.geometry.get();
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(window, &mut paint);
                    let frame = view.frame.borrow();
                    SetBkMode(dc, TRANSPARENT);
                    for (n, c) in frame
                        .candidates
                        .iter()
                        .skip(frame.page_start)
                        .take(frame.page_size)
                        .enumerate()
                    {
                        let index = frame.page_start + n;
                        let mut text = format!("{}  {}", n + 1, c.text);
                        if view.presentation.get().annotations {
                            if let Some(annotation) = &c.annotation {
                                text.push_str("  ");
                                text.push_str(annotation);
                            }
                            text.push_str("  [");
                            text.push_str(&c.source);
                            text.push(']');
                        }
                        let mut text: Vec<u16> = text.encode_utf16().collect();
                        let mut rect = geometry.row_bounds(n, client.right);
                        if index == view.selected.get() {
                            FillRect(dc, &rect, GetSysColorBrush(COLOR_HIGHLIGHT));
                            SetTextColor(dc, COLORREF(GetSysColor(COLOR_HIGHLIGHTTEXT)));
                        } else {
                            SetTextColor(dc, COLORREF(GetSysColor(COLOR_WINDOWTEXT)));
                        }
                        DrawTextW(
                            dc,
                            &mut text,
                            &mut rect,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                        );
                    }
                    if view.literal.borrow().is_some() {
                        let mut rect = geometry.row_bounds(footer_row(&frame), client.right);
                        let mut label: Vec<u16> = "提交原文".encode_utf16().collect();
                        FillRect(dc, &rect, GetSysColorBrush(COLOR_BTNFACE));
                        SetTextColor(dc, COLORREF(GetSysColor(COLOR_BTNTEXT)));
                        DrawTextW(
                            dc,
                            &mut label,
                            &mut rect,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                        );
                    }
                    drop(frame);
                    if view.has_definition_action() && !view.application_drawn.get() {
                        let mut detail_row =
                            geometry.row_bounds(view.definition_row(), client.right);
                        let open = view.details.borrow().is_some();
                        let label = if open {
                            "关闭释义"
                        } else {
                            "查看高亮候选释义"
                        };
                        let mut label: Vec<u16> = label.encode_utf16().collect();
                        FillRect(dc, &detail_row, GetSysColorBrush(COLOR_BTNFACE));
                        SetTextColor(dc, COLORREF(GetSysColor(COLOR_BTNTEXT)));
                        DrawTextW(
                            dc,
                            &mut label,
                            &mut detail_row,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                        );
                        if let Some(details) = view.details.borrow_mut().as_mut() {
                            draw_details(dc, detail_row, client.bottom, geometry.row, details);
                        }
                    }
                    let _ = EndPaint(window, &paint);
                    return Ok(LRESULT(0));
                }
            }
            Ok(DefWindowProcW(window, message, w, l))
        }
    })
    .unwrap_or(LRESULT(0))
}

#[cfg(test)]
pub(crate) use tests::install_application_host_for_test;

#[cfg(test)]
mod tests {
    use super::*;
    use cloudleaf_types::{InputEvent, Key};
    use windows_core::Ref;

    #[test]
    fn isolated_mouse_selection_can_destroy_its_candidate_window_during_callback() {
        let host = Host::new().unwrap();
        host.engine.borrow_mut().handle(InputEvent::Activate);
        for ch in "nihao".chars() {
            host.engine
                .borrow_mut()
                .handle(InputEvent::Key(Key::Char(ch)));
        }
        let frame = host.engine.borrow().frame();
        let expected = frame.candidates[0].id.clone();
        let revision = frame.revision;
        let slot = Rc::new(RefCell::new(None::<CandidateUi>));
        let released = slot.clone();
        let calls = Rc::new(Cell::new(0));
        let callback_calls = calls.clone();
        let select = Rc::new(move |actual_revision, id| {
            assert_eq!(actual_revision, revision);
            assert_eq!(id, expected);
            callback_calls.set(callback_calls.get() + 1);
            // 实际隔离宿主成功提交后同步销毁候选；消息中的临时Rc必须覆盖此路径。
            released.borrow_mut().take();
            Ok(())
        });
        let ui = CandidateUi::isolated(host.clone(), frame, select).unwrap();
        let weak = Rc::downgrade(&ui.view);
        let window = ui.view.window.get();
        *slot.borrow_mut() = Some(ui);
        // 安全：只向本测试创建且未显示的普通候选窗口发送真实选择消息。
        unsafe {
            SendMessageW(
                window,
                WM_LBUTTONUP,
                Some(WPARAM(0)),
                Some(LPARAM(10 | (10 << 16))),
            );
        }
        assert_eq!(calls.get(), 1);
        assert!(slot.borrow().is_none());
        assert!(weak.upgrade().is_none());
        assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
        assert!(host.context.borrow().is_none() && host.manager.borrow().is_none());
    }

    #[test]
    fn round40_native_accessibility_exposes_actionable_candidate_and_retires_old_objects() {
        use windows::Win32::{
            System::{
                Com::{
                    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, DISPATCH_PROPERTYGET,
                    DISPPARAMS, IDispatch,
                },
                Variant::VARIANT,
            },
            UI::Accessibility::{IAccessible, ObjectFromLresult, ROLE_SYSTEM_LIST},
        };

        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { CoUninitialize() };
            }
        }

        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.unwrap();
        let _apartment = Apartment;
        let state = Rc::new(UiState::default());
        let (host, _, frame) = candidate_fixture(&state);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let selected = calls.clone();
        let select = Rc::new(move |revision, id| {
            selected.borrow_mut().push((revision, id));
            Ok(())
        });
        let mut ui = CandidateUi::isolated(host.clone(), frame.clone(), select).unwrap();
        let window = ui.view.window.get();
        let client_object = LPARAM(OBJID_CLIENT.0 as isize);
        let object = || {
            // 只向自身隐藏的窗口发送生产消息；不显示或激活真实桌面窗口。
            let value =
                unsafe { SendMessageW(window, WM_GETOBJECT, Some(WPARAM(0)), Some(client_object)) };
            assert_ne!(value.0, 0, "候选窗口必须向 MSAA 提供原生客户对象");
            let mut raw = std::ptr::null_mut();
            unsafe {
                ObjectFromLresult(value, &IAccessible::IID, WPARAM(0), &mut raw).unwrap();
                IAccessible::from_raw(raw)
            }
        };
        unsafe { SendMessageW(window, WM_SHOWWINDOW, Some(WPARAM(1)), Some(LPARAM(0))) };
        assert!(!unsafe { IsWindowVisible(window) }.as_bool());
        let access = object();
        let root = VARIANT::from(0_i32);
        let first = VARIANT::from(1_i32);
        assert_eq!(
            i32::try_from(&unsafe { access.get_accRole(&root) }.unwrap()).unwrap(),
            ROLE_SYSTEM_LIST as i32,
        );
        assert_eq!(
            unsafe { access.get_accName(&first) }.unwrap().to_string(),
            frame.candidates[0].text
        );
        assert_eq!(
            unsafe { access.accChildCount() }.unwrap(),
            frame.candidates.len().min(frame.page_size) as i32
        );
        let dispatch: IDispatch = access.cast().unwrap();
        let name: Vec<u16> = "accChildCount".encode_utf16().chain([0]).collect();
        let mut member = 0;
        let mut value = VARIANT::default();
        unsafe {
            dispatch
                .GetIDsOfNames(&GUID::zeroed(), &PCWSTR(name.as_ptr()), 1, 0, &mut member)
                .unwrap();
            dispatch
                .Invoke(
                    member,
                    &GUID::zeroed(),
                    0,
                    DISPATCH_PROPERTYGET,
                    &DISPPARAMS::default(),
                    Some(&mut value),
                    None,
                    None,
                )
                .unwrap();
        }
        assert_eq!(
            i32::try_from(&value).unwrap(),
            frame.candidates.len().min(frame.page_size) as i32
        );
        assert!(unsafe { access.get_accName(&VARIANT::from(i32::MIN)) }.is_err());
        unsafe { access.accDoDefaultAction(&first) }.unwrap();
        assert_eq!(
            &*calls.borrow(),
            &[(frame.revision, frame.candidates[0].id.clone())]
        );

        assert!(
            !unsafe { access.get_accDescription(&first) }
                .unwrap()
                .is_empty()
        );
        ui.view
            .set_presentation(super::super::session::CandidatePresentation {
                annotations: false,
                ..ui.view.presentation.get()
            });
        assert!(unsafe { access.get_accDescription(&first) }.is_err());
        let unannotated = object();
        assert!(
            unsafe { unannotated.get_accDescription(&first) }
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            unsafe { unannotated.get_accName(&first) }
                .unwrap()
                .to_string(),
            frame.candidates[0].text
        );
        assert_eq!(*ui.view.frame.borrow(), frame);

        let changed = host
            .engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('i')))
            .frame;
        ui.view.shown.set(false);
        ui.update(changed.clone(), RECT::default()).unwrap();
        ui.view.shown.set(true);
        assert!(unsafe { access.accDoDefaultAction(&first) }.is_err());
        unsafe { SendMessageW(window, WM_SHOWWINDOW, Some(WPARAM(1)), Some(LPARAM(0))) };
        let next = object();
        assert_eq!(
            unsafe { next.get_accName(&first) }.unwrap().to_string(),
            changed.candidates[0].text
        );
        unsafe { SendMessageW(window, WM_SHOWWINDOW, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert!(unsafe { next.accDoDefaultAction(&first) }.is_err());
        unsafe { SendMessageW(window, WM_SHOWWINDOW, Some(WPARAM(1)), Some(LPARAM(0))) };
        let reopened = object();
        ui.close();
        assert!(unsafe { reopened.accChildCount() }.is_err());
        assert_eq!(calls.borrow().len(), 1);

        let state = Rc::new(UiState::default());
        let (host, context, frame) = candidate_fixture(&state);
        let mut drawn = CandidateUi::new(host.clone(), context, frame.clone()).unwrap();
        drawn.update(frame, RECT::default()).unwrap();
        let window = drawn.view.window.get();
        unsafe {
            SendMessageW(window, WM_SHOWWINDOW, Some(WPARAM(1)), Some(LPARAM(0)));
            let result = SendMessageW(window, WM_GETOBJECT, Some(WPARAM(0)), Some(client_object));
            assert_eq!(result.0, 0, "应用代绘使用自己的可访问性树");
        }
    }

    struct DefinitionTemp(std::path::PathBuf);

    impl DefinitionTemp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "cloudleaf-r40-definition-{}-{:?}",
                std::process::id(),
                std::thread::current().id(),
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn enable(&self, path: &std::path::Path, sha256: &str) {
            let path = path.to_str().unwrap().replace('\\', "\\\\");
            let settings =
                format!(r#"{{"version":1,"source":{{"path":"{path}","sha256":"{sha256}"}}}}"#);
            std::fs::write(self.0.join("candidate-definitions.json"), settings).unwrap();
        }

        fn show(&self, ui: &CandidateUi) {
            ui.view
                .toggle_details_from(
                    || Ok(self.0.clone()),
                    || {
                        Ok(std::env::var_os("CLOUDLEAF_ROUND40_DEFINITION_PANEL")
                            .unwrap()
                            .into())
                    },
                )
                .unwrap();
        }
    }

    impl Drop for DefinitionTemp {
        fn drop(&mut self) {
            // 仅清理本用例创建的固定文件和空目录。
            let _ = std::fs::remove_file(self.0.join("candidate-definitions.json"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    fn observe_definition(ui: &CandidateUi) -> String {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let window = ui.view.window.get();
        loop {
            // 安全：消息指向本用例创建但从未展示的候选 HWND。
            unsafe {
                SendMessageW(
                    window,
                    WM_TIMER,
                    Some(WPARAM(DEFINITION_TIMER)),
                    Some(LPARAM(0)),
                )
            };
            let details = ui.view.details.borrow();
            let current = details.as_ref().unwrap();
            if current.task.is_none() {
                return current.text.clone();
            }
            drop(details);
            assert!(std::time::Instant::now() < limit);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "需要同轮构建的独立翻译面板进程"]
    fn round40_candidate_definition_is_opt_in_and_corruption_fails_closed() {
        let temp = DefinitionTemp::new();
        let state = Rc::new(UiState {
            self_drawn: true,
            ..UiState::default()
        });
        let (host, context, frame) = candidate_fixture(&state);
        let ui = CandidateUi::new(host.clone(), context, frame).unwrap();
        assert!(!unsafe { IsWindowVisible(ui.view.window.get()) }.as_bool());
        temp.show(&ui);
        assert!(observe_definition(&ui).contains("候选释义未启用"));
        ui.view.toggle_details().unwrap();
        assert!(ui.view.details.borrow().is_none());

        // 不提供原件时绝不汇报空词典或成功的研究释义。
        temp.enable(&temp.0.join("missing.json"), &"0".repeat(64));
        temp.show(&ui);
        assert!(observe_definition(&ui).contains("无法读取语义索引"));
        assert!(host.engine.borrow().frame().preedit.starts_with('n'));
        assert!(host.engine.borrow().failed_commit().is_none());

        std::fs::remove_file(temp.0.join("candidate-definitions.json")).unwrap();
        ui.view.toggle_details().unwrap();
        temp.show(&ui);
        assert!(observe_definition(&ui).contains("候选释义未启用"));
        std::fs::write(
            temp.0.join("candidate-definitions.json"),
            br#"{"version":2,"source":null}"#,
        )
        .unwrap();
        ui.view.toggle_details().unwrap();
        temp.show(&ui);
        assert!(observe_definition(&ui).contains("语义索引格式或哈希不符"));
    }

    #[test]
    #[ignore = "需要本地固定 ResearchOnly 语义索引"]
    fn round40_candidate_definition_uses_fixed_semantic_index_in_hidden_window() {
        let source: std::path::PathBuf = std::env::var_os("CLOUDLEAF_DEFINITION_INDEX")
            .unwrap()
            .into();
        let sha256 = std::env::var("CLOUDLEAF_DEFINITION_SHA256").unwrap();
        let temp = DefinitionTemp::new();
        temp.enable(&source, &sha256);
        let state = Rc::new(UiState {
            self_drawn: true,
            ..UiState::default()
        });
        let (host, context, _) = candidate_fixture(&state);
        let chosen = host
            .engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('i')))
            .frame;
        assert_eq!(chosen.candidates[0].text, "你");
        let mut ui = CandidateUi::new(host.clone(), context, chosen.clone()).unwrap();
        temp.show(&ui);
        let result = observe_definition(&ui);
        assert!(
            result.contains("ResearchOnly") && result.contains("词性") && result.contains("来源")
        );
        assert_eq!(host.engine.borrow().frame(), chosen);
        ui.view
            .set_presentation(super::super::session::CandidatePresentation {
                annotations: false,
                definitions: false,
                definition_generation: 1,
            });
        assert!(ui.view.details.borrow().is_none());
        assert!(!ui.view.has_definition_action());
        assert!(ui.view.toggle_details().is_err());
        ui.view
            .set_presentation(super::super::session::CandidatePresentation {
                annotations: true,
                definitions: true,
                definition_generation: 2,
            });
        assert!(ui.view.has_definition_action());
        temp.show(&ui);
        let changed = host
            .engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('h')))
            .frame;
        ui.view.shown.set(false);
        ui.update(changed, RECT::default()).unwrap();
        assert!(ui.view.details.borrow().is_none());
    }

    #[test]
    fn round41_definition_resource_change_invalidates_previous_accessible_content() {
        let state = Rc::new(UiState {
            self_drawn: true,
            ..UiState::default()
        });
        let (host, context, frame) = candidate_fixture(&state);
        let ui = CandidateUi::new(host.clone(), context, frame.clone()).unwrap();
        *ui.view.details.borrow_mut() = Some(Details {
            revision: frame.revision,
            source: host.engine.borrow().translation_source_identity(None),
            task: None,
            text: "先前资源的释义".into(),
            scroll: 0,
        });
        ui.view
            .set_presentation(super::super::session::CandidatePresentation {
                definition_generation: 1,
                ..ui.view.presentation.get()
            });
        assert!(ui.view.details.borrow().is_none());
        assert!(ui.view.has_definition_action());
        assert_eq!(*ui.view.frame.borrow(), frame);
    }

    #[derive(Default)]
    struct UiState {
        begun: Cell<u32>,
        ended: Cell<u32>,
        fail_begin: Cell<bool>,
        fail_end: Cell<bool>,
        self_drawn: bool,
        element: RefCell<Option<ITfUIElement>>,
    }
    #[implement(ITfThreadMgr, ITfUIElementMgr, Agile = false)]
    struct UiManager {
        state: Rc<UiState>,
    }
    impl ITfThreadMgr_Impl for UiManager_Impl {
        fn Activate(&self) -> Result<u32> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn Deactivate(&self) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn CreateDocumentMgr(&self) -> Result<ITfDocumentMgr> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn EnumDocumentMgrs(&self) -> Result<IEnumTfDocumentMgrs> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetFocus(&self) -> Result<ITfDocumentMgr> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn SetFocus(&self, _focus: Ref<ITfDocumentMgr>) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn AssociateFocus(
            &self,
            _window: HWND,
            _focus: Ref<ITfDocumentMgr>,
        ) -> Result<ITfDocumentMgr> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn IsThreadFocus(&self) -> Result<windows_core::BOOL> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetFunctionProvider(&self, _id: *const GUID) -> Result<ITfFunctionProvider> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn EnumFunctionProviders(&self) -> Result<IEnumTfFunctionProviders> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetGlobalCompartment(&self) -> Result<ITfCompartmentMgr> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }
    impl ITfUIElementMgr_Impl for UiManager_Impl {
        fn BeginUIElement(
            &self,
            element: Ref<ITfUIElement>,
            show: *mut windows_core::BOOL,
            id: *mut u32,
        ) -> Result<()> {
            self.state.begun.set(self.state.begun.get() + 1);
            if self.state.fail_begin.get() {
                return Err(Error::from_hresult(E_FAIL));
            }
            *self.state.element.borrow_mut() = Some(element.as_ref().unwrap().clone());
            // 安全：生产构造函数提供有效的输出地址，测试不显示或激活窗口。
            unsafe {
                *show = self.state.self_drawn.into();
                *id = 91;
            }
            Ok(())
        }
        fn UpdateUIElement(&self, id: u32) -> Result<()> {
            assert_eq!(id, 91);
            Ok(())
        }
        fn EndUIElement(&self, id: u32) -> Result<()> {
            assert_eq!(id, 91);
            self.state.ended.set(self.state.ended.get() + 1);
            if self.state.fail_end.get() {
                return Err(Error::from_hresult(E_FAIL));
            }
            self.state.element.borrow_mut().take();
            Ok(())
        }
        fn GetUIElement(&self, _id: u32) -> Result<ITfUIElement> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn EnumUIElements(&self) -> Result<IEnumTfUIElements> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }
    fn candidate_fixture(state: &Rc<UiState>) -> (Shared, ITfContext, InputFrame) {
        let host = super::super::session::tests::host(0, false);
        host.engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('n')));
        let manager: ITfThreadMgr = UiManager {
            state: state.clone(),
        }
        .into();
        *host.manager.borrow_mut() = Some(manager);
        let context = host.context.borrow().clone().unwrap();
        let frame = host.engine.borrow().frame();
        (host, context, frame)
    }

    pub(crate) fn install_application_host_for_test(
        host: &Shared,
    ) -> impl Fn() -> ITfCandidateListUIElementBehavior {
        let state = Rc::new(UiState::default());
        let manager: ITfThreadMgr = UiManager {
            state: state.clone(),
        }
        .into();
        *host.manager.borrow_mut() = Some(manager);
        move || state.element.borrow().as_ref().unwrap().cast().unwrap()
    }

    #[test]
    fn externally_destroyed_candidate_releases_class_and_ends_element_once() {
        for _ in 0..20 {
            let state = Rc::new(UiState::default());
            let (host, context, frame) = candidate_fixture(&state);
            let mut ui = CandidateUi::new(host.clone(), context, frame.clone()).unwrap();
            let weak = Rc::downgrade(&ui.view);
            let window = ui.view.window.get();
            let class = ui.class.clone();
            let instance = ui.instance;
            // 安全：销毁测试创建且从未显示的真实 Win32 窗口，模拟系统提前销毁。
            unsafe {
                DestroyWindow(window).unwrap();
            }
            assert!(ui.view.window.get().is_invalid());
            assert!(ui.update(frame, RECT::default()).is_err());
            ui.close();
            ui.close();
            assert_eq!(state.ended.get(), 1);
            // 安全：独占窗口类应已注销，查询失败不更改系统配置。
            assert!(
                unsafe {
                    GetClassInfoW(
                        Some(instance),
                        PCWSTR(class.as_ptr()),
                        &mut WNDCLASSW::default(),
                    )
                }
                .is_err()
            );
            drop(ui);
            assert_eq!(state.ended.get(), 1);
            assert!(state.element.borrow().is_none());
            assert!(weak.upgrade().is_none());
        }
    }

    #[test]
    fn end_element_failure_does_not_keep_native_window_or_class_alive() {
        let state = Rc::new(UiState::default());
        state.fail_end.set(true);
        let (host, context, frame) = candidate_fixture(&state);
        let mut ui = CandidateUi::new(host.clone(), context, frame).unwrap();
        let weak = Rc::downgrade(&ui.view);
        let window = ui.view.window.get();
        let class = ui.class.clone();
        let instance = ui.instance;
        ui.close();
        ui.close();
        // 安全：查询本测试窗口及类，不销毁其他应用资源。
        assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
        assert!(
            unsafe {
                GetClassInfoW(
                    Some(instance),
                    PCWSTR(class.as_ptr()),
                    &mut WNDCLASSW::default(),
                )
            }
            .is_err()
        );
        drop(ui);
        assert_eq!(state.ended.get(), 1);
        // 宿主拒绝注销并保留 element 时仍持有租约；显式释放后才可释放 View。
        assert!(weak.upgrade().is_some());
        state.element.borrow_mut().take();
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn failed_begin_or_class_registration_balances_only_successful_begin() {
        let state = Rc::new(UiState::default());
        state.fail_begin.set(true);
        let (host, context, frame) = candidate_fixture(&state);
        assert!(CandidateUi::new(host.clone(), context.clone(), frame.clone()).is_err());
        assert_eq!(state.ended.get(), 0);
        state.fail_begin.set(false);
        // 安全：预占本测试的同名类，使生产注册失败；失败清理不能注销别人的类。
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None).unwrap() }.0);
        let class: Vec<u16> = format!("CloudleafCandidate_{}_91", host.owner)
            .encode_utf16()
            .chain([0])
            .collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassW(&wc) }, 0);
        let failed = CandidateUi::new(host, context, frame).is_err();
        let retained = unsafe {
            GetClassInfoW(
                Some(instance),
                PCWSTR(class.as_ptr()),
                &mut WNDCLASSW::default(),
            )
        }
        .is_ok();
        unsafe {
            UnregisterClassW(PCWSTR(class.as_ptr()), Some(instance)).unwrap();
        }
        assert!(failed);
        assert!(retained);
        assert_eq!(state.begun.get(), 2);
        assert_eq!(state.ended.get(), 1);
        assert!(state.element.borrow().is_none());
    }
    #[test]
    fn application_owned_ui_can_query_page_count_before_allocating_indices() {
        let host = super::super::session::tests::host(0, false);
        host.engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('n')));
        host.engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('i')));
        let frame = host.engine.borrow().frame();
        let pages = frame.candidates.len().div_ceil(frame.page_size) as u32;
        assert!(pages > 1);
        let view = Rc::new(View {
            _lease: super::super::service::Lease::new(),
            host: Rc::downgrade(&host),
            context: host.context.borrow().clone(),
            local_select: None,
            epoch: host.epoch.get(),
            frame: RefCell::new(frame),
            literal: RefCell::new(None),
            selected: Cell::new(0),
            explicit_selection: Cell::new(None),
            application_drawn: Cell::new(true),
            closed: Cell::new(false),
            shown: Cell::new(false),
            window: Cell::new(HWND::default()),
            geometry: Cell::new(Geometry::new(Geometry::DEFAULT_DPI)),
            accessible: accessibility::State::default(),
            anchor: Cell::new(None),
            details: RefCell::new(None),
            presentation: Cell::new(host.candidate_presentation.get()),
        });
        let element: ITfCandidateListUIElementBehavior = Element { view }.into();
        let mut count = 0;
        // 安全：count 和分配后的索引数组均由本测试持有；首次合法 NULL 查询必须成功。
        unsafe {
            let list: ITfCandidateListUIElement = element.cast().unwrap();
            (list.vtable().GetPageIndex)(list.as_raw(), std::ptr::null_mut(), 0, &mut count)
                .ok()
                .unwrap();
            assert_eq!(count, pages);
            let mut indices = vec![0; count as usize];
            element.GetPageIndex(&mut indices, &mut count).unwrap();
            assert_eq!(indices, (0..pages).map(|n| n * 5).collect::<Vec<_>>());
            assert!(element.GetPageIndex(&mut [], &mut count).is_err());
        }
    }

    #[test]
    fn round39_application_list_displays_original_action_and_keeps_own_window_hidden() {
        let state = Rc::new(UiState::default());
        let (host, context, frame) = candidate_fixture(&state);
        let mut ui = CandidateUi::new(host.clone(), context, frame.clone()).unwrap();
        let element = state.element.borrow().as_ref().unwrap().clone();
        let list: ITfCandidateListUIElementBehavior = element.cast().unwrap();
        ui.update(frame.clone(), RECT::default()).unwrap();
        let literal_index = frame.candidates.len() as u32;
        // 安全：测试宿主接管候选绘制，只对本模块创建的隐藏窗口检查消息效果。
        unsafe {
            assert_eq!(list.GetCount().unwrap(), literal_index + 1);
            for (index, row) in frame.candidates.iter().enumerate() {
                assert_eq!(list.GetString(index as u32).unwrap().to_string(), row.text);
            }
            assert_eq!(
                list.GetString(literal_index).unwrap().to_string(),
                "提交原文：n"
            );
            let mut page_indices = vec![0; (literal_index as usize + 1).div_ceil(frame.page_size)];
            let mut pages = 0;
            list.GetPageIndex(&mut page_indices, &mut pages).unwrap();
            assert_eq!(pages as usize, page_indices.len());
            list.SetPageIndex(&page_indices).unwrap();
            list.SetSelection(literal_index).unwrap();
            assert_eq!(list.GetSelection().unwrap(), literal_index);
            assert_eq!(
                list.GetCurrentPage().unwrap(),
                literal_index / frame.page_size as u32
            );
            element.Show(true).unwrap();
            assert!(!element.IsShown().unwrap().as_bool());
            let window = ui.view.window.get();
            assert!(!IsWindowVisible(window).as_bool());
            assert_ne!(
                GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_NOACTIVATE.0 as isize,
                0
            );
            assert_eq!(
                SendMessageW(window, WM_MOUSEACTIVATE, None, None).0,
                MA_NOACTIVATE as isize
            );
        }
    }

    #[test]
    fn round39_closed_application_element_rejects_callbacks_in_the_same_epoch() {
        let state = Rc::new(UiState::default());
        let (host, context, frame) = candidate_fixture(&state);
        let epoch = host.epoch.get();
        let mut ui = CandidateUi::new(host.clone(), context, frame).unwrap();
        let element: ITfCandidateListUIElementBehavior =
            state.element.borrow().as_ref().unwrap().cast().unwrap();
        ui.close();
        assert_eq!(host.epoch.get(), epoch);
        // 安全：持有 COM 强引用，模拟应用在 EndUIElement 后继续调用该对象。
        unsafe {
            assert!(element.GetCount().is_err());
            assert!(element.SetSelection(0).is_err());
            assert!(element.Finalize().is_err());
            assert!(element.Abort().is_err());
        }
    }

    #[test]
    fn round39_dpi_and_secondary_monitor_share_the_paint_and_hit_geometry() {
        let geometry = Geometry::new(144);
        let work = RECT {
            left: -1920,
            top: -1100,
            right: 0,
            bottom: -24,
        };
        let anchor = RECT {
            left: -100,
            top: -83,
            right: -90,
            bottom: -57,
        };
        let placement = geometry.place(anchor, 6, Some(work));
        assert_eq!(
            placement,
            RECT {
                left: -540,
                top: -365,
                right: 0,
                bottom: -83
            }
        );
        assert_eq!(
            geometry.row_bounds(0, 540),
            RECT {
                left: 12,
                top: 6,
                right: 528,
                bottom: 51
            }
        );
        assert_eq!(
            geometry.row_bounds(5, 540),
            RECT {
                left: 12,
                top: 231,
                right: 528,
                bottom: 276
            }
        );
        let below = geometry.place(
            RECT {
                top: -900,
                bottom: -880,
                ..anchor
            },
            2,
            Some(work),
        );
        assert_eq!(below.top, -880);
        assert_eq!(below.bottom, -778);
        let tiny_work = RECT {
            left: -90,
            top: -70,
            right: -8,
            bottom: -40,
        };
        assert_eq!(geometry.place(anchor, 6, Some(tiny_work)), tiny_work);
    }

    #[test]
    fn candidate_hit_test_rejects_padding_and_unpainted_rows() {
        let state = Rc::new(UiState::default());
        let (host, context, _) = candidate_fixture(&state);
        host.engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('i')));
        let before = host.engine.borrow().frame();
        assert!(before.candidates.len() > before.page_size);
        assert_eq!(before.page_size, 5);
        let mut ui = CandidateUi::new(host.clone(), context, before.clone()).unwrap();
        ui.update(before.clone(), RECT::default()).unwrap();
        let window = ui.view.window.get();
        // pbShow为false，真实窗口始终隐藏；消息直接调用生产window_proc。
        assert!(!unsafe { IsWindowVisible(window) }.as_bool());
        for y in [154i16, 0, -1] {
            let packed = (10u32 | ((y as u16 as u32) << 16)) as isize;
            unsafe {
                SendMessageW(window, WM_LBUTTONUP, Some(WPARAM(0)), Some(LPARAM(packed)));
            }
            assert_eq!(ui.view.selected.get(), 0, "边距不得选中隐藏候选：y={y}");
            assert_eq!(host.engine.borrow().frame(), before);
            assert!(host.engine.borrow().failed_commit().is_none());
        }
        ui.close();
        assert_eq!(state.ended.get(), 1);
    }

    #[test]
    fn candidate_hit_test_rejects_horizontal_margin_but_keeps_real_rows() {
        let state = Rc::new(UiState::default());
        let (host, context, _) = candidate_fixture(&state);
        host.engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Char('i')));
        let before = host.engine.borrow().frame();
        assert!(before.candidates.len() > before.page_size);
        let mut ui = CandidateUi::new(host.clone(), context, before.clone()).unwrap();
        ui.update(before.clone(), RECT::default()).unwrap();
        let window = ui.view.window.get();
        assert!(!unsafe { IsWindowVisible(window) }.as_bool());
        for x in [4i16, 352, 359] {
            let packed = (x as u16 as u32 | (40u32 << 16)) as isize;
            unsafe {
                SendMessageW(window, WM_LBUTTONUP, Some(WPARAM(0)), Some(LPARAM(packed)));
            }
            assert_eq!(ui.view.selected.get(), 0, "横向边距不得选择：x={x}");
            assert_eq!(host.engine.borrow().frame(), before);
        }
        // 可见第二行仍进入相同Finalize路径；旧故障宿主拒锁，核心保持原文。
        unsafe {
            SendMessageW(
                window,
                WM_LBUTTONUP,
                Some(WPARAM(0)),
                Some(LPARAM(10 | (40 << 16))),
            );
        }
        assert_eq!(ui.view.selected.get(), 1);
        assert_eq!(host.engine.borrow().frame(), before);
        ui.close();
        assert_eq!(state.ended.get(), 1);
    }

    #[test]
    fn round14_search_frame_candidate_ui_keeps_order_pages_and_rejects_stale_finalize() {
        let state = Rc::new(UiState::default());
        let host = super::super::session::tests::sentence_host(0, false);
        for ch in "nihao".chars() {
            host.engine
                .borrow_mut()
                .handle(InputEvent::Key(Key::Char(ch)));
        }
        let first = host.engine.borrow().frame();
        assert_eq!(first.candidates.len(), 5);
        assert_eq!(first.candidates[0].text, "你好");
        let manager: ITfThreadMgr = UiManager {
            state: state.clone(),
        }
        .into();
        *host.manager.borrow_mut() = Some(manager);
        let context = host.context.borrow().clone().unwrap();
        let mut ui = CandidateUi::new(host.clone(), context, first.clone()).unwrap();
        ui.update(first.clone(), RECT::default()).unwrap();
        let element: ITfCandidateListUIElementBehavior =
            state.element.borrow().as_ref().unwrap().cast().unwrap();
        // 原生COM列表消费生产搜索frame，pbShow=false，不显示或激活窗口。
        unsafe {
            assert!(!IsWindowVisible(ui.view.window.get()).as_bool());
            assert_eq!(
                element.GetCount().unwrap(),
                first.candidates.len() as u32 + 1
            );
            assert_eq!(
                element.GetSelection().unwrap(),
                first.highlighted.unwrap() as u32
            );
            for (index, expected) in first.candidates.iter().enumerate() {
                assert_eq!(
                    element.GetString(index as u32).unwrap().to_string(),
                    expected.text
                );
            }
        }
        let paged = host
            .engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::PageDown))
            .frame;
        assert_eq!(paged.page_start, 2);
        ui.update(paged.clone(), RECT::default()).unwrap();
        unsafe {
            assert_eq!(
                element.GetSelection().unwrap(),
                paged.highlighted.unwrap() as u32
            );
            assert_eq!(element.GetCurrentPage().unwrap(), 1);
            let mut indices = [0u32; 3];
            let mut count = 0;
            element.GetPageIndex(&mut indices, &mut count).unwrap();
            assert_eq!(count, 3);
            assert_eq!(indices, [0, 2, 4]);
        }
        assert_eq!(ui.view.frame.borrow().candidates, paged.candidates);
        let changed = host
            .engine
            .borrow_mut()
            .handle(InputEvent::Key(Key::Left))
            .frame;
        assert_ne!(changed.revision, paged.revision);
        let stale = host.engine.borrow_mut().select_candidate(
            paged.revision,
            &paged.candidates[paged.highlighted.unwrap()].id,
        );
        assert_eq!(
            stale.error.unwrap().code,
            cloudleaf_types::ErrorCode::StaleCandidate
        );
        assert!(stale.commit.is_none());
        // 此假context拒同步锁；真实Finalize必须失败且不能提交UI缓存文字。
        assert!(unsafe { element.Finalize() }.is_err());
        assert_eq!(host.engine.borrow().frame(), changed);
        assert_eq!(ui.view.frame.borrow().revision, paged.revision);
        ui.close();
        assert_eq!(state.ended.get(), 1);
    }
}
