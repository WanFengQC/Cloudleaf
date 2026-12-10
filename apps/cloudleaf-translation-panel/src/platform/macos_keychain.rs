use super::{MAX_KEY_BYTES, PlatformError, Secret, secret_from_bytes};
use core_foundation_sys::{
    array::{CFArrayCreate, kCFTypeArrayCallBacks},
    base::{CFGetTypeID, CFRelease, CFTypeRef, OSStatus, kCFAllocatorNull},
    data::{CFDataCreateWithBytesNoCopy, CFDataGetBytePtr, CFDataGetLength, CFDataGetTypeID},
    dictionary::{
        CFDictionaryCreate, CFDictionaryRef, kCFTypeDictionaryKeyCallBacks,
        kCFTypeDictionaryValueCallBacks,
    },
    number::kCFBooleanTrue,
    string::{CFStringCreateWithBytes, CFStringRef, kCFStringEncodingUTF8},
};
use security_framework_sys::{
    base::{
        SecKeychainRef, errSecAuthFailed, errSecDuplicateItem, errSecItemNotFound, errSecParam,
        errSecSuccess,
    },
    item::{
        kSecAttrAccount, kSecAttrService, kSecClass, kSecClassGenericPassword, kSecMatchSearchList,
        kSecReturnData, kSecUseKeychain, kSecValueData,
    },
    keychain::{SecKeychainCopyDefault, SecKeychainCopyDomainDefault, SecPreferencesDomain},
    keychain_item::{SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate},
};
use std::{ptr, sync::OnceLock};

const INTERACTION_NOT_ALLOWED: OSStatus = -25308;
const USER_CANCELLED: OSStatus = -128;
const MISSING_ENTITLEMENT: OSStatus = -34018;
const DECODE_ERROR: OSStatus = -26275;
const UNLOCKED: u32 = 1;
const READABLE: u32 = 2;
const WRITABLE: u32 = 4;

unsafe extern "C" {
    fn SecKeychainGetPreferenceDomain(domain: *mut SecPreferencesDomain) -> OSStatus;
    fn SecKeychainGetStatus(keychain: SecKeychainRef, status: *mut u32) -> OSStatus;
    fn SecKeychainSetUserInteractionAllowed(value: u8) -> OSStatus;
}

struct Object(CFTypeRef);

impl Object {
    fn new(value: CFTypeRef) -> Result<Self, PlatformError> {
        if value.is_null() {
            return Err(PlatformError::Unavailable);
        }
        Ok(Self(value))
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

fn string(value: &str) -> Result<Object, PlatformError> {
    Object::new(
        unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                value.as_ptr(),
                value.len() as isize,
                kCFStringEncodingUTF8,
                0,
            )
        }
        .cast(),
    )
}

fn dictionary(entries: &[(CFStringRef, CFTypeRef)]) -> Result<Object, PlatformError> {
    let (keys, values): (Vec<CFTypeRef>, Vec<CFTypeRef>) = entries
        .iter()
        .map(|(key, value)| (key.cast(), *value))
        .unzip();
    Object::new(
        unsafe {
            CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        }
        .cast(),
    )
}

fn map_status(code: OSStatus) -> Result<(), PlatformError> {
    if code == errSecSuccess {
        return Ok(());
    }
    Err(if code == errSecItemNotFound {
        PlatformError::NotFound
    } else if [
        errSecAuthFailed,
        INTERACTION_NOT_ALLOWED,
        USER_CANCELLED,
        MISSING_ENTITLEMENT,
    ]
    .contains(&code)
    {
        PlatformError::AccessDenied
    } else if [errSecParam, DECODE_ERROR, errSecDuplicateItem].contains(&code) {
        PlatformError::InvalidData
    } else {
        PlatformError::Unavailable
    })
}

fn check_access(keychain: SecKeychainRef, writing: bool) -> Result<(), PlatformError> {
    let mut status = 0;
    map_status(unsafe { SecKeychainGetStatus(keychain, &mut status) })?;
    if status & UNLOCKED == 0 {
        return Err(PlatformError::Locked);
    }
    if status & READABLE == 0 || (writing && status & WRITABLE == 0) {
        return Err(PlatformError::AccessDenied);
    }
    Ok(())
}

struct Search {
    keychain: Object,
    domains: Object,
    service: Object,
    account: Object,
}

