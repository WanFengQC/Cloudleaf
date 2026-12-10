use super::{PlatformError, Secret, secret_from_bytes};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    ptr::{self, NonNull},
    sync::{OnceLock, mpsc},
    thread,
    time::Duration,
};

type Pointer = *mut c_void;
type Release = unsafe extern "C" fn(Pointer);
type Hash = unsafe extern "C" fn(*const c_void) -> c_uint;
type Equal = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;
type ErrorOut = *mut *mut GError;

#[repr(C)]
struct GError {
    domain: c_uint,
    code: c_int,
    _message: *const c_char,
}

#[repr(C)]
struct GList {
    data: Pointer,
    next: *mut Self,
    _previous: *mut Self,
}

const SEARCH_ALL: c_uint = 1 << 1;
const CREATE_REPLACE: c_uint = 1 << 1;
const SECRET_ERROR_IS_LOCKED: c_int = 2;
const IO_ERROR_PERMISSION_DENIED: c_int = 14;
const OPERATION_TIMEOUT: Duration = Duration::from_secs(3);

macro_rules! libsecret_api {
    ($($name:ident: $signature:ty),+ $(,)?) => {
        struct Api {
            $($name: $signature,)+
        }

        impl Api {
            fn load(handle: NonNull<c_void>) -> Option<Self> {
                Some(Self {
                    $(
                        $name: {
                            let name = concat!(stringify!($name), "\0");
                            let symbol = unsafe { libc::dlsym(handle.as_ptr(), name.as_ptr().cast()) };
                            let symbol = NonNull::new(symbol)?;
                            // 每个符号的签名对应 libsecret、GLib 或 GIO 的公开 C 声明。
                            unsafe { std::mem::transmute::<Pointer, $signature>(symbol.as_ptr()) }
                        },
                    )+
                })
            }
        }
    };
}

libsecret_api! {
    g_cancellable_new: unsafe extern "C" fn() -> Pointer,
    g_cancellable_cancel: Release,
    g_object_unref: Release,
    g_str_hash: Hash,
    g_str_equal: Equal,
    g_hash_table_new: unsafe extern "C" fn(Hash, Equal) -> Pointer,
    g_hash_table_insert: unsafe extern "C" fn(Pointer, *const c_void, *const c_void) -> c_int,
    g_hash_table_unref: Release,
    g_list_free_full: unsafe extern "C" fn(*mut GList, Release),
    g_error_free: unsafe extern "C" fn(*mut GError),
    g_free: Release,
    g_dbus_error_get_remote_error: unsafe extern "C" fn(*const GError) -> *mut c_char,
    g_io_error_quark: unsafe extern "C" fn() -> c_uint,
    secret_error_get_quark: unsafe extern "C" fn() -> c_uint,
    secret_service_get_type: unsafe extern "C" fn() -> usize,
    secret_service_open_sync: unsafe extern "C" fn(usize, *const c_char, c_uint, Pointer, ErrorOut) -> Pointer,
    secret_collection_for_alias_sync: unsafe extern "C" fn(Pointer, *const c_char, c_uint, Pointer, ErrorOut) -> Pointer,
    secret_collection_get_locked: unsafe extern "C" fn(Pointer) -> c_int,
    secret_collection_search_sync: unsafe extern "C" fn(Pointer, *const c_void, Pointer, c_uint, Pointer, ErrorOut) -> *mut GList,
    secret_item_get_locked: unsafe extern "C" fn(Pointer) -> c_int,
    secret_item_load_secret_sync: unsafe extern "C" fn(Pointer, Pointer, ErrorOut) -> c_int,
    secret_item_get_secret: unsafe extern "C" fn(Pointer) -> Pointer,
    secret_item_create_sync: unsafe extern "C" fn(Pointer, *const c_void, Pointer, *const c_char, Pointer, c_uint, Pointer, ErrorOut) -> Pointer,
    secret_item_delete_sync: unsafe extern "C" fn(Pointer, Pointer, ErrorOut) -> c_int,
    secret_value_new: unsafe extern "C" fn(*const c_char, isize, *const c_char) -> Pointer,
    secret_value_get: unsafe extern "C" fn(Pointer, *mut usize) -> *const u8,
    secret_value_unref: Release,
}

