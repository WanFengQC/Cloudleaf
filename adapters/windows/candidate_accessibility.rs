//! 云笺自绘候选的 MSAA 客户对象。应用代绘仍使用其自己的可访问性树。
use super::{View, boundary, footer_row};
use crate::native::service;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::ClientToScreen,
    System::{
        Com::{DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch, IDispatch_Impl, ITypeInfo},
        Ole::LoadRegTypeLib,
        Variant::{VARIANT, VT_I4},
    },
    UI::{Accessibility::*, WindowsAndMessaging::*},
};
use windows_core::{BSTR, Error, GUID, IUnknownImpl, Interface, PCWSTR, Result, implement};

const MAX_OBJECTS: usize = 128;
static OBJECTS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
pub(super) struct State {
    visible: Cell<bool>,
    generation: Cell<u64>,
    cached: RefCell<Option<IAccessible>>,
}

impl State {
    pub(super) fn invalidate(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.cached.borrow_mut().take();
    }

    pub(super) fn show(&self, visible: bool) {
        if self.visible.replace(visible) && !visible {
            self.invalidate();
        }
    }

    pub(super) fn refresh(&self, window: HWND, selection: i32) {
        if self.visible.get() {
            // 安全：窗口仍归调用方所有；通知选中而非键盘焦点。
            unsafe {
                NotifyWinEvent(EVENT_OBJECT_REORDER, window, OBJID_CLIENT.0, 0);
                if selection > 0 {
                    NotifyWinEvent(EVENT_OBJECT_SELECTION, window, OBJID_CLIENT.0, selection);
                }
            }
        }
    }

    pub(super) fn description_changed(&self, view: &View) {
        if self.visible.get() {
            // 安全：只通知当前候选窗口的释义按钮，内容通过已绑定的 COM 对象读取。
            unsafe {
                NotifyWinEvent(
                    EVENT_OBJECT_DESCRIPTIONCHANGE,
                    view.window.get(),
                    OBJID_CLIENT.0,
                    child_count(view),
                );
            }
        }
    }

    pub(super) fn client(&self, view: &Rc<View>, token: WPARAM) -> Result<LRESULT> {
        if !self.visible.get() || view.application_drawn.get() || !view.shown.get() {
            return Ok(LRESULT(0));
        }
        view.valid()?;
        let prior = self.cached.borrow().clone();
        let object = match prior {
            Some(object) => object,
            None => {
                let slot = ObjectSlot::acquire()?;
                let object: IAccessible = Object {
                    view: Rc::downgrade(view),
                    generation: self.generation.get(),
                    _slot: slot,
                    _lease: service::Lease::new(),
                }
                .into();
                *self.cached.borrow_mut() = Some(object.clone());
                object
            }
        };
        // 安全：对象在调用期间存活；OLE 负责将取得的接口按 STA 规则封送给客户端。
        Ok(unsafe { LresultFromObject(&IAccessible::IID, token, &object) })
    }
}

struct ObjectSlot;

impl ObjectSlot {
    fn acquire() -> Result<Self> {
        OBJECTS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |live| {
                (live < MAX_OBJECTS).then_some(live + 1)
            })
            .map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
        Ok(Self)
    }
}

