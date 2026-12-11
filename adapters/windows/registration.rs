//! 当前用户显式注册；只管理 Cloudleaf 自己的 CLSID、profile 与类别。
use super::{LANGUAGE, PROFILE_ID, SERVICE_ID};
use std::io::{Read, Write};
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path};
use windows::Win32::{
    Foundation::*,
    System::{Com::*, Registry::*},
    UI::{Input::KeyboardAndMouse::HKL, TextServices::*},
};
use windows_core::{Error, PCWSTR, Result};

const KEY: &str = "Software\\Classes\\CLSID\\{F573E0D6-2C67-4FD8-A75A-7A58278DC1B0}";
const SERVICE_DISPLAY_NAME: &str = "云笺 Cloudleaf 输入服务";
const PROFILE_DISPLAY_NAME: &str = "云笺 Cloudleaf";

/// 本轮显式声明的 TSF 类别；IMMERSIVESUPPORT 与 SYSTRAYSUPPORT 留待真机与标准托盘模式项就绪后评估。
const REGISTERED_CATEGORIES: [windows_core::GUID; 3] = [
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
];

trait RegistryOps {
    fn com_exists(&self) -> Result<bool>;
    fn tip_exists(&self) -> Result<bool>;
    fn reserve_com(&self) -> Result<()>;
    fn write_com_server(&self, dll_path: &str, service_name: &str) -> Result<()>;
    fn remove_com(&self) -> Result<()>;
    fn register_tip(&self) -> Result<()>;
    fn unregister_tip(&self) -> Result<()>;
    fn add_profile(&self, profile_name: &str) -> Result<()>;
    fn enable_profile(&self) -> Result<()>;
    fn remove_profile(&self) -> Result<()>;
    fn register_category(&self, category: &windows_core::GUID) -> Result<()>;
    fn unregister_category(&self, category: &windows_core::GUID) -> Result<()>;
}

struct SystemOps {
    profiles: ITfInputProcessorProfiles,
    categories: ITfCategoryMgr,
}

impl SystemOps {
    fn open() -> Result<Self> {
        Ok(Self {
            profiles: profiles()?,
            categories: categories()?,
        })
    }
}

impl RegistryOps for SystemOps {
    fn com_exists(&self) -> Result<bool> {
        registered_com()
    }

    fn tip_exists(&self) -> Result<bool> {
        // 安全：枚举系统已登记服务，只比较 GUID，不读取用户输入。
        unsafe {
            let enumerator = self.profiles.EnumInputProcessorInfo()?;
            loop {
                let mut ids = [windows_core::GUID::zeroed()];
                let mut fetched = 0;
                enumerator.Next(&mut ids, Some(&mut fetched)).ok()?;
                if fetched == 0 {
                    return Ok(false);
                }
                if ids[0] == SERVICE_ID {
                    return Ok(true);
                }
            }
        }
    }

    fn reserve_com(&self) -> Result<()> {
        reserve_com()
    }

    fn write_com_server(&self, dll_path: &str, service_name: &str) -> Result<()> {
        value(KEY, None, service_name)?;
        value(&format!("{KEY}\\InprocServer32"), None, dll_path)?;
        value(
            &format!("{KEY}\\InprocServer32"),
            Some("ThreadingModel"),
            "Apartment",
        )
    }

    fn remove_com(&self) -> Result<()> {
        remove_com()
    }

    fn register_tip(&self) -> Result<()> {
        // 安全：GUID 固定，仅注册云笺自身 CLSID。
        unsafe { self.profiles.Register(&SERVICE_ID) }
    }

    fn unregister_tip(&self) -> Result<()> {
        unsafe { self.profiles.Unregister(&SERVICE_ID) }
    }

    fn add_profile(&self, profile_name: &str) -> Result<()> {
        let description: Vec<u16> = profile_name.encode_utf16().collect();
        // 安全：UTF16 切片长度由绑定生成；不设默认 profile。
        unsafe {
            self.profiles.AddLanguageProfile(
                &SERVICE_ID,
                LANGUAGE,
                &PROFILE_ID,
                &description,
                &[],
                0,
            )
        }
    }