fn api() -> Result<&'static Api, PlatformError> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let handle = unsafe {
            libc::dlopen(
                c"libsecret-1.so.0".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            )
        };
        let api = Api::load(NonNull::new(handle)?);
        if api.is_none() {
            unsafe { libc::dlclose(handle) };
        }
        // 成功装载时保留句柄，函数地址须覆盖进程内所有并发调用。
        api
    })
    .as_ref()
    .ok_or(PlatformError::Unavailable)
}

struct Owned(NonNull<c_void>, Release);

impl Owned {
    fn new(pointer: Pointer, release: Release) -> Result<Self, PlatformError> {
        Ok(Self(
            NonNull::new(pointer).ok_or(PlatformError::Unavailable)?,
            release,
        ))
    }

    fn as_ptr(&self) -> Pointer {
        self.0.as_ptr()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { (self.1)(self.as_ptr()) };
    }
}

struct Matches<'a>(&'a Api, *mut GList);

impl Matches<'_> {
    fn unlocked_item(&self) -> Result<Option<NonNull<c_void>>, PlatformError> {
        let Some(row) = (unsafe { self.1.as_ref() }) else {
            return Ok(None);
        };
        let item = NonNull::new(row.data).ok_or(PlatformError::InvalidData)?;
        if !row.next.is_null() {
            return Err(PlatformError::InvalidData);
        }
        if unsafe { (self.0.secret_item_get_locked)(item.as_ptr()) } != 0 {
            return Err(PlatformError::Locked);
        }
        Ok(Some(item))
    }
}

impl Drop for Matches<'_> {
    fn drop(&mut self) {
        unsafe { (self.0.g_list_free_full)(self.1, self.0.g_object_unref) };
    }
}

struct ErrorSlot<'a>(&'a Api, *mut GError);

impl ErrorSlot<'_> {
    fn result(&self) -> Result<(), PlatformError> {
        let Some(error) = (unsafe { self.1.as_ref() }) else {
            return Ok(());
        };
        let api = self.0;
        if error.domain == unsafe { (api.secret_error_get_quark)() }
            && error.code == SECRET_ERROR_IS_LOCKED
        {
            return Err(PlatformError::Locked);
        }
        if error.domain == unsafe { (api.g_io_error_quark)() }
            && error.code == IO_ERROR_PERMISSION_DENIED
        {
            return Err(PlatformError::AccessDenied);
        }
        let remote = unsafe { (api.g_dbus_error_get_remote_error)(self.1) };
        let kind = if remote.is_null() {
            PlatformError::Unavailable
        } else {
            let kind = match unsafe { CStr::from_ptr(remote) }.to_bytes() {
                b"org.freedesktop.Secret.Error.IsLocked" => PlatformError::Locked,
                b"org.freedesktop.DBus.Error.AccessDenied"
                | b"org.freedesktop.DBus.Error.AuthFailed"
                | b"org.freedesktop.Secret.Error.AccessDenied" => PlatformError::AccessDenied,
                _ => PlatformError::Unavailable,
            };
            unsafe { (api.g_free)(remote.cast()) };
            kind
        };
        Err(kind)
    }
}

impl Drop for ErrorSlot<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { (self.0.g_error_free)(self.1) };
        }
    }
}

struct Cancellation(Owned);

// GCancellable 允许在其他线程取消，取消线程结束前拥有者不会释放对象。
unsafe impl Sync for Cancellation {}

impl Cancellation {
    fn cancel(&self, api: &Api) {
        unsafe { (api.g_cancellable_cancel)(self.0.as_ptr()) };
    }
}

