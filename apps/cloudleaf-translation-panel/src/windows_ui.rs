#![allow(unsafe_code)]

use crate::center::UserAction;
use crate::controller::PanelController;
use crate::definitions::{
    CandidateDefinitionSource, DefinitionDirection, save_candidate_definition_source,
};
use crate::platform::{WindowsCredentialStore, copy_unicode};
use crate::resources::ResourceSlot;
use crate::settings::{DirectionChoice, ProviderChoice, Settings, WorkerPriority, WorkerThreads};
use cloudleaf_settings::{
    DictionaryIdentity, InputFuzzyPair, InputPreferences, InputScheme, PunctuationPreference,
    ResourceAction, ResourceSlot as DictionarySlot, TranslationShortcuts,
};
use cloudleaf_translation::{QualityStatus, Secret, TranslationError, TranslationKind};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use zeroize::Zeroize;

const INPUT: usize = 101;
const DIRECTION: usize = 102;
const KIND: usize = 103;
const START: usize = 104;
const CANCEL: usize = 105;
const CLEAR: usize = 106;
const COPY: usize = 107;
const DETAILS: usize = 108;
const RESULT: usize = 109;
const STATUS: usize = 110;
const PROVIDER: usize = 201;
const DICTIONARY: usize = 202;
const ENDPOINT: usize = 203;
const MODEL: usize = 204;
const CONNECT: usize = 205;
const TOTAL: usize = 206;
const CACHE: usize = 207;
const NETWORK: usize = 208;
const LOOPBACK: usize = 209;
const CONSENT: usize = 210;
const KEY: usize = 211;
const SAVE_KEY: usize = 212;
const DELETE_KEY: usize = 213;
const APPLY: usize = 214;
const RESET: usize = 215;
const OFFLINE_CATALOG: usize = 216;
const THREADS: usize = 217;
const PRIORITY: usize = 218;
const OFFLINE_GLOSSARY: usize = 219;
const TEST_CONNECTION: usize = 220;
const PAGE_TRANSLATION: usize = 230;
const PAGE_INPUT: usize = 231;
const PAGE_USER: usize = 232;
const PAGE_RESOURCES: usize = 233;
const PAGE_DEFINITIONS: usize = 234;
const INPUT_SCHEME: usize = 301;
const INPUT_CORRECTION: usize = 302;
const INPUT_MIXED: usize = 303;
const INPUT_PAGE_SIZE: usize = 304;
const INPUT_MAXIMUM: usize = 305;
const INPUT_SAVE: usize = 306;
const INPUT_LOAD: usize = 307;
const INPUT_NOTE: usize = 308;
const INPUT_FUZZY: usize = 310;
const INPUT_ASCII_PUNCTUATION: usize = 317;
const INPUT_ANNOTATIONS: usize = 318;
const INPUT_DEFINITIONS: usize = 319;
const INPUT_SHORTCUT_CANDIDATE: usize = 320;
const INPUT_SHORTCUT_SELECTION: usize = 321;
const USER_DIRECTORY: usize = 401;
const USER_QUERY: usize = 402;
const USER_WORD: usize = 403;
const USER_PINYIN: usize = 404;
const USER_TRANSFER: usize = 405;
const USER_BACKUP: usize = 406;
const USER_OPEN: usize = 407;
const USER_ADD: usize = 408;
const USER_EDIT: usize = 409;
const USER_REMOVE: usize = 410;
const USER_IMPORT: usize = 411;
const USER_EXPORT: usize = 412;
const USER_RECOVER: usize = 413;
const USER_LEARNING: usize = 414;
const USER_CLEAR_LEARNING: usize = 415;
const USER_CONTENT: usize = 416;
const USER_NOTE: usize = 417;
const USER_PREVIOUS: usize = 418;
const USER_NEXT: usize = 419;
const USER_TOGGLE: usize = 420;
const USER_SUMMARY: usize = 421;
const RESOURCES: usize = 501;
const RESOURCE_PATH: usize = 502;
const RESOURCE_HASH: usize = 503;
const RESOURCE_BASE: usize = 504;
const RESOURCE_SUPPLEMENT: usize = 505;
const RESOURCE_SELECT_BASE: usize = 506;
const RESOURCE_SELECT_SUPPLEMENT: usize = 507;
const RESOURCE_ROLLBACK_BASE: usize = 508;
const RESOURCE_ROLLBACK_SUPPLEMENT: usize = 509;
const RESOURCE_ENABLE_SUPPLEMENT: usize = 510;
const DEFINITION_INDEX: usize = 601;
const DEFINITION_HASH: usize = 602;
const DEFINITION_MODE: usize = 603;
const DEFINITION_QUERY: usize = 604;
const DEFINITION_STATUS: usize = 605;
const DEFINITION_CANDIDATE_ON: usize = 608;
const DEFINITION_CANDIDATE_OFF: usize = 609;
const DEFINITION_CONTENT: usize = 606;
const DEFINITION_COPY: usize = 607;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    Translation,
    Input,
    User,
    Resources,
    Definitions,
}

struct Control {
    hwnd: HWND,
    id: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    right: bool,
    page: Option<SettingsPage>,
}
struct WindowState {
    controller: PanelController,
    directory: PathBuf,
    controls: Vec<Control>,
    parent: HWND,
    font: HFONT,
    dpi: u32,
    serial: u64,
    input_serial: u64,
    user_serial: u64,
    user_query: String,
    user_page: usize,
    user_row_ids: Vec<String>,
    user_selected: Option<String>,
    user_directory: Option<PathBuf>,
    page: SettingsPage,
    control_page: Option<SettingsPage>,
    last_result: String,
    last_status: String,
    last_resources: String,
    runtime_refresh: Instant,
    last_definitions: String,
    closing: bool,
}

