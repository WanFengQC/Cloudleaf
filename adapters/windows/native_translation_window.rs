//! 同线程预览使用不激活的有主窗口，输入焦点保留在文档。
use super::{Command, Host};
use cloudleaf_translation_ipc::Direction;
use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::Mutex,
};
use windows::Win32::{
    Foundation::{
        ERROR_CLASS_DOES_NOT_EXIST, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
    },
    Graphics::Gdi::{COLOR_WINDOW, HBRUSH},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};
use windows_core::{Error, PCWSTR, Result, w};

const SEND: usize = 1;
const ACK: usize = 2;
const CONFIRM: usize = 3;
const COPY: usize = 4;
const CANCEL: usize = 5;
const STATUS: i32 = 6;
const SOURCE: i32 = 7;
const OUTPUT: i32 = 8;
type ClassLease = (Vec<u16>, usize, crate::native::service::Lease);
static RETIRED_CLASSES: Mutex<Vec<ClassLease>> = Mutex::new(Vec::new());

pub(in crate::native) fn reap_preview_classes() {
    if let Ok(mut classes) = RETIRED_CLASSES.try_lock() {
        // 安全：仅处理自己已关闭的窗口类，持有原模块租约直到系统接受注销。
        classes.retain(|(class, instance, _lease)| unsafe {
            UnregisterClassW(PCWSTR(class.as_ptr()), Some(HINSTANCE(*instance as *mut _))).is_err()
                && GetLastError() != ERROR_CLASS_DOES_NOT_EXIST
        });
    }
}

pub(super) struct Preview {
    window: Cell<HWND>,
    host: Weak<Host>,
    class: Vec<u16>,
    instance: HINSTANCE,
    lease: Option<crate::native::service::Lease>,
    closing: Cell<bool>,
}