impl Search {
    fn open(namespace: &str, reference: &str, writing: bool) -> Result<Self, PlatformError> {
        static NONINTERACTIVE: OnceLock<Result<(), PlatformError>> = OnceLock::new();
        // 设置子进程和 Broker 都在后台访问文件式钥匙串，不唤起悬置的系统授权框。
        (*NONINTERACTIVE
            .get_or_init(|| map_status(unsafe { SecKeychainSetUserInteractionAllowed(0) })))?;
        let mut keychain = ptr::null_mut();
        let mut domain = SecPreferencesDomain::User;
        map_status(unsafe { SecKeychainGetPreferenceDomain(&mut domain) })?;
        // 当前偏好域为用户域时，由系统读取该域的活动默认钥匙串。
        let status = if domain == SecPreferencesDomain::User {
            unsafe { SecKeychainCopyDefault(&mut keychain) }
        } else {
            unsafe { SecKeychainCopyDomainDefault(SecPreferencesDomain::User, &mut keychain) }
        };
        map_status(status)?;
        Self::with_keychain(Object::new(keychain.cast())?, namespace, reference, writing)
    }

    fn with_keychain(
        keychain: Object,
        namespace: &str,
        reference: &str,
        writing: bool,
    ) -> Result<Self, PlatformError> {
        check_access(keychain.0.cast_mut().cast(), writing)?;
        let domains = Object::new(
            unsafe { CFArrayCreate(ptr::null(), &keychain.0, 1, &kCFTypeArrayCallBacks) }.cast(),
        )?;
        Ok(Self {
            keychain,
            domains,
            service: string(namespace)?,
            account: string(reference)?,
        })
    }

    fn identity(&self) -> [(CFStringRef, CFTypeRef); 3] {
        unsafe {
            [
                (kSecClass, kSecClassGenericPassword.cast()),
                (kSecAttrService, self.service.0),
                (kSecAttrAccount, self.account.0),
            ]
        }
    }

    fn query(&self, data: bool) -> Result<Object, PlatformError> {
        let mut entries = self.identity().to_vec();
        entries.push((unsafe { kSecMatchSearchList }, self.domains.0));
        if data {
            entries.push((unsafe { kSecReturnData }, unsafe { kCFBooleanTrue }.cast()));
        }
        dictionary(&entries)
    }

    fn result(&self, code: OSStatus, writing: bool) -> Result<(), PlatformError> {
        if code == INTERACTION_NOT_ALLOWED {
            // 系统可能在查询发起后锁定，重新判断是否应显示“解锁”。
            check_access(self.keychain.0.cast_mut().cast(), writing)?;
        }
        map_status(code)
    }

    fn read(&self) -> Result<Secret, PlatformError> {
        let query = self.query(true)?;
        let mut value = ptr::null();
        self.result(
            unsafe { SecItemCopyMatching(query.0 as CFDictionaryRef, &mut value) },
            false,
        )?;
        let value = Object::new(value)?;
        if unsafe { CFGetTypeID(value.0) != CFDataGetTypeID() } {
            return Err(PlatformError::InvalidData);
        }
        let bytes = unsafe { CFDataGetBytePtr(value.0.cast()) };
        let length = unsafe { CFDataGetLength(value.0.cast()) };
        if bytes.is_null() || !(1..=MAX_KEY_BYTES as isize).contains(&length) {
            return Err(PlatformError::InvalidData);
        }
        secret_from_bytes(unsafe { std::slice::from_raw_parts(bytes, length as usize) })
    }

    fn write(&self, secret: &Secret) -> Result<(), PlatformError> {
        let bytes = secret.expose().as_bytes();
        // CFData 借用 Secret 的原缓冲，所有同步 SecItem 调用完成后才允许清零。
        let value = Object::new(
            unsafe {
                CFDataCreateWithBytesNoCopy(
                    ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as isize,
                    kCFAllocatorNull,
                )
            }
            .cast(),
        )?;
        let mut add = self.identity().to_vec();
        add.push((unsafe { kSecUseKeychain }, self.keychain.0));
        add.push((unsafe { kSecValueData }, value.0));
        let add = dictionary(&add)?;
        let result = unsafe { SecItemAdd(add.0 as CFDictionaryRef, ptr::null_mut()) };
        if result != errSecDuplicateItem {
            return self.result(result, true);
        }
        let query = self.query(false)?;
        let update = dictionary(&[(unsafe { kSecValueData }, value.0)])?;
        self.result(
            unsafe { SecItemUpdate(query.0 as CFDictionaryRef, update.0 as CFDictionaryRef) },
            true,
        )
    }