pub fn show_error(text: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide("Cloudleaf").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn run(directory: PathBuf, dictionary: Option<PathBuf>) -> Result<(), String> {
    let controller = PanelController::new(
        directory.clone(),
        dictionary,
        Arc::new(WindowsCredentialStore::default()),
    )
    .map_err(|_| "无法启动后台设置线程".to_owned())?;
    let state = Box::new(RefCell::new(WindowState::new(
        controller,
        null_mut(),
        directory,
    )));
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class_name = wide("CloudleafTranslationPanelRound12");
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_WINDOW + 1) as HBRUSH,
            ..std::mem::zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return Err("窗口类注册失败".into());
        }
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wide("云笺 Cloudleaf · 翻译与设置").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1120,
            920,
            null_mut(),
            null_mut(),
            instance,
            &*state as *const RefCell<WindowState> as *const _,
        );
        if hwnd.is_null() {
            UnregisterClassW(class_name.as_ptr(), instance);
            return Err("窗口创建失败".into());
        }
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            1120 * dpi / 96,
            920 * dpi / 96,
            SWP_NOMOVE | SWP_NOZORDER,
        );
        ShowWindow(hwnd, SW_SHOW);
        let mut message: MSG = std::mem::zeroed();
        loop {
            let result = GetMessageW(&mut message, null_mut(), 0, 0);
            if result == 0 {
                break;
            }
            if result == -1 {
                DestroyWindow(hwnd);
                return Err("窗口消息读取失败".into());
            }
            if IsDialogMessageW(hwnd, &message) == 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if !state.borrow().font.is_null() {
            DeleteObject(state.borrow().font);
        }
        UnregisterClassW(class_name.as_ptr(), instance);
    }
    Ok(())
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<WindowState>;
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        if !pointer.is_null() {
            // 原生控件可同步发通知，内部更新时不重入可变借用。
            if let Ok(mut state) = (*pointer).try_borrow_mut() {
                match message {
                    WM_CREATE => {
                        state.create_controls(hwnd);
                        state.set_font(hwnd);
                        state.layout(hwnd);
                        SetTimer(hwnd, 1, 50, None);
                        return 0;
                    }
                    WM_SIZE => {
                        state.layout(hwnd);
                        return 0;
                    }
                    WM_DPICHANGED => {
                        let rect = &*(lparam as *const RECT);
                        SetWindowPos(
                            hwnd,
                            null_mut(),
                            rect.left,
                            rect.top,
                            rect.right - rect.left,
                            rect.bottom - rect.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        state.set_font(hwnd);
                        state.layout(hwnd);
                        return 0;
                    }
                    WM_GETMINMAXINFO => {
                        let info = &mut *(lparam as *mut MINMAXINFO);
                        info.ptMinTrackSize = POINT {
                            x: state.scale(990),
                            y: state.scale(880),
                        };
                        return 0;
                    }
                    WM_COMMAND => {
                        state.command(hwnd, wparam);
                        state.render();
                        return 0;
                    }
                    WM_ACTIVATE => {
                        state
                            .controller
                            .focus((wparam & 0xffff) != WA_INACTIVE as usize);
                        return 0;
                    }
                    WM_CLOSE => {
                        state.closing = true;
                        state.controller.begin_close();
                        state.clear_password();
                        state.render();
                        return 0;
                    }
                    WM_TIMER => {
                        if state.runtime_refresh.elapsed() >= Duration::from_secs(1) {
                            state.controller.refresh_runtime_settings();
                            state.runtime_refresh = Instant::now();
                        }
                        state.controller.tick();
                        state.render();
                        if state.closing
                            && (state.controller.close_ready()
                                || state.controller.close_deadline_reached())
                        {
                            KillTimer(hwnd, 1);
                            DestroyWindow(hwnd);
                        }
                        return 0;
                    }
                    WM_DESTROY => {
                        PostQuitMessage(0);
                        return 0;
                    }
                    _ => {}
                }
            } else if message == WM_DESTROY {
                PostQuitMessage(0);
                return 0;
            }
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

impl WindowState {
    fn new(controller: PanelController, parent: HWND, directory: PathBuf) -> Self {
        Self {
            controller,
            directory,
            controls: Vec::new(),
            parent,
            font: null_mut(),
            dpi: 96,
            serial: u64::MAX,
            input_serial: u64::MAX,
            user_serial: u64::MAX,
            user_query: String::new(),
            user_page: 0,
            user_row_ids: Vec::new(),
            user_selected: None,
            user_directory: None,
            page: SettingsPage::Translation,
            control_page: None,
            last_result: String::new(),
            last_status: String::new(),
            last_resources: String::new(),
            runtime_refresh: Instant::now(),
            last_definitions: String::new(),
            closing: false,
        }
    }

    unsafe fn create_controls(&mut self, hwnd: HWND) {
        self.parent = hwnd;
        unsafe {
            self.add(0, "STATIC", "翻译工作区", 0, [16, 16, 600, 28], false);
            self.add(
                0,
                "STATIC",
                "原文 · 最多 16 KiB UTF-8",
                0,
                [16, 54, 600, 22],
                false,
            );
            self.add(
                INPUT,
                "EDIT",
                "",
                ES_MULTILINE as u32
                    | ES_AUTOVSCROLL as u32
                    | ES_WANTRETURN as u32
                    | WS_VSCROLL
                    | WS_BORDER,
                [16, 80, 600, 165],
                false,
            );
            SendMessageW(self.control(INPUT), EM_SETLIMITTEXT, 16384, 0);
            self.add(
                DIRECTION,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
                [16, 257, 300, 180],
                false,
            );
            for text in [
                "中文 → 英文",
                "英文 → 中文",
                "自动检测 → 英文",
                "自动检测 → 中文",
            ] {
                self.item(DIRECTION, text);
            }
            self.add(
                KIND,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32,
                [330, 257, 130, 150],
                false,
            );
            for text in ["单词", "短语", "整句"] {
                self.item(KIND, text);
            }
            SendMessageW(self.control(KIND), CB_SETCURSEL, 0, 0);
            for (id, text, x, width) in [
                (START, "开始 / 重译", 16, 110),
                (CANCEL, "取消", 136, 70),
                (CLEAR, "清空", 216, 70),
                (COPY, "复制结果", 296, 95),
                (DETAILS, "错误详情", 401, 95),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    text,
                    BS_PUSHBUTTON as u32,
                    [x, 301, width, 32],
                    false,
                );
            }
            self.add(
                0,
                "STATIC",
                "结果 · 研究释义不等同于正式翻译",
                0,
                [16, 347, 600, 22],
                false,
            );
            self.add(
                RESULT,
                "EDIT",
                "",
                ES_MULTILINE as u32
                    | ES_READONLY as u32
                    | ES_AUTOVSCROLL as u32
                    | WS_VSCROLL
                    | WS_BORDER,
                [16, 375, 600, 340],
                false,
            );
            SendMessageW(self.control(RESULT), EM_SETLIMITTEXT, 128 * 1024, 0);
            self.add(
                STATUS,
                "STATIC",
                "正在初始化…",
                0,
                [16, 733, 1000, 46],
                false,
            );
            for (id, label, x) in [
                (PAGE_TRANSLATION, "翻译", 0),
                (PAGE_INPUT, "输入方案", 78),
                (PAGE_USER, "用户词库", 156),
                (PAGE_RESOURCES, "资源诊断", 234),
                (PAGE_DEFINITIONS, "词语释义", 312),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    label,
                    BS_PUSHBUTTON as u32,
                    [x, 13, 74, 32],
                    true,
                );
            }
            self.control_page = Some(SettingsPage::Translation);
            self.add(0, "STATIC", "翻译设置", 0, [0, 16, 400, 28], true);
            self.add(
                PROVIDER,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32,
                [0, 54, 400, 140],
                true,
            );
            for text in [
                "本地研究词典",
                "用户自定义在线 API",
                "离线模型（本地 OPUS-MT）",
                "本机兼容服务（回环，无密钥）",
            ] {
                self.item(PROVIDER, text);
            }
            self.add(
                0,
                "STATIC",
                "研究词典 catalog.json 路径",
                0,
                [0, 96, 400, 22],
                true,
            );
            self.add(
                DICTIONARY,
                "EDIT",
                "",
                ES_AUTOHSCROLL as u32 | WS_BORDER,
                [0, 122, 400, 27],
                true,
            );
            self.add(
                0,
                "STATIC",
                "离线模型 catalog.json 路径（先用模型工具导入）",
                0,
                [0, 161, 400, 22],
                true,
            );
            self.add(
                OFFLINE_CATALOG,
                "EDIT",
                "",
                ES_AUTOHSCROLL as u32 | WS_BORDER,
                [0, 187, 400, 27],
                true,
            );
            self.add(
                0,
                "STATIC",
                "API 完整端点（网络 HTTPS，或本机数字回环）",
                0,
                [0, 226, 400, 22],
                true,
            );
            self.add(
                ENDPOINT,
                "EDIT",
                "",
                ES_AUTOHSCROLL as u32 | WS_BORDER,
                [0, 252, 400, 27],
                true,
            );
            self.add(0, "STATIC", "模型名称", 0, [0, 291, 400, 22], true);
            self.add(
                MODEL,
                "EDIT",
                "",
                ES_AUTOHSCROLL as u32 | WS_BORDER,
                [0, 317, 400, 27],
                true,
            );
            self.add(
                0,
                "STATIC",
                "连接超时(秒)                 翻译总超时(秒)",
                0,
                [0, 356, 400, 22],
                true,
            );
            self.add(
                CONNECT,
                "EDIT",
                "5",
                ES_NUMBER as u32 | WS_BORDER,
                [0, 382, 90, 27],
                true,
            );
            self.add(
                TOTAL,
                "EDIT",
                "15",
                ES_NUMBER as u32 | WS_BORDER,
                [210, 382, 90, 27],
                true,
            );
            for (id, text, y) in [
                (CACHE, "启用内存缓存（不写输入历史）", 425),
                (NETWORK, "启用联网（重启后恢复离线）", 459),
                (LOOPBACK, "允许本机 HTTP 服务（仅 loopback）", 493),
                (CONSENT, "允许本次发送到已应用的上方 API 端点", 527),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    text,
                    BS_AUTOCHECKBOX as u32,
                    [0, y, 400, 28],
                    true,
                );
            }
            self.add(
                0,
                "STATIC",
                "API Key · 仅存 Windows 当前用户凭据管理器",
                0,
                [0, 570, 400, 22],
                true,
            );
            self.add(
                KEY,
                "EDIT",
                "",
                ES_PASSWORD as u32 | ES_AUTOHSCROLL as u32 | WS_BORDER,
                [0, 596, 400, 27],
                true,
            );
            SendMessageW(self.control(KEY), EM_SETLIMITTEXT, 8192, 0);
            self.add(
                SAVE_KEY,
                "BUTTON",
                "保存 / 更新密钥",
                BS_PUSHBUTTON as u32,
                [0, 635, 128, 32],
                true,
            );
            self.add(
                DELETE_KEY,
                "BUTTON",
                "删除该端点密钥",
                BS_PUSHBUTTON as u32,
                [137, 635, 119, 32],
                true,
            );
            self.add(
                TEST_CONNECTION,
                "BUTTON",
                "测试 API",
                BS_PUSHBUTTON as u32,
                [265, 635, 113, 32],
                true,
            );
            self.add(
                APPLY,
                "BUTTON",
                "应用并保存设置",
                BS_PUSHBUTTON as u32,
                [0, 689, 180, 34],
                true,
            );
            self.add(
                RESET,
                "BUTTON",
                "恢复默认设置",
                BS_PUSHBUTTON as u32,
                [195, 689, 180, 34],
                true,
            );
            self.add(
                0,
                "STATIC",
                "离线 Worker 线程及调度（低优先级为研究档）",
                0,
                [0, 735, 400, 20],
                true,
            );
            self.add(
                THREADS,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32,
                [0, 759, 145, 150],
                true,
            );
            for label in ["单线程（默认）", "2 线程", "4 线程", "自动"] {
                self.item(THREADS, label);
            }
            self.add(
                PRIORITY,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32,
                [155, 759, 175, 115],
                true,
            );
            for label in ["正常", "低优先级 · 研究"] {
                self.item(PRIORITY, label);
            }
            self.settings_field(OFFLINE_GLOSSARY, "离线翻译术语表 TSV（可选）", "", 0, 800);
            self.create_input_settings();
            self.create_user_settings();
            self.control_page = Some(SettingsPage::Resources);
            self.settings_field(RESOURCE_PATH, "只读词典绝对路径", "", 0, 16);
            self.settings_field(RESOURCE_HASH, "词典 SHA-256", "", 0, 83);
            for (id, label, x) in [
                (RESOURCE_BASE, "核验基础词典", 0),
                (RESOURCE_SUPPLEMENT, "核验补充词典", 170),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    label,
                    BS_PUSHBUTTON as u32,
                    [x, 148, 160, 30],
                    true,
                );
            }
            for (id, label, x, y) in [
                (RESOURCE_SELECT_BASE, "选用基础词典", 0, 189),
                (RESOURCE_SELECT_SUPPLEMENT, "选用补充词典", 170, 189),
                (RESOURCE_ROLLBACK_BASE, "回退基础词典", 0, 230),
                (RESOURCE_ROLLBACK_SUPPLEMENT, "回退补充词典", 170, 230),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    label,
                    BS_PUSHBUTTON as u32,
                    [x, y, 160, 30],
                    true,
                );
            }
            self.add(
                RESOURCE_ENABLE_SUPPLEMENT,
                "BUTTON",
                "启用已选补充词典（研究）",
                BS_AUTOCHECKBOX as u32,
                [0, 271, 340, 26],
                true,
            );
            self.add(
                RESOURCES,
                "EDIT",
                "",
                ES_MULTILINE as u32 | ES_READONLY as u32 | WS_VSCROLL | WS_BORDER,
                [0, 310, 400, 415],
                true,
            );
            self.control_page = Some(SettingsPage::Definitions);
            self.settings_field(DEFINITION_INDEX, "语义索引绝对路径", "", 0, 16);
            self.settings_field(DEFINITION_HASH, "索引 SHA-256", "", 0, 83);
            self.add(
                DEFINITION_MODE,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32,
                [0, 148, 170, 120],
                true,
            );
            self.item(DEFINITION_MODE, "中文词语或短语");
            self.item(DEFINITION_MODE, "精确反查英文释义");
            SendMessageW(self.control(DEFINITION_MODE), CB_SETCURSEL, 0, 0);
            self.add(
                DEFINITION_QUERY,
                "BUTTON",
                "查询左侧原文",
                BS_PUSHBUTTON as u32,
                [180, 148, 116, 30],
                true,
            );
            self.add(
                DEFINITION_COPY,
                "BUTTON",
                "复制释义",
                BS_PUSHBUTTON as u32,
                [306, 148, 94, 30],
                true,
            );
            self.add(
                DEFINITION_CANDIDATE_ON,
                "BUTTON",
                "在系统候选中启用",
                BS_PUSHBUTTON as u32,
                [0, 190, 152, 30],
                true,
            );
            self.add(
                DEFINITION_CANDIDATE_OFF,
                "BUTTON",
                "关闭候选释义",
                BS_PUSHBUTTON as u32,
                [162, 190, 120, 30],
                true,
            );
            self.add(DEFINITION_STATUS, "STATIC", "", 0, [0, 234, 400, 35], true);
            self.add(
                DEFINITION_CONTENT,
                "EDIT",
                "",
                ES_MULTILINE as u32 | ES_READONLY as u32 | WS_VSCROLL | WS_BORDER,
                [0, 275, 400, 366],
                true,
            );
            SendMessageW(
                self.control(DEFINITION_CONTENT),
                EM_SETLIMITTEXT,
                128 * 1024,
                0,
            );
            self.control_page = None;
        }
    }

    unsafe fn settings_field(&mut self, id: usize, label: &str, initial: &str, flags: u32, y: i32) {
        unsafe {
            self.add(0, "STATIC", label, 0, [0, y, 400, 24], true);
            self.add(
                id,
                "EDIT",
                initial,
                ES_AUTOHSCROLL as u32 | WS_BORDER | flags,
                [0, y + 26, 400, 28],
                true,
            );
        }
    }

    unsafe fn create_input_settings(&mut self) {
        self.control_page = Some(SettingsPage::Input);
        unsafe {
            self.add(0, "STATIC", "拼音输入方案", 0, [0, 16, 400, 24], true);
            self.add(
                INPUT_SCHEME,
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32,
                [0, 47, 400, 150],
                true,
            );
            for item in ["标准全拼", "简拼", "小鹤双拼"] {
                self.item(INPUT_SCHEME, item);
            }
            self.add(0, "STATIC", "模糊音（双向）", 0, [0, 90, 400, 22], true);
            for (index, pair) in InputFuzzyPair::ALL.into_iter().enumerate() {
                let x = if index % 2 == 0 { 0 } else { 176 };
                let y = 119 + (index / 2) as i32 * 31;
                self.add(
                    INPUT_FUZZY + index,
                    "BUTTON",
                    pair.label(),
                    BS_AUTOCHECKBOX as u32,
                    [x, y, 170, 28],
                    true,
                );
            }
            self.add(
                INPUT_CORRECTION,
                "BUTTON",
                "启用拼音纠错（全拼、简拼）",
                BS_AUTOCHECKBOX as u32,
                [0, 257, 400, 29],
                true,
            );
            self.add(
                INPUT_MIXED,
                "BUTTON",
                "启用自动中英混排",
                BS_AUTOCHECKBOX as u32,
                [0, 292, 400, 29],
                true,
            );
            self.settings_field(
                INPUT_PAGE_SIZE,
                "每页候选（1–9）",
                "",
                ES_NUMBER as u32,
                339,
            );
            self.settings_field(INPUT_MAXIMUM, "最多候选（1–50）", "", ES_NUMBER as u32, 411);
            for (id, label, y) in [
                (INPUT_ASCII_PUNCTUATION, "中文模式使用半角标点", 477),
                (INPUT_ANNOTATIONS, "显示静态候选注释", 507),
                (INPUT_DEFINITIONS, "允许显式查询候选释义", 537),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    label,
                    BS_AUTOCHECKBOX as u32,
                    [0, y, 400, 29],
                    true,
                );
            }
            self.settings_field(
                INPUT_SHORTCUT_CANDIDATE,
                "中译英快捷键 Ctrl+Alt+Shift+字母（留空关闭）",
                "",
                ES_UPPERCASE as u32,
                576,
            );
            self.settings_field(
                INPUT_SHORTCUT_SELECTION,
                "英译中快捷键 Ctrl+Alt+Shift+字母（留空关闭）",
                "",
                ES_UPPERCASE as u32,
                640,
            );
            self.add(
                INPUT_SAVE,
                "BUTTON",
                "保存输入设置",
                BS_PUSHBUTTON as u32,
                [0, 704, 163, 34],
                true,
            );
            self.add(
                INPUT_LOAD,
                "BUTTON",
                "重新读取",
                BS_PUSHBUTTON as u32,
                [177, 704, 136, 34],
                true,
            );
            self.add(INPUT_NOTE, "STATIC", "", 0, [0, 747, 400, 65], true);
        }
    }

    unsafe fn create_user_settings(&mut self) {
        self.control_page = Some(SettingsPage::User);
        let directory = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("Cloudleaf/user-dictionary"))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        unsafe {
            self.settings_field(USER_DIRECTORY, "用户词库绝对目录", &directory, 0, 16);
            self.settings_field(USER_QUERY, "按词语或拼音查找", "", 0, 83);
            self.add(
                USER_CONTENT,
                "LISTBOX",
                "",
                LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32 | WS_VSCROLL | WS_BORDER,
                [0, 146, 400, 132],
                true,
            );
            for (id, label, x, y, width) in [
                (USER_PREVIOUS, "上页", 0, 310, 78),
                (USER_NEXT, "下页", 88, 310, 78),
                (USER_OPEN, "读取词库", 176, 310, 96),
                (USER_ADD, "添加", 0, 518, 76),
                (USER_EDIT, "修改", 82, 518, 76),
                (USER_REMOVE, "删除", 164, 518, 76),
                (USER_TOGGLE, "启用／停用", 246, 518, 112),
                (USER_IMPORT, "导入并合并", 0, 629, 128),
                (USER_EXPORT, "导出备份", 139, 629, 128),
                (USER_RECOVER, "恢复版本", 0, 749, 102),
                (USER_CLEAR_LEARNING, "清理学习", 222, 749, 105),
            ] {
                self.add(
                    id,
                    "BUTTON",
                    label,
                    BS_PUSHBUTTON as u32,
                    [x, y, width, 31],
                    true,
                );
            }
            self.add(USER_SUMMARY, "STATIC", "", 0, [0, 353, 400, 31], true);
            self.settings_field(USER_WORD, "词语", "", 0, 386);
            self.settings_field(USER_PINYIN, "拼音", "", 0, 452);
            self.settings_field(USER_TRANSFER, "导入文件或备份目标的绝对路径", "", 0, 565);
            self.settings_field(USER_BACKUP, "恢复版本号", "", ES_NUMBER as u32, 681);
            self.add(
                USER_LEARNING,
                "BUTTON",
                "启用学习",
                BS_AUTOCHECKBOX as u32,
                [112, 749, 103, 31],
                true,
            );
            self.add(USER_NOTE, "STATIC", "", 0, [0, 793, 400, 62], true);
        }
    }

    unsafe fn add(
        &mut self,
        id: usize,
        class: &str,
        text: &str,
        style: u32,
        rect: [i32; 4],
        right: bool,
    ) {
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | if id != 0 { WS_TABSTOP } else { 0 } | style,
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                self.parent,
                id as HMENU,
                GetModuleHandleW(null()),
                null(),
            );
            self.controls.push(Control {
                hwnd,
                id,
                x: rect[0],
                y: rect[1],
                width: rect[2],
                height: rect[3],
                right,
                page: self.control_page,
            });
        }
    }

    fn control(&self, id: usize) -> HWND {
        self.controls
            .iter()
            .find(|c| c.id == id)
            .map_or(null_mut(), |c| c.hwnd)
    }
    fn scale(&self, value: i32) -> i32 {
        (value * self.dpi as i32 + 48) / 96
    }

    unsafe fn item(&self, id: usize, text: &str) {
        unsafe {
            SendMessageW(
                self.control(id),
                CB_ADDSTRING,
                0,
                wide(text).as_ptr() as isize,
            );
        }
    }

    unsafe fn set_font(&mut self, hwnd: HWND) {
        unsafe {
            self.dpi = GetDpiForWindow(hwnd).max(96);
            let font = CreateFontW(
                -self.scale(15),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide("Microsoft YaHei UI").as_ptr(),
            );
            for c in &self.controls {
                SendMessageW(c.hwnd, WM_SETFONT, font as usize, 1);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            self.font = font;
        }
    }

    unsafe fn layout(&self, hwnd: HWND) {
        unsafe {
            let mut rect: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rect);
            let width = rect.right * 96 / self.dpi as i32;
            let height = rect.bottom * 96 / self.dpi as i32;
            let right_x = (width * 58 / 100).max(530);
            let left_width = right_x - 32;
            let right_width = width - right_x - 20;
            for c in &self.controls {
                let x = if c.right { right_x + c.x } else { c.x };
                let y = if c.id == STATUS {
                    height - 52
                } else if c.page.is_some() {
                    52 + c.y * 83 / 100
                } else {
                    c.y
                };
                let w = if c.right && c.width == 400 {
                    right_width
                } else if [INPUT, RESULT].contains(&c.id) {
                    left_width
                } else if c.id == STATUS {
                    width - 32
                } else {
                    c.width
                };
                let h = if c.id == RESULT {
                    (height - 445).max(150)
                } else {
                    c.height
                };
                MoveWindow(
                    c.hwnd,
                    self.scale(x),
                    self.scale(y),
                    self.scale(w),
                    self.scale(h),
                    1,
                );
                ShowWindow(
                    c.hwnd,
                    if c.page.is_none_or(|page| page == self.page) {
                        SW_SHOWNA
                    } else {
                        SW_HIDE
                    },
                );
            }
        }
    }

    unsafe fn settings_from_controls(&self) -> Result<Settings, TranslationError> {
        unsafe {
            let mut settings = self.controller.settings.clone();
            settings.provider = match SendMessageW(self.control(PROVIDER), CB_GETCURSEL, 0, 0) {
                1 => ProviderChoice::Online,
                2 => ProviderChoice::OfflineModel,
                3 => ProviderChoice::LocalService,
                _ => ProviderChoice::Dictionary,
            };
            let path = read_text(self.control(DICTIONARY), 4096)?;
            settings.dictionary_path = if path.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(path))
            };
            settings.endpoint = read_text(self.control(ENDPOINT), 2048)?;
            settings.model = read_text(self.control(MODEL), 256)?;
            let catalog = read_text(self.control(OFFLINE_CATALOG), 4096)?;
            settings.offline_catalog = if catalog.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(catalog))
            };
            let glossary = read_text(self.control(OFFLINE_GLOSSARY), 4096)?;
            settings.offline_glossary =
                (!glossary.trim().is_empty()).then(|| PathBuf::from(glossary));
            settings.worker_threads = match SendMessageW(self.control(THREADS), CB_GETCURSEL, 0, 0)
            {
                1 => WorkerThreads::Two,
                2 => WorkerThreads::Four,
                3 => WorkerThreads::Auto,
                _ => WorkerThreads::One,
            };
            settings.worker_priority =
                if SendMessageW(self.control(PRIORITY), CB_GETCURSEL, 0, 0) == 1 {
                    WorkerPriority::BelowNormal
                } else {
                    WorkerPriority::Normal
                };
            settings.connect_timeout_secs = read_text(self.control(CONNECT), 8)?
                .parse()
                .map_err(|_| TranslationError::InvalidConfig)?;
            settings.total_timeout_secs = read_text(self.control(TOTAL), 8)?
                .parse()
                .map_err(|_| TranslationError::InvalidConfig)?;
            settings.direction = self.controller.direction;
            settings.cache_enabled = self.checked(CACHE);
            settings.network_enabled = self.checked(NETWORK);
            settings.allow_loopback_http = self.checked(LOOPBACK);
            Ok(settings)
        }
    }

    unsafe fn input_settings_from_controls(&self) -> Result<InputPreferences, TranslationError> {
        unsafe {
            let old = &self.controller.input_settings.settings;
            let read_letter = |id| {
                let value = read_text(self.control(id), 4)?;
                match value.as_bytes() {
                    [] => Ok(None),
                    [letter] if letter.is_ascii_uppercase() => Ok(Some(char::from(*letter))),
                    _ => Err(TranslationError::InvalidConfig),
                }
            };
            Ok(InputPreferences {
                scheme: match SendMessageW(self.control(INPUT_SCHEME), CB_GETCURSEL, 0, 0) {
                    1 => InputScheme::Abbreviated,
                    2 => InputScheme::Xiaohe,
                    _ => InputScheme::Full,
                },
                fuzzy_pairs: InputFuzzyPair::ALL
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, pair)| self.checked(INPUT_FUZZY + i).then_some(pair))
                    .collect(),
                correction: self.checked(INPUT_CORRECTION),
                mixed_input: self.checked(INPUT_MIXED),
                punctuation: if self.checked(INPUT_ASCII_PUNCTUATION) {
                    PunctuationPreference::Ascii
                } else {
                    PunctuationPreference::Chinese
                },
                candidate_annotations: self.checked(INPUT_ANNOTATIONS),
                candidate_definitions: self.checked(INPUT_DEFINITIONS),
                translation_shortcuts: TranslationShortcuts {
                    candidate: read_letter(INPUT_SHORTCUT_CANDIDATE)?,
                    selection: read_letter(INPUT_SHORTCUT_SELECTION)?,
                },
                page_size: read_text(self.control(INPUT_PAGE_SIZE), 8)?
                    .parse()
                    .map_err(|_| TranslationError::InvalidConfig)?,
                max_candidates: read_text(self.control(INPUT_MAXIMUM), 8)?
                    .parse()
                    .map_err(|_| TranslationError::InvalidConfig)?,
                ..old.clone()
            })
        }
    }

    unsafe fn user_command(&mut self, hwnd: HWND, id: usize) -> Result<(), TranslationError> {
        unsafe {
            let directory = PathBuf::from(read_text(self.control(USER_DIRECTORY), 4096)?);
            if matches!(id, USER_REMOVE | USER_RECOVER | USER_CLEAR_LEARNING)
                && MessageBoxW(
                    hwnd,
                    wide(match id {
                        USER_REMOVE => "删除所选词条？",
                        USER_RECOVER => "使用指定的历史版本恢复损坏的当前词库？",
                        _ => "清除学习统计并保留用户词条？",
                    })
                    .as_ptr(),
                    wide("确认用户词库操作").as_ptr(),
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
                ) != IDYES
            {
                return Ok(());
            }
            let word = || read_text(self.control(USER_WORD), 4096);
            let pinyin = || read_text(self.control(USER_PINYIN), 512);
            let entry = || {
                self.user_selected
                    .clone()
                    .ok_or(TranslationError::StaleResult)
            };
            let transfer = || read_text(self.control(USER_TRANSFER), 4096).map(PathBuf::from);
            let action = match id {
                USER_OPEN => UserAction::Inspect,
                USER_ADD => UserAction::Add {
                    text: word()?,
                    pinyin: pinyin()?,
                },
                USER_EDIT => UserAction::Update {
                    id: entry()?,
                    text: word()?,
                    pinyin: pinyin()?,
                },
                USER_REMOVE => UserAction::Remove(entry()?),
                USER_TOGGLE => {
                    let id = entry()?;
                    let entry = self
                        .controller
                        .user_settings
                        .dictionary
                        .entries
                        .iter()
                        .find(|entry| entry.id == id)
                        .ok_or(TranslationError::StaleResult)?;
                    UserAction::SetEnabled {
                        id,
                        enabled: !entry.enabled,
                    }
                }
                USER_IMPORT => UserAction::Import(transfer()?),
                USER_EXPORT => UserAction::Export(transfer()?),
                USER_RECOVER => UserAction::Recover(
                    read_text(self.control(USER_BACKUP), 32)?
                        .parse()
                        .map_err(|_| TranslationError::InvalidConfig)?,
                ),
                USER_LEARNING => UserAction::ChangeLearning(self.checked(USER_LEARNING)),
                USER_CLEAR_LEARNING => UserAction::ClearLearning,
                _ => unreachable!("只处理用户词库按钮"),
            };
            self.controller.manage_user_dictionary(directory, action)
        }
    }

    unsafe fn select_user_row(&mut self) {
        unsafe {
            let row = SendMessageW(self.control(USER_CONTENT), LB_GETCURSEL, 0, 0) as usize;
            self.user_selected = self.user_row_ids.get(row).cloned();
            if let Some(entry) = self
                .controller
                .user_settings
                .dictionary
                .entries
                .iter()
                .find(|entry| Some(&entry.id) == self.user_selected.as_ref())
            {
                SetWindowTextW(self.control(USER_WORD), wide(&entry.text).as_ptr());
                SetWindowTextW(self.control(USER_PINYIN), wide(&entry.pinyin).as_ptr());
            }
        }
    }

    unsafe fn checked(&self, id: usize) -> bool {
        unsafe { SendMessageW(self.control(id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
    }

    unsafe fn command(&mut self, hwnd: HWND, wparam: WPARAM) {
        unsafe {
            if self.closing {
                return;
            }
            let id = wparam & 0xffff;
            let notification = (wparam >> 16) as u32;
            if id == USER_QUERY && notification == EN_CHANGE {
                match read_text(self.control(USER_QUERY), 512) {
                    Ok(query) => {
                        self.user_query = query;
                        self.user_page = 0;
                        self.user_serial = u64::MAX;
                    }
                    Err(error) => self.controller.record_error(error),
                }
                return;
            }
            if id == USER_CONTENT && notification == LBN_SELCHANGE {
                self.select_user_row();
                return;
            }
            if id == INPUT && notification == EN_CHANGE {
                match read_text(self.control(INPUT), 16384) {
                    Ok(text) => self.controller.set_text(text),
                    Err(e) => self.controller.record_error(e),
                }
                return;
            }
            if notification == EN_CHANGE && [DEFINITION_INDEX, DEFINITION_HASH].contains(&id)
                || id == DEFINITION_MODE && notification == CBN_SELCHANGE
            {
                self.controller.clear_definitions();
                return;
            }
            if [
                DICTIONARY,
                ENDPOINT,
                MODEL,
                CONNECT,
                TOTAL,
                OFFLINE_CATALOG,
                OFFLINE_GLOSSARY,
            ]
            .contains(&id)
                && notification == EN_CHANGE
            {
                self.controller.mark_settings_dirty();
                return;
            }
            if notification == CBN_SELCHANGE {
                match id {
                    DIRECTION => self
                        .controller
                        .set_direction(selected_direction(SendMessageW(
                            self.control(id),
                            CB_GETCURSEL,
                            0,
                            0,
                        ))),
                    KIND => self.controller.set_kind(
                        match SendMessageW(self.control(id), CB_GETCURSEL, 0, 0) {
                            1 => TranslationKind::Phrase,
                            2 => TranslationKind::Sentence,
                            _ => TranslationKind::Word,
                        },
                    ),
                    PROVIDER | THREADS | PRIORITY => self.controller.mark_settings_dirty(),
                    _ => {}
                }
                return;
            }
            if notification != BN_CLICKED {
                return;
            }
            let result = match id {
                PAGE_TRANSLATION | PAGE_INPUT | PAGE_USER | PAGE_RESOURCES | PAGE_DEFINITIONS => {
                    self.controller.clear_definitions();
                    self.page = match id {
                        PAGE_INPUT => SettingsPage::Input,
                        PAGE_USER => SettingsPage::User,
                        PAGE_RESOURCES => SettingsPage::Resources,
                        PAGE_DEFINITIONS => SettingsPage::Definitions,
                        _ => SettingsPage::Translation,
                    };
                    if matches!(
                        self.page,
                        SettingsPage::Resources | SettingsPage::Input | SettingsPage::User
                    ) {
                        self.controller.refresh_runtime_settings();
                        self.runtime_refresh = Instant::now();
                    }
                    self.layout(hwnd);
                    Ok(())
                }
                INPUT_SAVE => self
                    .input_settings_from_controls()
                    .and_then(|settings| self.controller.save_input_settings(settings)),
                INPUT_LOAD => self.controller.reload_input_settings(),
                DEFINITION_QUERY => {
                    let result = read_text(self.control(DEFINITION_INDEX), 4096)
                        .and_then(|path| {
                            read_text(self.control(DEFINITION_HASH), 64).map(|hash| (path, hash))
                        })
                        .and_then(|(path, hash)| {
                            self.controller.lookup_definition(
                                PathBuf::from(path),
                                hash,
                                if SendMessageW(self.control(DEFINITION_MODE), CB_GETCURSEL, 0, 0)
                                    == 1
                                {
                                    DefinitionDirection::EnglishGloss
                                } else {
                                    DefinitionDirection::ChineseHeadword
                                },
                            )
                        });
                    if result.is_err() {
                        self.controller.definitions.notice =
                            "无法开始查询，请核对原文、绝对路径和 SHA-256".into();
                    }
                    Ok(())
                }
                DEFINITION_CANDIDATE_ON | DEFINITION_CANDIDATE_OFF => {
                    let applied = if id == DEFINITION_CANDIDATE_ON {
                        read_text(self.control(DEFINITION_INDEX), 4096)
                            .and_then(|path| {
                                read_text(self.control(DEFINITION_HASH), 64).and_then(|sha| {
                                    CandidateDefinitionSource::new(PathBuf::from(path), sha)
                                })
                            })
                            .map(Some)
                    } else {
                        Ok(None)
                    }
                    .and_then(|source| save_candidate_definition_source(&self.directory, source));
                    self.controller.definitions.notice = match (applied, id) {
                        (Ok(()), DEFINITION_CANDIDATE_ON) => {
                            "已保存候选释义来源，查询时核验研究索引"
                        }
                        (Ok(()), _) => "已关闭候选释义",
                        (Err(_), _) => "无法保存，请核对本地绝对路径、SHA-256 与写入权限",
                    }
                    .into();
                    Ok(())
                }
                DEFINITION_COPY => {
                    self.controller.definitions.notice = self
                        .controller
                        .definition_text_to_copy()
                        .map_or("当前释义不可复制", |text| {
                            if copy_unicode(hwnd as isize, text).is_ok() {
                                "已复制释义与来源"
                            } else {
                                "剪贴板暂不可用，请重试"
                            }
                        })
                        .into();
                    Ok(())
                }
                RESOURCE_BASE
                | RESOURCE_SUPPLEMENT
                | RESOURCE_SELECT_BASE
                | RESOURCE_SELECT_SUPPLEMENT => {
                    let slot = if matches!(id, RESOURCE_BASE | RESOURCE_SELECT_BASE) {
                        ResourceSlot::Base
                    } else {
                        ResourceSlot::Supplement
                    };
                    let path = read_text(self.control(RESOURCE_PATH), 4096).unwrap_or_default();
                    let hash = read_text(self.control(RESOURCE_HASH), 64).unwrap_or_default();
                    if matches!(id, RESOURCE_BASE | RESOURCE_SUPPLEMENT) {
                        self.controller
                            .inspect_resource(slot, PathBuf::from(path), hash);
                    } else {
                        self.controller
                            .select_dictionary(slot, PathBuf::from(path), hash);
                    }
                    Ok(())
                }
                RESOURCE_ROLLBACK_BASE | RESOURCE_ROLLBACK_SUPPLEMENT => {
                    let slot = if id == RESOURCE_ROLLBACK_BASE {
                        DictionarySlot::Base
                    } else {
                        DictionarySlot::Supplement
                    };
                    self.controller
                        .manage_dictionary(ResourceAction::Rollback(slot));
                    Ok(())
                }
                RESOURCE_ENABLE_SUPPLEMENT => {
                    let enable =
                        SendMessageW(self.control(id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                    self.controller
                        .manage_dictionary(ResourceAction::SetSupplementEnabled(enable));
                    Ok(())
                }
                USER_PREVIOUS | USER_NEXT => {
                    self.user_page = if id == USER_PREVIOUS {
                        self.user_page.saturating_sub(1)
                    } else {
                        self.user_page.saturating_add(1)
                    };
                    self.user_serial = u64::MAX;
                    Ok(())
                }
                USER_OPEN..=USER_CLEAR_LEARNING | USER_TOGGLE => self.user_command(hwnd, id),
                TEST_CONNECTION => self.controller.test_connection(),
                START => self.controller.start(),
                CANCEL => {
                    self.clear_password();
                    self.controller.cancel();
                    Ok(())
                }
                CLEAR => {
                    self.controller.set_text(String::new());
                    SetWindowTextW(self.control(INPUT), wide("").as_ptr());
                    Ok(())
                }
                COPY => match self.controller.copy_text() {
                    Ok(text) => {
                        if let Err(e) = copy_unicode(hwnd as isize, &text) {
                            self.controller.platform_error(e);
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                },
                DETAILS => {
                    let text = self
                        .controller
                        .error
                        .as_deref()
                        .unwrap_or("没有当前错误。错误信息不会显示密钥或输入正文。");
                    MessageBoxW(
                        hwnd,
                        wide(text).as_ptr(),
                        wide("错误详情").as_ptr(),
                        MB_OK | MB_ICONINFORMATION,
                    );
                    Ok(())
                }
                APPLY => self
                    .settings_from_controls()
                    .and_then(|s| self.controller.apply(s)),
                RESET => {
                    self.clear_password();
                    self.controller.apply(Settings::default())
                }
                CACHE | NETWORK | LOOPBACK => {
                    self.controller.mark_settings_dirty();
                    Ok(())
                }
                CONSENT => {
                    self.controller.authorized = self.checked(CONSENT) && !self.controller.dirty;
                    Ok(())
                }
                SAVE_KEY => {
                    let settings = self.settings_from_controls();
                    let value = read_text(self.control(KEY), 8192);
                    self.clear_password();
                    match value {
                        Ok(value) => Secret::new(value).and_then(|secret| {
                            settings.and_then(|s| self.controller.save_key(s, secret))
                        }),
                        Err(e) => Err(e),
                    }
                }
                DELETE_KEY => {
                    self.clear_password();
                    self.settings_from_controls()
                        .and_then(|s| self.controller.delete_key(s))
                }
                _ => Ok(()),
            };
            if let Err(error) = result {
                self.controller.record_error(error);
            }
        }
    }

    unsafe fn clear_password(&self) {
        unsafe {
            SetWindowTextW(self.control(KEY), wide("").as_ptr());
            SendMessageW(self.control(KEY), EM_EMPTYUNDOBUFFER, 0, 0);
        }
    }

    unsafe fn render(&mut self) {
        unsafe {
            let editable =
                !self.closing && self.controller.status != crate::controller::ViewStatus::Preparing;
            for id in PROVIDER..=OFFLINE_GLOSSARY {
                EnableWindow(self.control(id), i32::from(editable));
            }
            if self.serial != self.controller.settings_serial {
                self.serial = self.controller.settings_serial;
                let s = &self.controller.settings;
                SendMessageW(
                    self.control(PROVIDER),
                    CB_SETCURSEL,
                    match s.provider {
                        ProviderChoice::Dictionary => 0,
                        ProviderChoice::Online => 1,
                        ProviderChoice::OfflineModel => 2,
                        ProviderChoice::LocalService => 3,
                    },
                    0,
                );
                SetWindowTextW(
                    self.control(DICTIONARY),
                    wide(
                        s.dictionary_path
                            .as_ref()
                            .and_then(|p| p.to_str())
                            .unwrap_or(""),
                    )
                    .as_ptr(),
                );
                SetWindowTextW(self.control(ENDPOINT), wide(&s.endpoint).as_ptr());
                SetWindowTextW(self.control(MODEL), wide(&s.model).as_ptr());
                SetWindowTextW(
                    self.control(OFFLINE_CATALOG),
                    wide(
                        s.offline_catalog
                            .as_ref()
                            .and_then(|path| path.to_str())
                            .unwrap_or(""),
                    )
                    .as_ptr(),
                );
                SetWindowTextW(
                    self.control(OFFLINE_GLOSSARY),
                    wide(
                        s.offline_glossary
                            .as_deref()
                            .and_then(|path| path.to_str())
                            .unwrap_or(""),
                    )
                    .as_ptr(),
                );
                SendMessageW(
                    self.control(THREADS),
                    CB_SETCURSEL,
                    match s.worker_threads {
                        WorkerThreads::One => 0,
                        WorkerThreads::Two => 1,
                        WorkerThreads::Four => 2,
                        WorkerThreads::Auto => 3,
                    },
                    0,
                );
                SendMessageW(
                    self.control(PRIORITY),
                    CB_SETCURSEL,
                    usize::from(s.worker_priority == WorkerPriority::BelowNormal),
                    0,
                );
                SetWindowTextW(
                    self.control(CONNECT),
                    wide(&s.connect_timeout_secs.to_string()).as_ptr(),
                );
                SetWindowTextW(
                    self.control(TOTAL),
                    wide(&s.total_timeout_secs.to_string()).as_ptr(),
                );
                for (id, checked) in [
                    (CACHE, s.cache_enabled),
                    (NETWORK, s.network_enabled),
                    (LOOPBACK, s.allow_loopback_http),
                ] {
                    SendMessageW(
                        self.control(id),
                        BM_SETCHECK,
                        if checked { BST_CHECKED } else { BST_UNCHECKED } as usize,
                        0,
                    );
                }
                SendMessageW(self.control(KIND), CB_RESETCONTENT, 0, 0);
                for (kind, label) in [
                    (TranslationKind::Word, "单词"),
                    (TranslationKind::Phrase, "短语"),
                    (TranslationKind::Sentence, "整句"),
                ] {
                    if self.controller.supports_kind(kind) {
                        self.item(KIND, label);
                    }
                }
                SendMessageW(
                    self.control(KIND),
                    CB_SETCURSEL,
                    match self.controller.kind {
                        TranslationKind::Word => 0,
                        TranslationKind::Phrase => 1,
                        TranslationKind::Sentence => 2,
                    },
                    0,
                );
                SendMessageW(self.control(DIRECTION), CB_RESETCONTENT, 0, 0);
                for label in ["中文 → 英文", "英文 → 中文"] {
                    self.item(DIRECTION, label);
                }
                if self.controller.supports_auto() {
                    self.item(DIRECTION, "自动检测 → 英文");
                    self.item(DIRECTION, "自动检测 → 中文");
                }
                SendMessageW(
                    self.control(DIRECTION),
                    CB_SETCURSEL,
                    match self.controller.direction {
                        DirectionChoice::ChineseEnglish => 0,
                        DirectionChoice::EnglishChinese => 1,
                        DirectionChoice::AutoEnglish => 2,
                        DirectionChoice::AutoChinese => 3,
                    },
                    0,
                );
            }
            self.render_settings_center();
            SendMessageW(
                self.control(CONSENT),
                BM_SETCHECK,
                if self.controller.authorized {
                    BST_CHECKED
                } else {
                    BST_UNCHECKED
                } as usize,
                0,
            );
            EnableWindow(
                self.control(KIND),
                i32::from(!self.closing && self.controller.available()),
            );
            EnableWindow(
                self.control(START),
                i32::from(
                    !self.closing
                        && !self.controller.dirty
                        && self.controller.available()
                        && self.controller.supports_kind(self.controller.kind),
                ),
            );
            EnableWindow(
                self.control(COPY),
                i32::from(!self.closing && self.controller.result().is_some()),
            );
            EnableWindow(
                self.control(TEST_CONNECTION),
                i32::from(
                    editable
                        && self.controller.available()
                        && !self.controller.dirty
                        && self.controller.settings.provider.uses_network()
                        && self.controller.authorized,
                ),
            );
            let result = self
                .controller
                .result()
                .map(|r| {
                    let quality = match r.output.quality {
                        QualityStatus::ResearchOnly => "ResearchOnly · 原始研究释义，非正式翻译",
                        QualityStatus::Generated => "Generated · 模型生成，未经独立语言质量验收",
                        QualityStatus::Approved => "Approved · 有向映射",
                        QualityStatus::Pending => "Pending",
                    };
                    format!(
                        "{quality}\r\n提供者：{} · {:?}\r\n数据来源：{}{}\r\n\r\n{}",
                        r.provider.id,
                        r.output.output_kind,
                        r.output.source_ids.join(", "),
                        self.controller
                            .integrity_report()
                            .map(integrity_summary)
                            .unwrap_or_default(),
                        r.output
                            .translated_text
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                            .replace('\n', "\r\n")
                    )
                })
                .unwrap_or_default();
            if result != self.last_result {
                SetWindowTextW(self.control(RESULT), wide(&result).as_ptr());
                self.last_result = result;
            }
            let elapsed = self
                .controller
                .elapsed
                .map(|value| format!(" · 实测 {} ms（含UI观察间隔）", value.as_millis()))
                .unwrap_or_default();
            let worker = self
                .controller
                .worker_snapshot()
                .map(|snapshot| format!(" · 工作进程{}", worker_stage(snapshot.stage)))
                .unwrap_or_default();
            let status = format!(
                "{:?}{elapsed}{worker} · {}{}",
                self.controller.status,
                self.controller.notice,
                self.controller
                    .error
                    .as_ref()
                    .map(|e| format!(" · {e}"))
                    .unwrap_or_default()
            );
            if status != self.last_status {
                SetWindowTextW(self.control(STATUS), wide(&status).as_ptr());
                self.last_status = status;
            }
        }
    }

    unsafe fn render_settings_center(&mut self) {
        unsafe {
            let definitions = &self.controller.definitions;
            EnableWindow(
                self.control(DEFINITION_QUERY),
                i32::from(!definitions.pending && !self.closing),
            );
            EnableWindow(
                self.control(DEFINITION_COPY),
                i32::from(self.controller.definition_text_to_copy().is_some()),
            );
            SetWindowTextW(
                self.control(DEFINITION_STATUS),
                wide(&definitions.notice).as_ptr(),
            );
            if self.last_definitions != definitions.contents {
                let display = definitions.contents.replace('\n', "\r\n");
                SetWindowTextW(self.control(DEFINITION_CONTENT), wide(&display).as_ptr());
                self.last_definitions.clone_from(&definitions.contents);
            }
            let input = &self.controller.input_settings;
            for id in (INPUT_SCHEME..=INPUT_LOAD)
                .chain(INPUT_FUZZY..INPUT_FUZZY + InputFuzzyPair::ALL.len())
                .chain(INPUT_ASCII_PUNCTUATION..=INPUT_SHORTCUT_SELECTION)
            {
                EnableWindow(self.control(id), i32::from(!input.working && !self.closing));
            }
            let input_note = if input.working {
                "正在处理输入设置…"
            } else {
                &input.notice
            };
            SetWindowTextW(self.control(INPUT_NOTE), wide(input_note).as_ptr());
            if self.input_serial != input.serial {
                self.input_serial = input.serial;
                let settings = &input.settings;
                SendMessageW(
                    self.control(INPUT_SCHEME),
                    CB_SETCURSEL,
                    match settings.scheme {
                        InputScheme::Full => 0,
                        InputScheme::Abbreviated => 1,
                        InputScheme::Xiaohe => 2,
                    },
                    0,
                );
                for (id, value) in [
                    (INPUT_PAGE_SIZE, settings.page_size),
                    (INPUT_MAXIMUM, settings.max_candidates),
                ] {
                    SetWindowTextW(self.control(id), wide(&value.to_string()).as_ptr());
                }
                for (id, value) in [
                    (
                        INPUT_SHORTCUT_CANDIDATE,
                        settings.translation_shortcuts.candidate,
                    ),
                    (
                        INPUT_SHORTCUT_SELECTION,
                        settings.translation_shortcuts.selection,
                    ),
                ] {
                    let mut text = [0u16; 2];
                    if let Some(letter) = value {
                        letter.encode_utf16(&mut text);
                    }
                    SetWindowTextW(self.control(id), text.as_ptr());
                }
                for (id, selected) in [
                    (INPUT_CORRECTION, settings.correction),
                    (INPUT_MIXED, settings.mixed_input),
                    (
                        INPUT_ASCII_PUNCTUATION,
                        settings.punctuation == PunctuationPreference::Ascii,
                    ),
                    (INPUT_ANNOTATIONS, settings.candidate_annotations),
                    (INPUT_DEFINITIONS, settings.candidate_definitions),
                ]
                .into_iter()
                .chain(
                    InputFuzzyPair::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(index, pair)| {
                            (INPUT_FUZZY + index, settings.fuzzy_pairs.contains(&pair))
                        }),
                ) {
                    SendMessageW(
                        self.control(id),
                        BM_SETCHECK,
                        if selected { BST_CHECKED } else { BST_UNCHECKED } as usize,
                        0,
                    );
                }
            }

            if self.page == SettingsPage::User {
                self.render_user_settings();
            }

            if self.page == SettingsPage::Resources {
                let controller = &self.controller;
                let editable =
                    controller.dictionary_config.is_some() && !controller.dictionary_saving;
                for id in RESOURCE_SELECT_BASE..=RESOURCE_ENABLE_SUPPLEMENT {
                    EnableWindow(self.control(id), i32::from(editable));
                }
                let supplement_enabled = controller
                    .dictionary_config
                    .as_ref()
                    .is_some_and(|config| config.supplement_enabled);
                if !controller.dictionary_saving {
                    SendMessageW(
                        self.control(RESOURCE_ENABLE_SUPPLEMENT),
                        BM_SETCHECK,
                        if supplement_enabled {
                            BST_CHECKED
                        } else {
                            BST_UNCHECKED
                        } as usize,
                        0,
                    );
                }
                let summary = self.resource_text();
                if summary != self.last_resources {
                    SetWindowTextW(self.control(RESOURCES), wide(&summary).as_ptr());
                    self.last_resources = summary;
                }
            }
        }
    }

    unsafe fn render_user_settings(&mut self) {
        unsafe {
            let user = &self.controller.user_settings;
            let dictionary = &user.dictionary;
            if self.user_directory != user.directory {
                self.user_directory.clone_from(&user.directory);
                self.user_selected = None;
                self.user_page = 0;
            }
            if !user.working {
                SendMessageW(
                    self.control(USER_LEARNING),
                    BM_SETCHECK,
                    if dictionary.learning {
                        BST_CHECKED
                    } else {
                        BST_UNCHECKED
                    } as usize,
                    0,
                );
            }
            if self.user_serial != user.serial {
                self.user_serial = user.serial;
                let page = dictionary.page(&self.user_query, self.user_page);
                self.user_page = page.index;
                self.user_row_ids.clear();
                let list = self.control(USER_CONTENT);
                SendMessageW(list, LB_RESETCONTENT, 0, 0);
                for entry in page.entries {
                    let state = if entry.enabled { "启用" } else { "停用" };
                    let row = format!("{} · {} · {state}", entry.text, entry.pinyin);
                    let position =
                        SendMessageW(list, LB_ADDSTRING, 0, wide(&row).as_ptr() as isize);
                    if position >= 0 {
                        self.user_row_ids.push(entry.id.clone());
                        if self.user_selected.as_ref() == Some(&entry.id) {
                            SendMessageW(list, LB_SETCURSEL, position as usize, 0);
                        }
                    }
                }
                if self
                    .user_selected
                    .as_ref()
                    .is_some_and(|id| !self.user_row_ids.contains(id))
                {
                    self.user_selected = None;
                }
                let generation = dictionary
                    .generation
                    .map_or_else(|| "—".into(), |n| n.to_string());
                let summary = format!(
                    "匹配 {} 条 · {}/{} 页 · 磁盘代次 {generation}",
                    page.matches,
                    page.index + 1,
                    page.pages
                );
                SetWindowTextW(self.control(USER_SUMMARY), wide(&summary).as_ptr());
                EnableWindow(self.control(USER_PREVIOUS), i32::from(page.index > 0));
                EnableWindow(
                    self.control(USER_NEXT),
                    i32::from(page.index + 1 < page.pages),
                );
            }
            let available = !user.working && !self.closing && !user.needs_refresh;
            let editable =
                available && dictionary.generation.is_some() && !dictionary.recovery_required;
            for id in USER_OPEN..=USER_CLEAR_LEARNING {
                let enabled = match id {
                    USER_OPEN => !user.working && !self.closing,
                    USER_EDIT | USER_REMOVE => editable && self.user_selected.is_some(),
                    USER_RECOVER => {
                        available && dictionary.recovery_required && !dictionary.backups.is_empty()
                    }
                    _ => editable,
                };
                EnableWindow(self.control(id), i32::from(enabled));
            }
            EnableWindow(
                self.control(USER_TOGGLE),
                i32::from(editable && self.user_selected.is_some()),
            );
            let notice = if user.working {
                "正在后台处理用户词库…".to_owned()
            } else {
                let mut notice = user.notice.clone();
                if dictionary.recovery_required {
                    notice.push_str(&format!("\r\n可恢复代次 {:?}", dictionary.backups));
                }
                notice
            };
            SetWindowTextW(self.control(USER_NOTE), wide(&notice).as_ptr());
        }
    }

    fn resource_text(&self) -> String {
        use std::fmt::Write as _;
        let mut summary = String::from("输入词典运行时\r\n");
        let _ = writeln!(summary, "{}\r", self.controller.dictionary_notice);
        if let Some(config) = &self.controller.dictionary_config {
            let digest = |artifact: Option<&cloudleaf_settings::DictionaryArtifact>| {
                artifact
                    .map(|file| file.sha256().to_owned())
                    .unwrap_or_else(|| "未记录".into())
            };
            let _ = write!(
                summary,
                "已保存修订：{}\r\n已选基础 SHA-256：{}\r\n基础回退 SHA-256：{}\r\n已选补充 SHA-256：{}\r\n补充回退 SHA-256：{}\r\n补充开关：{}\r\n",
                config.revision,
                digest(config.base.as_ref()),
                digest(config.previous_base.as_ref()),
                digest(config.supplement.as_ref()),
                digest(config.previous_supplement.as_ref()),
                if config.supplement_enabled {
                    "开"
                } else {
                    "关"
                }
            );
        }
        if self.controller.dictionary_hosts.is_empty() {
            summary.push_str("未收到在线宿主的词典状态\r\n");
        }
        for host in &self.controller.dictionary_hosts {
            let status = host.state.label();
            let _ = write!(
                summary,
                "\r\n宿主 {} · PID {} · {}\r\n希望修订 {} · 生效修订 {} · 快照代次 {}\r\n实际快照 SHA-256 {}\r\n输入模型 {}\r\n用户词库代次 {}\r\n{}\r\n",
                host.host_id,
                host.process_id,
                status,
                host.desired_revision,
                host.active_revision,
                host.generation,
                host.active.snapshot_sha256,
                host.active.model_sha256.as_deref().unwrap_or("结构排序"),
                host.user_generation
                    .map_or_else(|| "未发布用户层".into(), |n| n.to_string()),
                host.error.as_deref().unwrap_or("")
            );
            if let Some(directory) = &host.configuration_directory {
                let _ = writeln!(summary, "配置目录：{}\r", directory.display());
            }
            if let Some(directory) = &host.user_directory {
                let _ = writeln!(summary, "用户词库目录：{}\r", directory.display());
            }
            if let Some(error) = &host.user_error {
                let _ = writeln!(summary, "用户词库：{error}\r");
            }
            render_dictionary_identity(&mut summary, "基础", &host.active.base);
            if let Some(supplement) = &host.active.supplement {
                render_dictionary_identity(&mut summary, "补充", supplement);
            } else {
                summary.push_str("补充未生效\r\n");
            }
        }
        summary.push_str("\r\n翻译提供者\r\n");
        if let Some(identity) = self.controller.provider_identity() {
            let _ = write!(
                summary,
                "标识：{}\r\n版本或校验：{}\r\n",
                identity.id, identity.version
            );
        } else {
            summary.push_str("当前没有可用的翻译提供者\r\n");
        }
        if let Some(snapshot) = self.controller.worker_snapshot() {
            let _ = write!(summary, "\r\nWorker {}\r\n", worker_stage(snapshot.stage));
            if let Some(model) = snapshot.model_identity {
                let _ = write!(summary, "已观测模型：{model}\r\n");
            }
            if let Some(metrics) = snapshot.metrics {
                let _ = write!(
                    summary,
                    "实际线程：{}\r\n载入：{} ms\r\n推理：{} ms\r\n",
                    metrics.compute_threads,
                    metrics.load_ns / 1_000_000,
                    metrics.inference_ns / 1_000_000
                );
            }
            if let Some(pid) = snapshot.child_pid {
                let _ = write!(summary, "进程：{pid}\r\n");
            }
        }
        if let Some(error) = self.controller.error.as_ref() {
            let _ = write!(summary, "\r\n当前错误：{error}\r\n");
        }
        summary.push_str("\r\n输入设置状态\r\n");
        summary.push_str(&self.controller.input_settings.notice);
        summary.push_str("\r\n");
        summary.push_str(self.controller.runtime_notice);
        for receipt in &self.controller.runtime_settings {
            let config = &receipt.active;
            let scheme = match config.scheme {
                InputScheme::Full => "全拼",
                InputScheme::Abbreviated => "简拼",
                InputScheme::Xiaohe => "小鹤双拼",
            };
            let fuzzy = config
                .fuzzy_pairs
                .iter()
                .map(|pair| pair.label())
                .collect::<Vec<_>>()
                .join("、");
            let chord = |letter: Option<char>| {
                letter.map_or_else(
                    || "关闭".into(),
                    |letter| format!("Ctrl+Alt+Shift+{letter}"),
                )
            };
            let _ = write!(
                summary,
                "\r\n宿主 {} · PID {} · {}\r\n生效 {} · 代次 {} · 待应用 {}\r\n{scheme} · 模糊音 {} · 纠错 {} · 混排 {} · 每页 {} / 上限 {}\r\n标点 {} · 候选注释 {} · 显式释义 {}\r\n请求的翻译快捷键 中译英 {} / 英译中 {}\r\n快照 {}\r\n{}\r\n",
                receipt.host_id,
                receipt.process_id,
                receipt.status.label(),
                config.revision,
                receipt.generation,
                receipt
                    .pending_revision
                    .map_or_else(|| "—".into(), |revision| revision.to_string()),
                if fuzzy.is_empty() { "关" } else { &fuzzy },
                if config.correction { "开" } else { "关" },
                if config.mixed_input { "开" } else { "关" },
                config.page_size,
                config.max_candidates,
                if config.punctuation == PunctuationPreference::Ascii {
                    "半角"
                } else {
                    "中文"
                },
                if config.candidate_annotations {
                    "显示"
                } else {
                    "隐藏"
                },
                if config.candidate_definitions {
                    "允许"
                } else {
                    "关闭"
                },
                chord(config.translation_shortcuts.candidate),
                chord(config.translation_shortcuts.selection),
                receipt.dictionary_version.as_deref().unwrap_or("未报告"),
                receipt.reason.map_or("", |reason| reason.label())
            );
            if let Some(directory) = &receipt.configuration_directory {
                let _ = writeln!(summary, "配置目录：{}\r", directory.display());
            }
        }
        for (i, role) in ["基础词典", "补充词典"].into_iter().enumerate() {
            let _ = write!(
                summary,
                "\r\n{role} · 只读 · {}\r\n",
                if self.controller.resource_notice[i].is_empty() {
                    "尚未核验"
                } else {
                    self.controller.resource_notice[i]
                }
            );
            if let Some(identity) = &self.controller.resources[i] {
                let _ = write!(
                    summary,
                    "最近通过的版本：{} · {} 条 · {} 字节\r\n内容版本 SHA-256 {}\r\n声明来源 {}\r\n查看不会切换宿主已加载词典\r\n",
                    identity.name,
                    identity.entries,
                    identity.bytes,
                    identity.sha256,
                    identity.sources.join("、")
                );
            }
        }
        let user = &self.controller.user_settings;
        let _ = write!(
            summary,
            "\r\n已读取的设置目录用户词库 · 本地用户数据\r\n磁盘代次 {} · {} 条\r\n{}\r\n",
            user.dictionary
                .generation
                .map_or_else(|| "未打开".into(), |generation| generation.to_string()),
            user.dictionary.entries.len(),
            user.notice
        );
        summary.push_str("活动用户代次见各宿主回执，回执未绑定设置目录。\r\n");
        summary
    }
}

fn render_dictionary_identity(summary: &mut String, role: &str, identity: &DictionaryIdentity) {
    use std::fmt::Write as _;
    let _ = write!(
        summary,
        "{role} {} · 来源 {} · 许可 {} · {}\r\nRuntime SHA-256 {}\r\n来源原件 SHA-256 {}\r\n来源锁 SHA-256 {}\r\n许可证 SHA-256 {}\r\n",
        identity.version,
        identity.source_id,
        identity.license_id,
        identity.admission.label(),
        identity.runtime_sha256,
        identity.source_sha256.as_deref().unwrap_or("未报告"),
        identity.source_lock_sha256.as_deref().unwrap_or("未报告"),
        identity.license_sha256.as_deref().unwrap_or("未报告"),
    );
}

fn selected_direction(value: isize) -> DirectionChoice {
    match value {
        1 => DirectionChoice::EnglishChinese,
        2 => DirectionChoice::AutoEnglish,
        3 => DirectionChoice::AutoChinese,
        _ => DirectionChoice::ChineseEnglish,
    }
}

fn worker_stage(stage: cloudleaf_translation::WorkerStage) -> &'static str {
    use cloudleaf_translation::WorkerStage::*;
    match stage {
        NotStarted => "尚未启动",
        Starting => "正在启动",
        Verifying => "正在验证模型资源",
        Loading => "正在加载模型",
        Ready => "已就绪",
        Translating => "正在翻译",
        Cancelling => "正在取消请求",
        Failed => "发生错误",
        Closing => "正在关闭",
        Stopped => "已停止",
    }
}

fn integrity_summary(report: &cloudleaf_translation_integrity::IntegrityReport) -> String {
    let mut labels: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.status.requires_acknowledgement())
        .map(|finding| (finding.kind.label(), finding.status.label()))
        .collect();
    labels.sort_unstable();
    labels.dedup();
    if labels.is_empty() {
        return String::new();
    }
    let details = labels
        .into_iter()
        .map(|(kind, status)| format!("{kind}（{status}）"))
        .collect::<Vec<_>>()
        .join("、");
    format!("\r\n完整性提示：{details}。请核对原文。")
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
unsafe fn read_text(hwnd: HWND, limit: usize) -> Result<String, TranslationError> {
    unsafe {
        let size = GetWindowTextLengthW(hwnd) as usize;
        if size > limit {
            return Err(TranslationError::InputTooLong);
        }
        let mut bytes = vec![0u16; size + 1];
        let count = GetWindowTextW(hwnd, bytes.as_mut_ptr(), bytes.len() as i32) as usize;
        let value = String::from_utf16(&bytes[..count]).map_err(|_| TranslationError::InvalidInput);
        bytes.zeroize();
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    struct NativeWindow(HWND);
    impl Drop for NativeWindow {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }

    #[test]
    fn native_kind_control_uses_capabilities_instead_of_provider_label() {
        let directory =
            std::env::temp_dir().join(format!("cloudleaf-r13-mode-{}", std::process::id()));
        let mut controller = PanelController::new(
            directory.clone(),
            None,
            Arc::new(WindowsCredentialStore::default()),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while controller.settings_serial == 0 {
            controller.tick();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        controller
            .apply(Settings {
                provider: ProviderChoice::Online,
                endpoint: "https://example.invalid/v1/chat/completions".into(),
                model: "mechanism-no-network-request".into(),
                network_enabled: true,
                ..Settings::default()
            })
            .unwrap();
        while !controller.available() {
            controller.tick();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        // 此处只核渲染与能力契约；没有提交请求，不冒充真实离线推理。
        controller.settings.provider = ProviderChoice::OfflineModel;
        unsafe {
            let window = NativeWindow(CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("R13 capability fixture").as_ptr(),
                0,
                0,
                0,
                1120,
                920,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!window.0.is_null());
            let mut state = WindowState::new(controller, window.0, directory);
            state.create_controls(window.0);
            state.render();
            assert_eq!(SendMessageW(state.control(KIND), CB_GETCOUNT, 0, 0), 3);
            assert_ne!(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(
                    state.control(KIND)
                ),
                0,
                "具备三种任务能力时应允许选择整句模式"
            );
            state.controller.begin_close();
        }
    }

    #[test]
    fn rendering_unavailable_provider_preserves_status_and_error() {
        let directory =
            std::env::temp_dir().join(format!("cloudleaf-r12-unavailable-{}", std::process::id()));
        let mut controller = PanelController::new(
            directory.clone(),
            None,
            Arc::new(WindowsCredentialStore::default()),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while controller.settings_serial == 0 {
            controller.tick();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        controller.kind = TranslationKind::Phrase;
        controller.status = crate::controller::ViewStatus::ProviderUnavailable;
        let error = controller.error.clone();
        unsafe {
            let window = NativeWindow(CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("R12 unavailable state fixture").as_ptr(),
                0,
                0,
                0,
                1120,
                850,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!window.0.is_null());
            let mut state = WindowState::new(controller, window.0, directory);
            state.create_controls(window.0);
            state.render();
            assert_eq!(
                state.controller.status,
                crate::controller::ViewStatus::ProviderUnavailable
            );
            assert_eq!(state.controller.error, error, "渲染不能清除提供者错误");
            state.controller.begin_close();
        }
    }

    #[test]
    fn cancel_and_delete_clear_unsaved_password_text() {
        let directory =
            std::env::temp_dir().join(format!("cloudleaf-r12-password-{}", std::process::id()));
        let mut controller = PanelController::new(
            directory.clone(),
            None,
            Arc::new(WindowsCredentialStore::default()),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while controller.settings_serial == 0 {
            controller.tick();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        unsafe {
            let window = NativeWindow(CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("R12 password lifecycle fixture").as_ptr(),
                0,
                0,
                0,
                1120,
                850,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!window.0.is_null());
            let mut state = WindowState::new(controller, window.0, directory);
            state.create_controls(window.0);
            state.render();
            // endpoint为空，删除仅验证UI清理，不会访问任何生产凭据。
            for action in [CANCEL, DELETE_KEY, RESET] {
                SetWindowTextW(
                    state.control(KEY),
                    wide("unsaved-mechanism-secret").as_ptr(),
                );
                state.command(window.0, action);
                assert_eq!(
                    GetWindowTextLengthW(state.control(KEY)),
                    0,
                    "取消、删除、重置不得保留未保存密钥"
                );
            }
            state.controller.begin_close();
        }
    }

    #[test]
    fn refresh_preserves_native_selection_until_the_change_notification() {
        let directory =
            std::env::temp_dir().join(format!("cloudleaf-r12-native-{}", std::process::id()));
        let mut controller = PanelController::new(
            directory.clone(),
            None,
            Arc::new(WindowsCredentialStore::default()),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while controller.settings_serial == 0 {
            controller.tick();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        unsafe {
            let window = NativeWindow(CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("R12 native control regression").as_ptr(),
                0,
                0,
                0,
                1120,
                850,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!window.0.is_null());
            let mut state = WindowState::new(controller, window.0, directory);
            state.create_controls(window.0);
            state.render();
            SendMessageW(state.control(DIRECTION), CB_SETCURSEL, 1, 0);
            state.render();
            assert_eq!(
                SendMessageW(state.control(DIRECTION), CB_GETCURSEL, 0, 0),
                1,
                "刷新不能覆盖用户尚在选择的方向"
            );
            state.command(window.0, ((CBN_SELCHANGE as usize) << 16) | DIRECTION);
            assert_eq!(state.controller.direction, DirectionChoice::EnglishChinese);
            state.controller.begin_close();
        }
    }
}