impl Drop for ObjectSlot {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[implement(IAccessible, Agile = false)]
struct Object {
    view: Weak<View>,
    generation: u64,
    _slot: ObjectSlot,
    _lease: service::Lease,
}

#[derive(Clone, Copy)]
enum Row {
    List,
    Candidate(usize),
    Original,
    Definition,
}

fn visible_children(view: &View) -> usize {
    let frame = view.frame.borrow();
    frame
        .candidates
        .len()
        .saturating_sub(frame.page_start)
        .min(frame.page_size)
}

pub(super) fn selection(view: &View) -> i32 {
    let selected = view.selected.get();
    let first = view.frame.borrow().page_start;
    selected
        .checked_sub(first)
        .filter(|&row| row < visible_children(view))
        .map_or(0, |row| (row + 1) as i32)
}

fn child_count(view: &View) -> i32 {
    (visible_children(view)
        + usize::from(view.literal.borrow().is_some())
        + usize::from(view.has_definition_action())) as i32
}

fn child_id(child: &VARIANT) -> Result<i32> {
    // 安全：只在 VT_I4 标记匹配时读取有符号子项 ID。
    let raw = unsafe { &child.Anonymous.Anonymous };
    if raw.vt != VT_I4 {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    Ok(unsafe { raw.Anonymous.lVal })
}

fn row(view: &View, child: &VARIANT) -> Result<Row> {
    let id = child_id(child)?;
    if id == 0 {
        return Ok(Row::List);
    }
    if id < 0 {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let index = (id - 1) as usize;
    if index < visible_children(view) {
        Ok(Row::Candidate(index))
    } else if index == visible_children(view) && view.literal.borrow().is_some() {
        Ok(Row::Original)
    } else if id == child_count(view) && view.has_definition_action() {
        Ok(Row::Definition)
    } else {
        Err(Error::from_hresult(E_INVALIDARG))
    }
}

fn index(view: &View, local: usize) -> usize {
    view.frame.borrow().page_start + local
}

impl Object_Impl {
    fn on_view<T>(&self, action: impl FnOnce(&View) -> Result<T>) -> Result<T> {
        boundary(|| {
            let view = self
                .view
                .upgrade()
                .ok_or_else(|| Error::from_hresult(CO_E_OBJNOTCONNECTED))?;
            view.valid()?;
            if !view.accessible.visible.get()
                || !view.shown.get()
                || view.application_drawn.get()
                || view.window.get().is_invalid()
                || self.generation != view.accessible.generation.get()
            {
                return Err(Error::from_hresult(CO_E_OBJNOTCONNECTED));
            }
            action(&view)
        })
    }

    fn type_info(&self, locale: u32) -> Result<ITypeInfo> {
        self.on_view(|_| {
            // 安全：使用 Windows 自带对象的类型描述，由 OLE 处理自动化调用的参数封送。
            unsafe {
                LoadRegTypeLib(&LIBID_Accessibility, 1, 1, locale)?
                    .GetTypeInfoOfGuid(&IAccessible::IID)
            }
        })
    }
}

fn bounds(view: &View, row: Row) -> Result<RECT> {
    let window = view.window.get();
    let mut rect = RECT::default();
    // 安全：只读取当前窗口与现用行几何，不访问宿主文档。
    unsafe {
        if let Row::List = row {
            GetWindowRect(window, &mut rect)?;
            return Ok(rect);
        }
        GetClientRect(window, &mut rect)?;
        let row = match row {
            Row::Candidate(row) => row,
            Row::Original => footer_row(&view.frame.borrow()),
            Row::Definition => view.definition_row(),
            Row::List => unreachable!(),
        };
        let mut item = view.geometry.get().row_bounds(row, rect.right);
        item.bottom = item.bottom.min(rect.bottom);
        if item.top >= item.bottom || item.left >= item.right {
            return Err(Error::from_hresult(E_FAIL));
        }
        let mut origin = POINT::default();
        ClientToScreen(window, &mut origin).ok()?;
        item.left += origin.x;
        item.right += origin.x;
        item.top += origin.y;
        item.bottom += origin.y;
        Ok(item)
    }
}

impl IDispatch_Impl for Object_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        self.on_view(|_| Ok(1))
    }

    fn GetTypeInfo(&self, index: u32, locale: u32) -> Result<ITypeInfo> {
        if index != 0 {
            return Err(Error::from_hresult(DISP_E_BADINDEX));
        }
        self.type_info(locale)
    }

    fn GetIDsOfNames(
        &self,
        interface: *const GUID,
        names: *const PCWSTR,
        count: u32,
        locale: u32,
        output: *mut i32,
    ) -> Result<()> {
        if interface.is_null() || names.is_null() || output.is_null() || count == 0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // 安全：COM 调用方按 IDispatch 契约提供 GUID、有效名称数组及对应的输出数组。
        unsafe {
            if *interface != GUID::zeroed() {
                return Err(Error::from_hresult(DISP_E_UNKNOWNINTERFACE));
            }
            self.type_info(locale)?.GetIDsOfNames(names, count, output)
        }
    }

    fn Invoke(
        &self,
        id: i32,
        interface: *const GUID,
        locale: u32,
        flags: DISPATCH_FLAGS,
        args: *const DISPPARAMS,
        result: *mut VARIANT,
        exception: *mut EXCEPINFO,
        error: *mut u32,
    ) -> Result<()> {
        if interface.is_null() || args.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // 安全：把 COM 约定缓冲交给系统类型描述，调用仍指向当前接口的同一事务。
        unsafe {
            if *interface != GUID::zeroed() {
                return Err(Error::from_hresult(DISP_E_UNKNOWNINTERFACE));
            }
            let object: IAccessible = self.to_interface();
            let mut args = *args;
            self.type_info(locale)?.Invoke(
                object.as_raw(),
                id,
                flags,
                &mut args,
                result,
                exception,
                error,
            )
        }
    }
}

impl IAccessible_Impl for Object_Impl {
    fn accParent(&self) -> Result<IDispatch> {
        self.on_view(|view| {
            let mut raw = std::ptr::null_mut();
            // 安全：Windows 自己提供窗口边框对象，使用 OBJID_WINDOW 避免递归取得 OBJID_CLIENT。
            unsafe {
                CreateStdAccessibleObject(
                    view.window.get(),
                    OBJID_WINDOW.0,
                    &IDispatch::IID,
                    &mut raw,
                )?;
                Ok(IDispatch::from_raw(raw))
            }
        })
    }