    fn enable_profile(&self) -> Result<()> {
        unsafe {
            self.profiles
                .EnableLanguageProfile(&SERVICE_ID, LANGUAGE, &PROFILE_ID, true)
        }
    }

    fn remove_profile(&self) -> Result<()> {
        unsafe {
            self.profiles
                .RemoveLanguageProfile(&SERVICE_ID, LANGUAGE, &PROFILE_ID)
        }
    }

    fn register_category(&self, category: &windows_core::GUID) -> Result<()> {
        unsafe {
            self.categories
                .RegisterCategory(&SERVICE_ID, category, &SERVICE_ID)
        }
    }

    fn unregister_category(&self, category: &windows_core::GUID) -> Result<()> {
        unsafe {
            self.categories
                .UnregisterCategory(&SERVICE_ID, category, &SERVICE_ID)
        }
    }
}
fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}
struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        // 安全：管理进程的主线程独占初始化并成对 CoUninitialize。
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // 安全：只匹配本对象成功的初始化。
        unsafe {
            CoUninitialize();
        }
    }
}
fn value(path: &str, name: Option<&str>, text: &str) -> Result<()> {
    let p = wide(path);
    let n = name.map(wide);
    let t = wide(text);
    let mut key = HKEY::default();
    // 安全：UTF16 缓冲区有效且以零结尾，创建 HKCU 内准确路径。
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(p.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let bytes = std::slice::from_raw_parts(t.as_ptr().cast::<u8>(), t.len() * 2);
        let result = RegSetValueExW(
            key,
            n.as_ref()
                .map(|v| PCWSTR(v.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            None,
            REG_SZ,
            Some(bytes),
        )
        .ok();
        let _ = RegCloseKey(key);
        result
    }
}
fn remove_com() -> Result<()> {
    let p = wide(KEY);
    // 安全：常量路径仅指向本服务，递归删除不会越过该 CLSID。
    unsafe {
        let status = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()));
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        status.ok()
    }
}
fn profiles() -> Result<ITfInputProcessorProfiles> {
    // 安全：管理线程已初始化 COM；系统类由 Windows 提供。
    unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER) }
}
fn categories() -> Result<ITfCategoryMgr> {
    // 安全：同上。
    unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER) }
}
fn register(dll: &Path) -> Result<()> {
    if !dll.is_absolute() || !dll.is_file() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let path = dll
        .to_str()
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
    let ops = SystemOps::open()?;
    register_with(&ops, path)
}

fn register_with(ops: &impl RegistryOps, path: &str) -> Result<()> {
    if ops.com_exists()? {
        return Err(Error::new(
            windows_core::HRESULT::from_win32(ERROR_ALREADY_EXISTS.0),
            "已有 Cloudleaf COM 注册，请先检查并显式卸载",
        ));
    }
    if ops.tip_exists()? {
        return Err(Error::new(E_FAIL, "已有同 GUID 的 TSF 服务，拒绝覆盖"));
    }
    ops.reserve_com()?;
    let mut registered_tip = false;
    let mut added_profile = false;
    let mut registered_categories: Vec<windows_core::GUID> = Vec::new();
    let result = (|| {
        ops.write_com_server(path, SERVICE_DISPLAY_NAME)?;
        ops.register_tip()?;
        registered_tip = true;
        ops.add_profile(PROFILE_DISPLAY_NAME)?;
        added_profile = true;
        ops.enable_profile()?;
        for category in REGISTERED_CATEGORIES {
            ops.register_category(&category)?;
            registered_categories.push(category);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        // 严格按注册逆序撤销本次已成功的每一步，不跳过后续清理。
        for category in registered_categories.iter().rev() {
            collect(&mut failures, ops.unregister_category(category));
        }
        if added_profile {
            collect(&mut failures, ops.remove_profile());
        }
        if registered_tip {
            collect(&mut failures, ops.unregister_tip());
        }
        collect(&mut failures, ops.remove_com());
        return if failures.is_empty() {
            Err(error)
        } else {
            Err(Error::new(
                error.code(),
                format!("注册失败：{error}；回滚失败：{}", failures.join("; ")),
            ))
        };
    }
    Ok(())
}
fn collect(errors: &mut Vec<String>, result: Result<()>) {
    if let Err(error) = result {
        errors.push(error.to_string());
    }
}
fn reserve_com() -> Result<()> {
    let path = wide(KEY);
    let mut key = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    // 安全：原子新建仅自己的 CLSID，已存在时不修改、不删除该项。
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            Some(&mut disposition),
        )
        .ok()?;
        let _ = RegCloseKey(key);
    }
    if disposition != REG_CREATED_NEW_KEY {
        return Err(Error::new(E_FAIL, "COM 注册项在检查后已存在，拒绝覆盖"));
    }
    Ok(())
}
fn unregister() -> Result<()> {
    let ops = SystemOps::open()?;
    unregister_with(&ops)
}