fn with_entry<T>(
    namespace: &str,
    reference: &str,
    operation: impl FnOnce(
        &Api,
        Pointer,
        Pointer,
        Pointer,
        Option<NonNull<c_void>>,
    ) -> Result<T, PlatformError>,
) -> Result<T, PlatformError> {
    let api = api()?;
    let cancellation = Cancellation(Owned::new(
        unsafe { (api.g_cancellable_new)() },
        api.g_object_unref,
    )?);
    let (finish, wait) = mpsc::channel();
    thread::scope(|scope| {
        let cancellation = &cancellation;
        thread::Builder::new()
            .name("cloudleaf-secret-deadline".into())
            .spawn_scoped(scope, move || {
                if wait.recv_timeout(OPERATION_TIMEOUT) == Err(mpsc::RecvTimeoutError::Timeout) {
                    cancellation.cancel(api);
                }
            })
            .map_err(|_| PlatformError::Unavailable)?;
        let result = {
            let cancel = cancellation.0.as_ptr();
            let mut error = ErrorSlot(api, ptr::null_mut());
            (|| {
                let service = unsafe {
                    (api.secret_service_open_sync)(
                        (api.secret_service_get_type)(),
                        c"org.freedesktop.secrets".as_ptr(),
                        0,
                        cancel,
                        &mut error.1,
                    )
                };
                error.result()?;
                let service = Owned::new(service, api.g_object_unref)?;
                let collection = unsafe {
                    (api.secret_collection_for_alias_sync)(
                        service.as_ptr(),
                        c"default".as_ptr(),
                        0,
                        cancel,
                        &mut error.1,
                    )
                };
                error.result()?;
                let collection = Owned::new(collection, api.g_object_unref)?;
                if unsafe { (api.secret_collection_get_locked)(collection.as_ptr()) } != 0 {
                    return Err(PlatformError::Locked);
                }
                let namespace = CString::new(namespace).map_err(|_| PlatformError::InvalidData)?;
                let reference = CString::new(reference).map_err(|_| PlatformError::InvalidData)?;
                let attrs = Owned::new(
                    unsafe { (api.g_hash_table_new)(api.g_str_hash, api.g_str_equal) },
                    api.g_hash_table_unref,
                )?;
                unsafe {
                    (api.g_hash_table_insert)(
                        attrs.as_ptr(),
                        c"application".as_ptr().cast(),
                        namespace.as_ptr().cast(),
                    );
                    (api.g_hash_table_insert)(
                        attrs.as_ptr(),
                        c"account".as_ptr().cast(),
                        reference.as_ptr().cast(),
                    );
                }
                let items = Matches(api, unsafe {
                    (api.secret_collection_search_sync)(
                        collection.as_ptr(),
                        ptr::null(),
                        attrs.as_ptr(),
                        SEARCH_ALL,
                        cancel,
                        &mut error.1,
                    )
                });
                error.result()?;
                operation(
                    api,
                    collection.as_ptr(),
                    attrs.as_ptr(),
                    cancel,
                    items.unlocked_item()?,
                )
            })()
        };
        let _ = finish.send(());
        result
    })
}

pub(super) fn exists(namespace: &str, reference: &str) -> Result<bool, PlatformError> {
    with_entry(namespace, reference, |_, _, _, _, item| Ok(item.is_some()))
}

pub(super) fn read(namespace: &str, reference: &str) -> Result<Secret, PlatformError> {
    with_entry(namespace, reference, |api, _, _, cancel, item| {
        let item = item.ok_or(PlatformError::NotFound)?.as_ptr();
        let mut error = ErrorSlot(api, ptr::null_mut());
        let loaded = unsafe { (api.secret_item_load_secret_sync)(item, cancel, &mut error.1) };
        error.result()?;
        if loaded == 0 {
            return Err(PlatformError::Unavailable);
        }
        let value = Owned::new(
            unsafe { (api.secret_item_get_secret)(item) },
            api.secret_value_unref,
        )?;
        let mut length = 0;
        let bytes = unsafe { (api.secret_value_get)(value.as_ptr(), &mut length) };
        if bytes.is_null() || length > super::MAX_KEY_BYTES {
            return Err(PlatformError::InvalidData);
        }
        secret_from_bytes(unsafe { std::slice::from_raw_parts(bytes, length) })
    })
}

pub(super) fn write(
    namespace: &str,
    reference: &str,
    secret: &Secret,
) -> Result<(), PlatformError> {
    with_entry(namespace, reference, |api, collection, attrs, cancel, _| {
        let bytes = secret.expose().as_bytes();
        let value = Owned::new(
            unsafe {
                (api.secret_value_new)(
                    bytes.as_ptr().cast(),
                    bytes.len() as isize,
                    c"text/plain".as_ptr(),
                )
            },
            api.secret_value_unref,
        )?;
        let mut error = ErrorSlot(api, ptr::null_mut());
        // 由密钥环按相同属性创建或替换，避免两个进程分别创建同一账户的条目。
        let item = unsafe {
            (api.secret_item_create_sync)(
                collection,
                ptr::null(),
                attrs,
                c"Cloudleaf Translation API".as_ptr(),
                value.as_ptr(),
                CREATE_REPLACE,
                cancel,
                &mut error.1,
            )
        };
        error.result()?;
        let _item = Owned::new(item, api.g_object_unref)?;
        Ok(())
    })
}

