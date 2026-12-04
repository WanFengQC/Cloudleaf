//! TSF 自己管理的语言栏菜单，不占用系统默认快捷键。
use super::{
    SERVICE_ID, boundary,
    service::Lease,
    session::{Host, Shared, native_translation::Command},
};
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
            let mode = self.host.upgrade().map(|host| host.native_input_mode());
            let mode_flags = |target| match mode {
                Some((current, true)) if current == target => TF_LBMENUF_CHECKED,
                Some((_, true)) => 0,
                _ => TF_LBMENUF_GRAYED,
            };
            for (id, label, flags) in [
                (1, "翻译当前中文候选", 0),
                (2, "翻译文档选中的英文", 0),
                (3, "取消翻译并保留原文", 0),
                (4, "中文输入", mode_flags(InputMode::Chinese)),
                (5, "英文输入", mode_flags(InputMode::English)),
            ] {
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

pub(super) struct Shortcuts {
    manager: ITfKeystrokeMgr,
    keys: Vec<(GUID, TF_PRESERVEDKEY, Command)>,
}

impl Shortcuts {
    pub fn attach(manager: &ITfThreadMgr, client: u32) -> Result<Self> {
        let values = [
            (
                CANDIDATE_KEY,
                "CLOUDLEAF_TSF_TRANSLATE_CANDIDATE",
                Command::Candidate,
            ),
            (
                SELECTION_KEY,
                "CLOUDLEAF_TSF_TRANSLATE_SELECTION",
                Command::Selection,
            ),
        ];
        let mut value = Self {
            manager: manager.cast()?,
            keys: Vec::new(),
        };
        for (guid, name, command) in values {
            let Some(key) = std::env::var(name).ok().as_deref().and_then(opt_in_key) else {
                continue;
            };
            if value
                .keys
                .iter()
                .any(|(_, known, _)| known.uVKey == key.uVKey)
            {
                continue;
            }
            let label: Vec<_> = "云笺翻译".encode_utf16().collect();
            // 安全：框架拒绝已保留的键。失败不撤销其他服务的键，也不启用此命令。
            if unsafe { value.manager.PreserveKey(client, &guid, &key, &label) }.is_ok() {
                value.keys.push((guid, key, command));
            }
        }
        Ok(value)
    }

    pub fn command(&self, guid: GUID) -> Option<Command> {
        self.keys
            .iter()
            .find_map(|(registered, _, command)| (*registered == guid).then_some(*command))
    }
}

impl Drop for Shortcuts {
    fn drop(&mut self) {
        // 安全：仅撤销本实例实际成功登记的组合。
        for (guid, key, _) in &self.keys {
            unsafe {
                let _ = self.manager.UnpreserveKey(guid, key);
            }
        }
    }
}

fn opt_in_key(value: &str) -> Option<TF_PRESERVEDKEY> {
    let letter = value.strip_prefix("Ctrl+Alt+Shift+")?.as_bytes();
    match letter {
        [value] if value.is_ascii_uppercase() => Some(TF_PRESERVEDKEY {
            uVKey: u32::from(*value),
            uModifiers: TF_MOD_CONTROL | TF_MOD_ALT | TF_MOD_SHIFT,
        }),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn round40_shortcuts_require_explicit_user_chord_and_preserve_research_keys() {
    assert!(opt_in_key("").is_none());
    assert!(opt_in_key("Ctrl+Alt+Shift+F9").is_none());
    assert!(opt_in_key("Ctrl+Alt+Shift+F10").is_none());
    assert!(opt_in_key("Win+Space").is_none());
    assert_eq!(
        opt_in_key("Ctrl+Alt+Shift+Q").unwrap().uVKey,
        u32::from(b'Q')
    );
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