impl Preview {
    pub fn create(host: Weak<Host>, owner: HWND, direction: Direction) -> Result<Rc<Self>> {
        reap_preview_classes();
        let class = wide(&format!(
            "CloudleafNativeTranslation_{:x}",
            owner.0 as usize
        ));
        // 安全：同 STA 注册和创建窗口，窗口回调由模块租约保护。
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: PCWSTR(class.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                return Err(Error::from_thread());
            }
            let panel = Rc::new(Self {
                window: Cell::new(HWND::default()),
                host,
                class,
                instance,
                lease: Some(crate::native::service::Lease::new()),
                closing: Cell::new(false),
            });
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                PCWSTR(panel.class.as_ptr()),
                match direction {
                    Direction::ZhEn => w!("云笺翻译 · 中译英"),
                    Direction::EnZh => w!("云笺翻译 · 英译中"),
                },
                WS_POPUP | WS_CAPTION | WS_SYSMENU,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                660,
                502,
                Some(owner),
                None,
                Some(instance),
                Some(Rc::as_ptr(&panel).cast()),
            )?;
            panel.window.set(window);
            Ok(panel)
        }
    }

    pub fn handle(&self) -> HWND {
        self.window.get()
    }

    pub fn show(&self) {
        // 安全：只处理本实例拥有且仍然存活的 HWND。
        unsafe {
            let _ = ShowWindow(self.handle(), SW_SHOWNOACTIVATE);
        }
    }

    pub fn close(&self) {
        let window = self.window.get();
        if !window.is_invalid() && !self.closing.replace(true) {
            // 安全：只销毁本线程窗口，回调可使用当前有效的 Preview。
            unsafe {
                let _ = DestroyWindow(window);
            }
        }
    }

    pub fn refresh(
        &self,
        source: &str,
        status: &str,
        output: &str,
        consent: Option<&str>,
        review: bool,
        confirm: bool,
    ) {
        let window = self.handle();
        if window.is_invalid() {
            return;
        }
        let status = consent.map_or_else(
            || status.to_owned(),
            |endpoint| format!("{status}\n{endpoint}"),
        );
        // 安全：只向本预览的固定只读控件发送普通文本。
        unsafe {
            for (id, text) in [
                (SOURCE, source),
                (STATUS, status.as_str()),
                (OUTPUT, output),
            ] {
                if let Ok(child) = GetDlgItem(Some(window), id) {
                    let _ = SetWindowTextW(child, PCWSTR(wide(text).as_ptr()));
                }
            }
            for (id, enabled) in [
                (SEND, consent.is_some()),
                (ACK, review),
                (CONFIRM, confirm),
                (COPY, !output.is_empty()),
            ] {
                if let Ok(child) = GetDlgItem(Some(window), id as i32) {
                    let _ = EnableWindow(child, enabled);
                }
            }
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        // 窗口自持一个强引用直至 WM_NCDESTROY，最后的 Rust 引用不再调用 DestroyWindow。
        let unregister =
            unsafe { UnregisterClassW(PCWSTR(self.class.as_ptr()), Some(self.instance)) };
        if unregister.is_err()
            && let Some(lease) = self.lease.take()
        {
            if let Ok(mut classes) = RETIRED_CLASSES.lock() {
                classes.push((
                    std::mem::take(&mut self.class),
                    self.instance.0 as usize,
                    lease,
                ));
            } else {
                std::mem::forget(lease);
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn window_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    crate::native::boundary(|| {
        // 安全：窗口自身从 WM_NCCREATE 持有 Rc，任何消息临时保留，WM_NCDESTROY 归还一次。
        unsafe {
            if msg == WM_NCCREATE {
                let cs = &*(lparam.0 as *const CREATESTRUCTW);
                let owner = cs.lpCreateParams as *const Preview;
                Rc::increment_strong_count(owner);
                SetWindowLongPtrW(window, GWLP_USERDATA, owner as isize);
            }
            let ptr = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Preview;
            if ptr.is_null() {
                return Ok(DefWindowProcW(window, msg, wparam, lparam));
            }
            Rc::increment_strong_count(ptr);
            let panel = Rc::from_raw(ptr);
            match msg {
                WM_CREATE => {
                    let child = WS_CHILD | WS_VISIBLE;
                    let edit = child
                        | WS_VSCROLL
                        | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32);
                    for (id, title, y, h, style) in [
                        (0, w!("原文"), 12, 18, child),
                        (SOURCE, w!(""), 32, 112, edit),
                        (0, w!("译文"), 153, 18, child),
                        (OUTPUT, w!(""), 173, 142, edit),
                        (STATUS, w!("正在准备翻译提供者"), 324, 73, child),
                    ] {
                        CreateWindowExW(
                            WINDOW_EX_STYLE::default(),
                            if style == edit {
                                w!("EDIT")
                            } else {
                                w!("STATIC")
                            },
                            title,
                            style,
                            14,
                            y,
                            610,
                            h,
                            Some(window),
                            (id != 0).then_some(HMENU(id as usize as *mut _)),
                            Some(panel.instance),
                            None,
                        )?;
                    }
                    for (id, title, x) in [
                        (SEND, w!("允许本次发送"), 14),
                        (ACK, w!("已核对风险"), 138),
                        (CONFIRM, w!("确认写入"), 262),
                        (COPY, w!("复制译文"), 386),
                        (CANCEL, w!("保留原文"), 510),
                    ] {
                        CreateWindowExW(
                            WINDOW_EX_STYLE::default(),
                            w!("BUTTON"),
                            title,
                            child,
                            x,
                            410,
                            113,
                            32,
                            Some(window),
                            Some(HMENU(id as *mut _)),
                            Some(panel.instance),
                            None,
                        )?;
                    }
                    Ok(LRESULT(0))
                }
                WM_MOUSEACTIVATE => Ok(LRESULT(MA_NOACTIVATE as isize)),
                WM_CLOSE => {
                    if let Some(host) = panel.host.upgrade() {
                        host.cancel_native_translation();
                    }
                    Ok(LRESULT(0))
                }
                WM_COMMAND if wparam.0 >> 16 == 0 && !panel.closing.get() => {
                    let id = wparam.0 & 0xffff;
                    let command = match id {
                        SEND => Command::Send,
                        ACK => Command::Acknowledge,
                        CONFIRM => Command::Confirm,
                        COPY => Command::Copy,
                        CANCEL => Command::Cancel,
                        _ => return Ok(LRESULT(0)),
                    };
                    if lparam.0 != 0
                        && GetDlgItem(Some(window), id as i32)
                            .is_ok_and(|button| button.0 as isize == lparam.0)
                        && let Some(host) = panel.host.upgrade()
                        && let Err(error) = host.translation_command(command, true)
                        && let Ok(status) = GetDlgItem(Some(window), STATUS)
                    {
                        let _ = SetWindowTextW(status, PCWSTR(wide(&error.message()).as_ptr()));
                    }
                    Ok(LRESULT(0))
                }
                WM_NCDESTROY => {
                    panel.window.set(HWND::default());
                    SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                    drop(Rc::from_raw(ptr));
                    Ok(DefWindowProcW(window, msg, wparam, lparam))
                }
                _ => Ok(DefWindowProcW(window, msg, wparam, lparam)),
            }
        }
    })
    .unwrap_or(LRESULT(-1))
}

pub(super) fn copy_unicode(window: HWND, text: &str) -> Result<()> {
    use windows::Win32::{
        Foundation::{ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, SetLastError},
        System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
    };

    let units = wide(text);
    // 安全：只在用户点击复制后写入明确译文，成功时移交系统内存所有权。
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(units.as_slice()))?;
        let write = (|| {
            let buffer = GlobalLock(memory);
            if buffer.is_null() {
                return Err(Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), buffer.cast::<u16>(), units.len());
            SetLastError(ERROR_SUCCESS);
            if let Err(error) = GlobalUnlock(memory)
                && GetLastError() != ERROR_SUCCESS
            {
                return Err(error);
            }
            OpenClipboard(Some(window))?;
            let result = EmptyClipboard().and_then(|()| {
                SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0)))
            });
            let _ = CloseClipboard();
            result.map(|_| ())
        })();
        if write.is_err() {
            let _ = GlobalFree(Some(memory));
        }
        write
    }
}