fn unregister_with(ops: &impl RegistryOps) -> Result<()> {
    // 严格逆序撤销本服务自己登记的三项类别、profile、TIP 与 COM 项，保留其他输入法设置。
    let mut failures = Vec::new();
    for category in REGISTERED_CATEGORIES.iter().rev() {
        collect(&mut failures, ops.unregister_category(category));
    }
    collect(&mut failures, ops.remove_profile());
    collect(&mut failures, ops.unregister_tip());
    collect(&mut failures, ops.remove_com());
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::new(
            E_FAIL,
            format!("卸载部分失败：{}", failures.join("; ")),
        ))
    }
}
fn registered_com() -> Result<bool> {
    let p = wide(KEY.strip_prefix("Software\\Classes\\").unwrap());
    let mut key = HKEY::default();
    // 安全：只读 HKCR 合并视图，拒绝覆盖当前用户或机器已有的同 CLSID；成功打开后立即关闭。
    unsafe {
        let status = RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            PCWSTR(p.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        );
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        status.ok()?;
        let _ = RegCloseKey(key);
        Ok(true)
    }
}
fn profile_manager() -> Result<ITfInputProcessorProfileMgr> {
    use windows_core::Interface;
    profiles()?.cast()
}
fn snapshot(profile: TF_INPUTPROCESSORPROFILE) -> String {
    format!(
        "cloudleaf-profile-v1\n{}\n{}\n{:?}\n{:?}\n{:X}\n",
        profile.dwProfileType,
        profile.langid,
        profile.clsid,
        profile.guidProfile,
        profile.hkl.0 as usize
    )
}
fn parse_snapshot(text: &str) -> Result<TF_INPUTPROCESSORPROFILE> {
    let lines: Vec<_> = text.lines().collect();
    let invalid = || Error::from_hresult(E_INVALIDARG);
    if text.len() > 1024
        || text.contains('\0')
        || lines.len() != 6
        || lines[0] != "cloudleaf-profile-v1"
    {
        return Err(invalid());
    }
    let kind = lines[1].parse::<u32>().map_err(|_| invalid())?;
    if kind != TF_PROFILETYPE_INPUTPROCESSOR && kind != TF_PROFILETYPE_KEYBOARDLAYOUT {
        return Err(invalid());
    }
    let profile = TF_INPUTPROCESSORPROFILE {
        dwProfileType: kind,
        langid: lines[2].parse().map_err(|_| invalid())?,
        clsid: lines[3].try_into()?,
        guidProfile: lines[4].try_into()?,
        hkl: HKL(usize::from_str_radix(lines[5], 16).map_err(|_| invalid())? as *mut _),
        ..Default::default()
    };
    if profile.langid == 0
        || (kind == TF_PROFILETYPE_INPUTPROCESSOR
            && (profile.clsid == windows_core::GUID::zeroed()
                || profile.guidProfile == windows_core::GUID::zeroed()))
        || (kind == TF_PROFILETYPE_KEYBOARDLAYOUT && profile.hkl.0.is_null())
    {
        return Err(invalid());
    }
    Ok(profile)
}
fn activate_session(path: &Path) -> Result<()> {
    let manager = profile_manager()?;
    let mut old = TF_INPUTPROCESSORPROFILE::default();
    // 安全：写入本地值，系统返回当前会话的键盘类别 profile。
    unsafe {
        manager.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut old)?;
    }
    let data = snapshot(old);
    parse_snapshot(&data)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    file.write_all(data.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    // 安全：先持久保存原 profile；只调整本登录会话，不设置默认/系统配置。
    let activated = unsafe {
        manager.ActivateProfile(
            TF_PROFILETYPE_INPUTPROCESSOR,
            LANGUAGE,
            &SERVICE_ID,
            &PROFILE_ID,
            HKL::default(),
            TF_IPPMF_FORSESSION,
        )
    };
    if let Err(error) = activated {
        // 安全：失败也尝试恢复已持久保存的旧 profile，避免部分切换遗留。
        let restored = unsafe {
            manager.ActivateProfile(
                old.dwProfileType,
                old.langid,
                &old.clsid,
                &old.guidProfile,
                old.hkl,
                TF_IPPMF_FORSESSION,
            )
        };
        return match restored {
            Ok(()) => Err(error),
            Err(restore) => Err(Error::new(
                error.code(),
                format!("激活失败：{error}；恢复亦失败：{restore}"),
            )),
        };
    }
    Ok(())
}
fn restore_session(path: &Path) -> Result<()> {
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(1025).read_to_string(&mut text))
        .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    let p = parse_snapshot(&text)?;
    // 安全：严格解析的快照参数交由 TSF 校验，恢复原 type/lang/CLSID/profile/HKL。
    unsafe {
        profile_manager()?.ActivateProfile(
            p.dwProfileType,
            p.langid,
            &p.clsid,
            &p.guidProfile,
            p.hkl,
            TF_IPPMF_FORSESSION,
        )?;
    }
    Ok(())
}
pub(crate) fn manage(args: Vec<String>) -> Result<()> {
    let _apartment = Apartment::new()?;
    match args.first().map(String::as_str) {
        Some("register") if args.len() == 2 => {
            register(Path::new(&args[1]))?;
            println!(
                "已注册 Cloudleaf，未修改默认输入法。CLSID={SERVICE_ID:?} profile={PROFILE_ID:?}"
            );
        }
        Some("unregister") if args.len() == 1 => {
            unregister()?;
            println!("已卸载 Cloudleaf 注册项");
        }
        Some("status") if args.len() == 1 => {
            if !registered_com()? {
                println!("Cloudleaf 未注册");
                return Ok(());
            }
            let p = profiles()?;
            // 安全：输出指向局部 BOOL，固定标识只查询 Cloudleaf。
            let enabled =
                unsafe { p.IsEnabledLanguageProfile(&SERVICE_ID, LANGUAGE, &PROFILE_ID)? };
            println!(
                "CLSID={SERVICE_ID:?} profile={PROFILE_ID:?} enabled={}",
                enabled.as_bool()
            );
        }
        Some("activate-session") if args.len() == 2 => {
            activate_session(Path::new(&args[1]))?;
            println!("已保存原 profile 并激活本会话 Cloudleaf；使用 restore-session 恢复");
        }
        Some("restore-session") if args.len() == 2 => {
            restore_session(Path::new(&args[1]))?;
            println!("已恢复快照中的会话 profile");
        }
        Some("activate-local") if args.len() == 1 => {
            let p: ITfInputProcessorProfileMgr = {
                use windows_core::Interface;
                profiles()?.cast()?
            };
            // 安全：只在此管理进程激活，不修改用户默认；用于诊断 TSF profile 可加载性。
            unsafe {
                p.ActivateProfile(
                    TF_PROFILETYPE_INPUTPROCESSOR,
                    LANGUAGE,
                    &SERVICE_ID,
                    &PROFILE_ID,
                    HKL::default(),
                    TF_IPPMF_FORPROCESS,
                )?;
            }
            println!("管理进程内激活完成");
        }
        _ => {
            println!(
                "cloudleaf-ime register <绝对DLL路径> | unregister | status | activate-local | activate-session <新快照路径> | restore-session <快照路径>"
            )
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_snapshot_roundtrip_preserves_full_identity() {
        let p = TF_INPUTPROCESSORPROFILE {
            dwProfileType: TF_PROFILETYPE_INPUTPROCESSOR,
            langid: 0x804,
            clsid: SERVICE_ID,
            guidProfile: PROFILE_ID,
            hkl: HKL(0xe0200804usize as *mut _),
            ..Default::default()
        };
        let restored = parse_snapshot(&snapshot(p)).unwrap();
        assert_eq!(restored.dwProfileType, p.dwProfileType);
        assert_eq!(restored.langid, p.langid);
        assert_eq!(restored.clsid, p.clsid);
        assert_eq!(restored.guidProfile, p.guidProfile);
        assert_eq!(restored.hkl, p.hkl);
    }
    #[test]
    fn malformed_snapshot_rejected() {
        for text in [
            "",
            "cloudleaf-profile-v1\n0\n1\nx\nx\n0\n",
            "cloudleaf-profile-v1\n1\n1\nx\nx\n0\n",
        ] {
            assert!(parse_snapshot(text).is_err());
        }
    }

    #[derive(Default)]
    struct MockOps {
        com_present: std::cell::Cell<bool>,
        tip_present: std::cell::Cell<bool>,
        profile_present: std::cell::Cell<bool>,
        profile_enabled: std::cell::Cell<bool>,
        categories: std::cell::RefCell<Vec<windows_core::GUID>>,
        names: std::cell::RefCell<Vec<String>>,
        log: std::cell::RefCell<Vec<&'static str>>,
        fail_at: std::cell::Cell<Option<&'static str>>,
    }

    impl MockOps {
        fn check(&self, step: &'static str) -> Result<()> {
            self.log.borrow_mut().push(step);
            if self.fail_at.get() == Some(step) {
                Err(Error::new(E_FAIL, step))
            } else {
                Ok(())
            }
        }
    }

    impl RegistryOps for MockOps {
        fn com_exists(&self) -> Result<bool> {
            Ok(self.com_present.get())
        }
        fn tip_exists(&self) -> Result<bool> {
            Ok(self.tip_present.get())
        }
        fn reserve_com(&self) -> Result<()> {
            self.check("reserve_com")?;
            self.com_present.set(true);
            Ok(())
        }
        fn write_com_server(&self, _dll: &str, service_name: &str) -> Result<()> {
            self.check("write_com_server")?;
            self.names.borrow_mut().push(service_name.to_owned());
            Ok(())
        }
        fn remove_com(&self) -> Result<()> {
            self.check("remove_com")?;
            self.com_present.set(false);
            Ok(())
        }
        fn register_tip(&self) -> Result<()> {
            self.check("register_tip")?;
            self.tip_present.set(true);
            Ok(())
        }
        fn unregister_tip(&self) -> Result<()> {
            self.check("unregister_tip")?;
            self.tip_present.set(false);
            Ok(())
        }
        fn add_profile(&self, profile_name: &str) -> Result<()> {
            self.check("add_profile")?;
            self.names.borrow_mut().push(profile_name.to_owned());
            self.profile_present.set(true);
            Ok(())
        }
        fn enable_profile(&self) -> Result<()> {
            self.check("enable_profile")?;
            self.profile_enabled.set(true);
            Ok(())
        }
        fn remove_profile(&self) -> Result<()> {
            self.check("remove_profile")?;
            self.profile_present.set(false);
            self.profile_enabled.set(false);
            Ok(())
        }
        fn register_category(&self, category: &windows_core::GUID) -> Result<()> {
            let tag = if *category == GUID_TFCAT_TIP_KEYBOARD {
                "cat_keyboard"
            } else if *category == GUID_TFCAT_TIPCAP_UIELEMENTENABLED {
                "cat_ui"
            } else if *category == GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER {
                "cat_display_attr"
            } else {
                "cat_other"
            };
            self.check(tag)?;
            self.categories.borrow_mut().push(*category);
            Ok(())
        }
        fn unregister_category(&self, category: &windows_core::GUID) -> Result<()> {
            let tag = if *category == GUID_TFCAT_TIP_KEYBOARD {
                "uncat_keyboard"
            } else if *category == GUID_TFCAT_TIPCAP_UIELEMENTENABLED {
                "uncat_ui"
            } else if *category == GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER {
                "uncat_display_attr"
            } else {
                "uncat_other"
            };
            self.check(tag)?;
            self.categories.borrow_mut().retain(|item| item != category);
            Ok(())
        }
    }

    #[test]
    fn registration_registers_display_attribute_without_unverified_capabilities_and_removes_prototype_label()
     {
        let ops = MockOps::default();
        register_with(&ops, "C:\\Cloudleaf\\cloudleaf_windows_ime.dll").unwrap();
        assert!(ops.com_present.get());
        assert!(ops.tip_present.get());
        assert!(ops.profile_present.get());
        assert!(ops.profile_enabled.get());
        assert_eq!(ops.categories.borrow().as_slice(), &REGISTERED_CATEGORIES);
        assert!(
            !ops.categories
                .borrow()
                .contains(&GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT)
        );
        assert!(
            !ops.categories
                .borrow()
                .contains(&GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT)
        );
        assert!(
            ops.names
                .borrow()
                .iter()
                .all(|name| name.contains("云笺 Cloudleaf") && !name.contains("原型"))
        );

        // 重复注册必须拒绝且不破坏已有项。
        assert!(register_with(&ops, "C:\\Cloudleaf\\cloudleaf_windows_ime.dll").is_err());

        // 卸载必须严格按逆序清理全部类别、Profile、TIP 和 COM。
        ops.log.borrow_mut().clear();
        unregister_with(&ops).unwrap();
        assert_eq!(
            ops.log.borrow().as_slice(),
            &[
                "uncat_display_attr",
                "uncat_ui",
                "uncat_keyboard",
                "remove_profile",
                "unregister_tip",
                "remove_com",
            ]
        );
        assert!(!ops.com_present.get());
        assert!(!ops.tip_present.get());
        assert!(!ops.profile_present.get());
        assert!(ops.categories.borrow().is_empty());
    }

    #[test]
    fn partial_registration_failure_rolls_back_in_strict_reverse_order() {
        for step in [
            "write_com_server",
            "register_tip",
            "add_profile",
            "enable_profile",
            "cat_keyboard",
            "cat_ui",
            "cat_display_attr",
        ] {
            let ops = MockOps::default();
            ops.fail_at.set(Some(step));
            assert!(
                register_with(&ops, "C:\\Cloudleaf\\cloudleaf_windows_ime.dll").is_err(),
                "步骤 {step} 失败必须中止注册"
            );
            assert!(!ops.com_present.get(), "步骤 {step} 回滚后 COM 必须清除");
            assert!(!ops.tip_present.get(), "步骤 {step} 回滚后 TIP 必须清除");
            assert!(
                !ops.profile_present.get(),
                "步骤 {step} 回滚后 Profile 必须清除"
            );
            assert!(
                ops.categories.borrow().is_empty(),
                "步骤 {step} 回滚后类别必须清空"
            );
            if step == "cat_display_attr" {
                let log = ops.log.borrow();
                let rollback =
                    &log[log.iter().position(|s| *s == "cat_display_attr").unwrap() + 1..];
                assert_eq!(
                    rollback,
                    &[
                        "uncat_ui",
                        "uncat_keyboard",
                        "remove_profile",
                        "unregister_tip",
                        "remove_com",
                    ]
                );
            }
        }
    }

    #[test]
    fn duplicate_tip_guid_rejected_without_touching_com() {
        let ops = MockOps::default();
        ops.tip_present.set(true);
        assert!(register_with(&ops, "C:\\Cloudleaf\\cloudleaf_windows_ime.dll").is_err());
        assert!(!ops.com_present.get());
        assert!(ops.log.borrow().is_empty());
    }
}