    fn accChildCount(&self) -> Result<i32> {
        self.on_view(|view| Ok(child_count(view)))
    }

    fn get_accChild(&self, child: &VARIANT) -> Result<IDispatch> {
        self.on_view(|view| {
            row(view, child)?;
            // 简单子项共享此 IAccessible；没有单独的子对象需要调用方持有。
            Err(Error::from_hresult(S_FALSE))
        })
    }

    fn get_accName(&self, child: &VARIANT) -> Result<BSTR> {
        self.on_view(|view| match row(view, child)? {
            Row::List => Ok(BSTR::from("云笺候选")),
            Row::Candidate(local) => Ok(BSTR::from(
                view.frame.borrow().candidates[index(view, local)]
                    .text
                    .as_str(),
            )),
            Row::Original => Ok(BSTR::from("提交原文")),
            Row::Definition => Ok(BSTR::from("候选释义")),
        })
    }

    fn get_accDescription(&self, child: &VARIANT) -> Result<BSTR> {
        self.on_view(|view| match row(view, child)? {
            Row::List => {
                let frame = view.frame.borrow();
                let size = frame.page_size.max(1);
                let current = frame.page_start / size + 1;
                let total = frame.candidates.len().div_ceil(size).max(1);
                Ok(BSTR::from(format!("第 {current} 页，共 {total} 页")))
            }
            Row::Candidate(local) => {
                if !view.presentation.get().annotations {
                    return Ok(BSTR::new());
                }
                let frame = view.frame.borrow();
                let candidate = &frame.candidates[frame.page_start + local];
                let source = format!("来源：{}", candidate.source);
                Ok(BSTR::from(candidate.annotation.as_ref().map_or_else(
                    || source.clone(),
                    |annotation| format!("{annotation}。{source}"),
                )))
            }
            Row::Original => Ok(BSTR::from("提交当前组合的原文")),
            Row::Definition => Ok(BSTR::from(
                view.details
                    .borrow()
                    .as_ref()
                    .map_or("查看高亮候选释义", |detail| detail.text.as_str()),
            )),
        })
    }

    fn get_accRole(&self, child: &VARIANT) -> Result<VARIANT> {
        self.on_view(|view| {
            let role = match row(view, child)? {
                Row::List => ROLE_SYSTEM_LIST,
                Row::Candidate(_) => ROLE_SYSTEM_LISTITEM,
                Row::Original | Row::Definition => ROLE_SYSTEM_PUSHBUTTON,
            };
            Ok(VARIANT::from(role as i32))
        })
    }

    fn get_accState(&self, child: &VARIANT) -> Result<VARIANT> {
        self.on_view(|view| {
            let state = match row(view, child)? {
                Row::List | Row::Original | Row::Definition => 0,
                Row::Candidate(local) => {
                    STATE_SYSTEM_SELECTABLE
                        | if view.selected.get() == index(view, local) {
                            STATE_SYSTEM_SELECTED
                        } else {
                            0
                        }
                }
            };
            Ok(VARIANT::from(state as i32))
        })
    }