    fn delete(&self) -> Result<bool, PlatformError> {
        let query = self.query(false)?;
        let result = unsafe { SecItemDelete(query.0 as CFDictionaryRef) };
        if result == errSecItemNotFound {
            return Ok(false);
        }
        self.result(result, true)?;
        Ok(true)
    }
}

pub(super) fn read(namespace: &str, reference: &str) -> Result<Secret, PlatformError> {
    Search::open(namespace, reference, false)?.read()
}

pub(super) fn write(
    namespace: &str,
    reference: &str,
    secret: &Secret,
) -> Result<(), PlatformError> {
    Search::open(namespace, reference, true)?.write(secret)
}

pub(super) fn delete(namespace: &str, reference: &str) -> Result<bool, PlatformError> {
    Search::open(namespace, reference, true)?.delete()
}

#[cfg(test)]
mod tests {
    use super::*;
    use security_framework_sys::keychain::SecKeychainCreate;
    use std::{
        ffi::CString,
        fs,
        os::unix::ffi::OsStrExt,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    unsafe extern "C" {
        fn SecKeychainLock(keychain: SecKeychainRef) -> OSStatus;
        fn SecKeychainDelete(keychain: SecKeychainRef) -> OSStatus;
    }

    struct Fixture {
        chain: SecKeychainRef,
        directory: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if !self.chain.is_null() {
                unsafe {
                    SecKeychainDelete(self.chain);
                    CFRelease(self.chain.cast());
                }
            }
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn round42_keychain_error_classes_are_redacted() {
        assert_eq!(
            map_status(errSecAuthFailed),
            Err(PlatformError::AccessDenied)
        );
        assert_eq!(
            map_status(INTERACTION_NOT_ALLOWED),
            Err(PlatformError::AccessDenied)
        );
        assert_eq!(map_status(USER_CANCELLED), Err(PlatformError::AccessDenied));
        assert_eq!(map_status(errSecItemNotFound), Err(PlatformError::NotFound));
        assert_eq!(map_status(DECODE_ERROR), Err(PlatformError::InvalidData));
        assert_eq!(map_status(-25291), Err(PlatformError::Unavailable));
    }

    #[test]
    fn round42_keychain_copies_updates_deletes_and_detects_lock() {
        if std::env::var_os("CLOUDLEAF_R42_KEYCHAIN_ISOLATED").is_none() {
            return;
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("cloudleaf-keychain-{}-{stamp}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let mut fixture = Fixture {
            directory,
            chain: ptr::null_mut(),
        };
        let path = fixture.directory.join("round42.keychain");
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let unlock = Secret::new("Round 42 isolated fixture".to_owned()).unwrap();
        assert_eq!(
            unsafe { SecKeychainSetUserInteractionAllowed(0) },
            errSecSuccess
        );
        let created = unsafe {
            SecKeychainCreate(
                path.as_ptr(),
                unlock.expose().len() as u32,
                unlock.expose().as_ptr().cast(),
                0,
                ptr::null_mut(),
                &mut fixture.chain,
            )
        };
        assert_eq!(created, errSecSuccess, "创建临时 Keychain 失败");
        assert!(!fixture.chain.is_null());
        let target = |account: &str| {
            Object::new(unsafe { core_foundation_sys::base::CFRetain(fixture.chain.cast()) })
                .and_then(|chain| {
                    Search::with_keychain(
                        chain,
                        "Cloudleaf/TranslationPanel.Test.r42",
                        account,
                        true,
                    )
                })
        };
        let first = target("endpoint-a").unwrap();
        let second = target("endpoint-a").unwrap();
        assert_eq!(first.delete(), Ok(false));
        assert_eq!(first.read().unwrap_err(), PlatformError::NotFound);
        first
            .write(&Secret::new("sandbox".into()).unwrap())
            .unwrap();
        assert_eq!(second.read().unwrap().expose(), "sandbox");
        first
            .write(&Secret::new("sandbox-replaced".into()).unwrap())
            .unwrap();
        assert_eq!(second.read().unwrap().expose(), "sandbox-replaced");
        assert_eq!(
            target("endpoint-b").unwrap().read().unwrap_err(),
            PlatformError::NotFound
        );
        assert_eq!(second.delete(), Ok(true));
        assert_eq!(first.read().unwrap_err(), PlatformError::NotFound);
        assert_eq!(unsafe { SecKeychainLock(fixture.chain) }, errSecSuccess);
        assert!(matches!(target("endpoint-a"), Err(PlatformError::Locked)));
    }
}
