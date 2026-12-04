//! TSF 自己管理的语言栏菜单，不占用系统默认快捷键。
use super::{
    SERVICE_ID, boundary,
    service::Lease,
    session::{Host, Shared, native_translation::Command},
};
use cloudleaf_settings::TranslationShortcuts;
use cloudleaf_types::InputMode;
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};
use windows::Win32::{
    Foundation::{E_FAIL, E_POINTER, POINT, RECT},
    Graphics::Gdi::HBITMAP,
    UI::{
        TextServices::*,
        WindowsAndMessaging::{HICON, IDI_APPLICATION, LoadIconW},
    },
};
use windows_core::{BOOL, BSTR, Error, GUID, Interface, Ref, Result, implement};

const ITEM: GUID = GUID::from_u128(0x6fe409a0_af3e_4b99_9631_278ca331fe2d);

pub(super) struct Registration {
    manager: ITfLangBarItemMgr,
    item: ITfLangBarItem,
    current: Rc<Cell<bool>>,
}

impl Registration {
    pub fn attach(manager: &ITfThreadMgr, host: &Shared) -> Result<Self> {
        let manager: ITfLangBarItemMgr = manager.cast()?;
        let current = Rc::new(Cell::new(true));
        let button: ITfLangBarItemButton = Menu {
            host: Rc::downgrade(host),
            current: current.clone(),
            shown: Cell::new(true),
            _lease: Lease::new(),
        }
        .into();
        let item: ITfLangBarItem = button.cast()?;
        // 安全：在 TSF apartment 注册仅此服务自有的 COM 项。
        unsafe {
            manager.AddItem(&item)?;
        }
        Ok(Self {
            manager,
            item,
            current,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.current.set(false);
        // 安全：只从原 manager 撤销本次登记的项目。
        unsafe {
            let _ = self.manager.RemoveItem(&self.item);
        }
    }
}

#[implement(ITfLangBarItemButton, Agile = false)]
struct Menu {
    host: Weak<Host>,
    current: Rc<Cell<bool>>,
    shown: Cell<bool>,
    _lease: Lease,
}

impl ITfLangBarItem_Impl for Menu_Impl {
    fn GetInfo(&self, info: *mut TF_LANGBARITEMINFO) -> Result<()> {
        boundary(|| {
            if info.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            let mut description = [0u16; 32];
            for (slot, value) in description.iter_mut().zip("云笺翻译".encode_utf16()) {
                *slot = value;
            }
            // 安全：TSF 提供一个非空可写结果槽。
            unsafe {
                info.write(TF_LANGBARITEMINFO {
                    clsidService: SERVICE_ID,
                    guidItem: ITEM,
                    dwStyle: TF_LBI_STYLE_BTN_MENU | TF_LBI_STYLE_SHOWNINTRAY,
                    ulSort: 0,
                    szDescription: description,
                });
            }
            Ok(())
        })
    }

    fn GetStatus(&self) -> Result<u32> {
        Ok(if !self.current.get() || !self.shown.get() {
            TF_LBI_STATUS_HIDDEN
        } else {
            0
        })
    }

    fn Show(&self, shown: BOOL) -> Result<()> {
        self.shown.set(shown.as_bool());
        Ok(())
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        Ok(BSTR::from("云笺翻译"))
    }
}

impl ITfLangBarItemButton_Impl for Menu_Impl {
    fn OnClick(&self, _: TfLBIClick, _: &POINT, _: *const RECT) -> Result<()> {
        Ok(())
    }

    fn InitMenu(&self, menu: Ref<ITfMenu>) -> Result<()> {
        boundary(|| {
            let menu = menu
                .as_ref()
                .ok_or_else(|| Error::from_hresult(E_POINTER))?;
            if !self.current.get() {
                return Ok(());
            }
            let host = self.host.upgrade();
            let mode = host.as_ref().map(|host| host.native_input_mode());
            let mode_flags = |target| match mode {
                Some((current, true)) if current == target => TF_LBMENUF_CHECKED,
                Some((_, true)) => 0,
                _ => TF_LBMENUF_GRAYED,
            };
            let mut items = vec![
                (1, "翻译当前中文候选", 0),
                (2, "翻译文档选中的英文", 0),
                (3, "取消翻译并保留原文", 0),
                (4, "中文输入", mode_flags(InputMode::Chinese)),
                (5, "英文输入", mode_flags(InputMode::English)),
            ];
            if let Some(host) = host.as_ref() {
                if let Some(message) = host.native_shortcut_notice() {
                    items.push((6, message, TF_LBMENUF_GRAYED));
                }
                items.push((7, host.native_resource_notice(), TF_LBMENUF_GRAYED));
            }
            for (id, label, flags) in items {
                let text: Vec<u16> = label.encode_utf16().collect();
                // 安全：同线程 TSF 菜单，只传有效 UTF-16 标签。
                unsafe {
                    menu.AddMenuItem(
                        id,
                        flags,
                        HBITMAP::default(),
                        HBITMAP::default(),
                        &text,
                        std::ptr::null_mut(),
                    )?;
                }
            }
            Ok(())
        })
    }

    fn OnMenuSelect(&self, id: u32) -> Result<()> {
        boundary(|| {
            if !self.current.get() {
                return Ok(());
            }
            let Some(host) = self.host.upgrade() else {
                return Ok(());
            };
            let command = match id {
                1 => Command::Candidate,
                2 => Command::Selection,
                3 => Command::Cancel,
                4 => return host.set_native_input_mode(InputMode::Chinese),
                5 => return host.set_native_input_mode(InputMode::English),
                _ => return Err(Error::from_hresult(E_FAIL)),
            };
            #[cfg(test)]
            let show = !host.translation_fixture_active();
            #[cfg(not(test))]
            let show = true;
            host.translation_command(command, show)
        })
    }

    fn GetIcon(&self) -> Result<HICON> {
        // 安全：系统共享图标复制为单独的调用方所有句柄。
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::CopyIcon(LoadIconW(None, IDI_APPLICATION)?)
        }
    }

    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from("云笺翻译"))
    }
}