    fn accFocus(&self) -> Result<VARIANT> {
        self.on_view(|_| Ok(VARIANT::default()))
    }

    fn accSelection(&self) -> Result<VARIANT> {
        self.on_view(|view| {
            let id = selection(view);
            Ok(if id > 0 {
                VARIANT::from(id)
            } else {
                VARIANT::default()
            })
        })
    }

    fn get_accDefaultAction(&self, child: &VARIANT) -> Result<BSTR> {
        self.on_view(|view| match row(view, child)? {
            Row::Candidate(_) => Ok(BSTR::from("选择并提交")),
            Row::Original => Ok(BSTR::from("提交原文")),
            Row::Definition => Ok(BSTR::from(if view.details.borrow().is_some() {
                "关闭释义"
            } else {
                "查看高亮候选释义"
            })),
            Row::List => Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND)),
        })
    }

    fn accDoDefaultAction(&self, child: &VARIANT) -> Result<()> {
        self.on_view(|view| match row(view, child)? {
            Row::Candidate(local) => view.finalize(index(view, local)),
            Row::Original => view.finalize_literal(),
            Row::Definition => view.toggle_details(),
            Row::List => Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND)),
        })
    }

    fn accLocation(
        &self,
        x: *mut i32,
        y: *mut i32,
        width: *mut i32,
        height: *mut i32,
        child: &VARIANT,
    ) -> Result<()> {
        if [x, y, width, height].iter().any(|value| value.is_null()) {
            return Err(Error::from_hresult(E_POINTER));
        }
        self.on_view(|view| {
            let rect = bounds(view, row(view, child)?)?;
            // 安全：非空输出指针由 COM 调用者按接口约定分配。
            unsafe {
                *x = rect.left;
                *y = rect.top;
                *width = rect.right - rect.left;
                *height = rect.bottom - rect.top;
            }
            Ok(())
        })
    }

    fn accHitTest(&self, x: i32, y: i32) -> Result<VARIANT> {
        self.on_view(|view| {
            let contains = |rect: RECT| {
                (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
            };
            if !contains(bounds(view, Row::List)?) {
                return Ok(VARIANT::default());
            }
            for child in 1..=child_count(view) {
                let id = VARIANT::from(child);
                if bounds(view, row(view, &id)?).is_ok_and(contains) {
                    return Ok(id);
                }
            }
            Ok(VARIANT::from(0_i32))
        })
    }

    fn accNavigate(&self, direction: i32, start: &VARIANT) -> Result<VARIANT> {
        self.on_view(|view| {
            let count = child_count(view);
            let current = child_id(start)?;
            let first = matches!(row(view, start)?, Row::List);
            let target = match (direction as u32, first) {
                (NAVDIR_FIRSTCHILD, true) => 1,
                (NAVDIR_LASTCHILD, true) => count,
                (NAVDIR_NEXT | NAVDIR_DOWN, false) => current + 1,
                (NAVDIR_PREVIOUS | NAVDIR_UP, false) => current - 1,
                _ => return Ok(VARIANT::default()),
            };
            Ok(if (1..=count).contains(&target) {
                VARIANT::from(target)
            } else {
                VARIANT::default()
            })
        })
    }

    fn get_accValue(&self, _: &VARIANT) -> Result<BSTR> {
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }

    fn get_accHelp(&self, _: &VARIANT) -> Result<BSTR> {
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }

    fn get_accHelpTopic(&self, _: *mut BSTR, _: &VARIANT) -> Result<i32> {
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }

    fn get_accKeyboardShortcut(&self, _: &VARIANT) -> Result<BSTR> {
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }

    fn accSelect(&self, _flags: i32, _: &VARIANT) -> Result<()> {
        // 读屏导航不等于确认上屏；只有明确调用默认动作才执行事务。
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }

    fn put_accName(&self, _: &VARIANT, _: &BSTR) -> Result<()> {
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }

    fn put_accValue(&self, _: &VARIANT, _: &BSTR) -> Result<()> {
        Err(Error::from_hresult(DISP_E_MEMBERNOTFOUND))
    }
}