pub(super) fn delete(namespace: &str, reference: &str) -> Result<bool, PlatformError> {
    with_entry(namespace, reference, |api, _, _, cancel, item| {
        let Some(item) = item else {
            return Ok(false);
        };
        let mut error = ErrorSlot(api, ptr::null_mut());
        let removed = unsafe { (api.secret_item_delete_sync)(item.as_ptr(), cancel, &mut error.1) };
        error.result()?;
        if removed == 0 {
            return Err(PlatformError::Unavailable);
        }
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use crate::platform::{
        CredentialStatus, CredentialStore, PlatformCredentialStore, PlatformError,
    };
    use cloudleaf_translation::{Secret, SecretStore, TranslationError};
    use std::process::Command;

    #[test]
    fn round42_secret_service_missing_session_is_unavailable() {
        let test =
            "platform::unix_keyring::tests::round42_secret_service_missing_session_is_unavailable";
        if std::env::var_os("CLOUDLEAF_R42_KEYRING_MISSING_ACTOR").is_none() {
            let result = Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact", "--nocapture"])
                .env("CLOUDLEAF_R42_KEYRING_MISSING_ACTOR", "1")
                .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null/cloudleaf")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return;
        }
        let store = PlatformCredentialStore::default();
        assert_eq!(
            store.status("round42-missing"),
            CredentialStatus::Unavailable
        );
        assert_eq!(
            store.get("round42-missing").unwrap_err(),
            TranslationError::SecretStoreUnavailable
        );
        assert_eq!(
            store.delete("round42-missing"),
            Err(PlatformError::Unavailable)
        );
    }

    #[test]
    fn round42_secret_service_isolated_session() {
        let Ok(mode) = std::env::var("CLOUDLEAF_R42_KEYRING_SCENARIO") else {
            return;
        };
        let namespace = format!("Cloudleaf/TranslationPanel.Test.r42-{}", std::process::id());
        let store = PlatformCredentialStore::new(&namespace).unwrap();
        match mode.as_str() {
            "locked" => {
                assert_eq!(store.status("endpoint-a"), CredentialStatus::Locked);
                assert_eq!(
                    store.get("endpoint-a").unwrap_err(),
                    TranslationError::SecretStoreLocked
                );
                assert_eq!(store.delete("endpoint-a"), Err(PlatformError::Locked));
                assert_eq!(
                    store.set("endpoint-a", Secret::new("sandbox".to_owned()).unwrap()),
                    Err(PlatformError::Locked)
                );
            }
            "denied" => {
                assert_eq!(store.status("endpoint-a"), CredentialStatus::AccessDenied);
                assert_eq!(
                    store.get("endpoint-a").unwrap_err(),
                    TranslationError::SecretStoreAccessDenied
                );
            }
            "unlocked" => {
                struct Cleanup<'a>(&'a PlatformCredentialStore);
                impl Drop for Cleanup<'_> {
                    fn drop(&mut self) {
                        let _ = self.0.delete("endpoint-a");
                    }
                }
                let _cleanup = Cleanup(&store);
                let other = PlatformCredentialStore::new(&namespace).unwrap();
                assert_eq!(store.status("endpoint-a"), CredentialStatus::Missing);
                assert_eq!(
                    store.get("endpoint-a").unwrap_err(),
                    TranslationError::MissingSecret
                );
                assert_eq!(store.delete("endpoint-a"), Ok(false));
                store
                    .set("endpoint-a", Secret::new("sandbox".to_owned()).unwrap())
                    .unwrap();
                assert_eq!(other.status("endpoint-a"), CredentialStatus::Saved);
                assert_eq!(other.get("endpoint-a").unwrap().expose(), "sandbox");
                assert_eq!(other.status("endpoint-b"), CredentialStatus::Missing);
                store
                    .set(
                        "endpoint-a",
                        Secret::new("sandbox-replaced".to_owned()).unwrap(),
                    )
                    .unwrap();
                let retrieved = other.get("endpoint-a").unwrap();
                assert_eq!(retrieved.expose(), "sandbox-replaced");
                assert_eq!(format!("{retrieved:?}"), "Secret([REDACTED])");
                assert_eq!(other.delete("endpoint-a"), Ok(true));
                assert_eq!(store.status("endpoint-a"), CredentialStatus::Missing);
            }
            _ => panic!("无效的隔离密钥环用例"),
        }
    }
}