const CANDIDATE_KEY: GUID = GUID::from_u128(0x6fe409a1_af3e_4b99_9631_278ca331fe2d);
const SELECTION_KEY: GUID = GUID::from_u128(0x6fe409a2_af3e_4b99_9631_278ca331fe2d);
const COMMANDS: [(GUID, Command); 2] = [
    (CANDIDATE_KEY, Command::Candidate),
    (SELECTION_KEY, Command::Selection),
];

pub(super) struct Shortcuts {
    manager: ITfKeystrokeMgr,
    requested: TranslationShortcuts,
    keys: [Option<TF_PRESERVEDKEY>; 2],
}

impl Shortcuts {
    pub fn attach(manager: &ITfThreadMgr) -> Result<Self> {
        Ok(Self {
            manager: manager.cast()?,
            requested: TranslationShortcuts::default(),
            keys: [None, None],
        })
    }

    pub fn requested(&self) -> TranslationShortcuts {
        self.requested
    }

    pub fn apply(&mut self, client: u32, requested: TranslationShortcuts) {
        let keys = [requested.candidate, requested.selection].map(approved_chord);
        self.requested = requested;
        for ((guid, _), (current, desired)) in COMMANDS.iter().zip(self.keys.iter_mut().zip(keys)) {
            // 无法撤销的登记仍保留，命令按请求身份检查后才接管。
            if let Some(key) = current.as_ref()
                && Some(*key) != desired
                && unsafe { self.manager.UnpreserveKey(guid, key) }.is_ok()
            {
                *current = None;
            }
        }
        let label: Vec<_> = "云笺翻译".encode_utf16().collect();
        for ((guid, _), (current, desired)) in COMMANDS.iter().zip(self.keys.iter_mut().zip(keys)) {
            // 安全：框架拒绝已保留的键。失败不撤销其他服务的键，也不启用此命令。
            if current.is_none()
                && let Some(key) = desired
                && unsafe { self.manager.PreserveKey(client, guid, &key, &label) }.is_ok()
            {
                *current = Some(key);
            }
        }
    }

    pub fn command(&self, guid: GUID) -> Option<Command> {
        let (index, (_, command)) = COMMANDS
            .iter()
            .enumerate()
            .find(|(_, (id, _))| *id == guid)?;
        let desired = [self.requested.candidate, self.requested.selection][index];
        self.keys[index]
            .filter(|key| Some(*key) == approved_chord(desired))
            .map(|_| *command)
    }

    pub fn rejected(&self) -> bool {
        let requested = [self.requested.candidate, self.requested.selection].map(approved_chord);
        self.keys != requested
    }
}

impl Drop for Shortcuts {
    fn drop(&mut self) {
        // 安全：仅撤销本实例实际成功登记的组合。
        for ((guid, _), key) in COMMANDS.iter().zip(&self.keys) {
            if let Some(key) = key {
                unsafe {
                    let _ = self.manager.UnpreserveKey(guid, key);
                }
            }
        }
    }
}

fn approved_chord(letter: Option<char>) -> Option<TF_PRESERVEDKEY> {
    letter
        .filter(char::is_ascii_uppercase)
        .map(|letter| TF_PRESERVEDKEY {
            uVKey: u32::from(letter),
            uModifiers: TF_MOD_CONTROL | TF_MOD_ALT | TF_MOD_SHIFT,
        })
}

#[cfg(test)]
#[test]
fn round40_shortcuts_require_explicit_user_chord_and_preserve_research_keys() {
    assert!(approved_chord(None).is_none());
    assert!(approved_chord(Some('9')).is_none());
    assert!(approved_chord(Some('0')).is_none());
    assert!(approved_chord(Some(' ')).is_none());
    assert_eq!(approved_chord(Some('Q')).unwrap().uVKey, u32::from(b'Q'));
}

#[cfg(test)]
pub(in crate::native) fn menu_for_review(host: &Shared) -> ITfLangBarItemButton {
    Menu {
        host: Rc::downgrade(host),
        current: Rc::new(Cell::new(true)),
        shown: Cell::new(true),
        _lease: Lease::new(),
    }
    .into()
}
