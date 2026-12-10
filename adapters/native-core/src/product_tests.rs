use super::*;
use crate::{product::*, transaction::*};
use cloudleaf_settings::{
    DictionaryArtifact, InputPreferences, InputPreferencesRepository, InputScheme,
    LanguageResourceRepository, ResourceAction, ResourceSlot, RuntimeSettingsStatus,
    read_runtime_receipts,
};
use cloudleaf_user::Store;
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

struct Paths(PathBuf);

impl Paths {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "cloudleaf-native-product-{}-{:?}",
            std::process::id(),
            thread::current().id(),
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory.canonicalize().unwrap())
    }

    fn open(&self) -> *mut Runtime {
        let config = self.0.join("settings");
        let users = self.0.join("users");
        unsafe {
            cloudleaf_runtime_new(
                Text::view(config.to_str().unwrap()),
                Text::view(users.to_str().unwrap()),
            )
        }
    }
}

impl Drop for Paths {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Context(*mut Session);

impl Context {
    fn open(runtime: *const Runtime, document: u64) -> Self {
        let session = unsafe { cloudleaf_session_open(runtime) };
        assert!(!session.is_null());
        unsafe {
            cloudleaf_session_bind_context(session, document, 1, 0);
            cloudleaf_session_lifecycle(session, 1);
        }
        Self(session)
    }

    fn input(&self, text: &str) {
        for char in text.chars() {
            assert_eq!(unsafe { cloudleaf_session_key(self.0, 0, char.into()) }, 1);
        }
    }

    fn poll_until(&self, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(25);
        while Instant::now() < deadline {
            unsafe { cloudleaf_session_poll(self.0) };
            if check() {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let status = unsafe { cloudleaf_session_status(self.0) };
        panic!(
            "后台未发布预期配置或资源身份：{}，资源态 {}，活动词条 {}",
            value(status.detail),
            status.resource_state,
            entries(self.0),
        );
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe { cloudleaf_session_free(self.0) };
    }
}

fn value(text: Text) -> String {
    if text.bytes.is_null() || text.length == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(text.bytes, text.length) };
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn original_recovery_and_framework_unknown_are_different_transactions() {
    let paths = Paths::new();
    let runtime = paths.open();
    let first = Context::open(runtime, 73);
    let second = Context::open(runtime, 74);
    unsafe { cloudleaf_runtime_free(runtime) };
    first.input("nihao");
    unsafe {
        let offered = cloudleaf_session_frame(first.0);
        assert_eq!(value(offered.preedit), "nihao");
        assert_eq!(cloudleaf_session_select(first.0, offered.revision, 0), 1);
        let (id, source, text, original, candidate) = describe(first.0);
        assert_eq!(source, offered.revision);
        assert_eq!((text.as_str(), original.as_str()), ("你好", "nihao"));
        assert!(!candidate.is_empty());
        assert_eq!(cloudleaf_session_begin_commit(first.0, id, 74, 1), 0);
        assert_eq!(cloudleaf_session_begin_commit(second.0, id, 73, 1), 0);
        assert_eq!(cloudleaf_session_finish_commit(first.0, id, 1), 0);
        assert_eq!(cloudleaf_session_finish_commit(first.0, id, 2), 1);
        assert_eq!(cloudleaf_session_recover_original(first.0, id, 73, 2), 0);
        assert_eq!(cloudleaf_session_recover_original(first.0, id, 73, 1), 1);
        let (recovery, _, text, _, candidate) = describe(first.0);
        assert_ne!(recovery, id);
        assert_eq!(text, "nihao");
        assert!(candidate.is_empty());
        assert_eq!(cloudleaf_session_begin_commit(first.0, recovery, 73, 1), 1);
        assert_eq!(cloudleaf_session_begin_commit(first.0, recovery, 73, 1), 0);
        assert_eq!(cloudleaf_session_key(first.0, 0, 'x'.into()), 0);
        cloudleaf_session_bind_context(first.0, 77, 2, 0);
        assert_eq!(cloudleaf_session_last_outcome(first.0), 3);
        assert_eq!(cloudleaf_session_finish_commit(first.0, recovery, 1), 0);
        assert_eq!(
            cloudleaf_session_recover_original(first.0, recovery, 77, 2),
            0
        );
        assert!((*first.0).engine.pending_selection().is_none());
        cloudleaf_session_bind_context(first.0, 77, 3, 1);
        assert_eq!(cloudleaf_session_key(first.0, 0, 'x'.into()), 0);
        assert_eq!(cloudleaf_session_frame(second.0).preedit.length, 0);
    }
    // 回收最后两个宿主引用后，后台已经退出，存储状态可直接检查。
    drop(second);
    drop(first);
    let store = Store::open(paths.0.join("users")).unwrap();
    assert_eq!(store.latest_generation().unwrap(), 0);
}

#[test]
fn shared_runtime_applies_settings_and_manual_users_only_at_safe_points() {
    let paths = Paths::new();
    let mut store = Store::open(paths.0.join("users")).unwrap();
    let runtime = paths.open();
    let active = Context::open(runtime, 78);
    let idle = Context::open(runtime, 79);
    unsafe { cloudleaf_runtime_free(runtime) };
    active.input("ni");
    let settings = InputPreferencesRepository::new(paths.0.join("settings"));
    let current = settings.load().unwrap();
    let choice = InputPreferences {
        page_size: 2,
        scheme: InputScheme::Abbreviated,
        ..current.settings
    };
    let expected = settings.save(&choice).unwrap();
    let mut user = store.load().unwrap();
    user.add("测式", "ce shi").unwrap();
    store.save(&user, 0).unwrap();
    drop(store);
    idle.poll_until(|| unsafe {
        (*idle.0).frame.page_size == 2
            && (*idle.0)
                .engine
                .search_resources()
                .unwrap()
                .0
                .entries()
                .iter()
                .any(|entry| entry.text == "测式")
    });
    unsafe {
        cloudleaf_session_poll(active.0);
        assert_eq!((*active.0).frame.page_size, 5);
        assert_eq!(value(cloudleaf_session_frame(active.0).preedit), "ni");
        assert_eq!(cloudleaf_session_key(active.0, 4, 0), 1);
    }
    active.poll_until(|| unsafe { (*active.0).frame.page_size == expected.page_size });
}

#[test]
fn native_settings_receipt_tracks_actual_application_and_retires_on_exit() {
    let paths = Paths::new();
    let directory = paths.0.join("settings");
    let runtime = paths.open();
    let session = Context::open(runtime, 86);
    unsafe { cloudleaf_runtime_free(runtime) };
    session.input("ni");
    let desired = InputPreferencesRepository::new(directory.clone())
        .save(&InputPreferences {
            page_size: 3,
            ..Default::default()
        })
        .unwrap();
    session.poll_until(|| {
        read_runtime_receipts(&directory)
            .unwrap()
            .iter()
            .any(|receipt| {
                receipt.pending_revision == Some(desired.revision)
                    && receipt.active.page_size == 5
                    && receipt.status == RuntimeSettingsStatus::Deferred
                    && receipt.process_id == std::process::id()
            })
    });
    assert_eq!(unsafe { cloudleaf_session_key(session.0, 4, 0) }, 1);
    session.poll_until(|| {
        read_runtime_receipts(&directory)
            .unwrap()
            .iter()
            .any(|receipt| {
                receipt.active == desired
                    && receipt.pending_revision.is_none()
                    && receipt.status == RuntimeSettingsStatus::Applied
                    && receipt.dictionary_version.is_some()
            })
    });
    drop(session);
    assert!(read_runtime_receipts(&directory).unwrap().is_empty());
}

#[test]
#[ignore = "需要先提供固定许可版 CC-CEDICT 和 Unihan 文件"]
fn production_dictionary_is_live_and_cold_reload_preserves_fallback() {
    let paths = Paths::new();
    let base = DictionaryArtifact::new(
        PathBuf::from(std::env::var_os("CLOUDLEAF_R41_BASE").unwrap()),
        "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431".into(),
    )
    .unwrap();
    let selected = paths.0.join("selected-approved-unihan.tsv");
    fs::copy(std::env::var_os("CLOUDLEAF_R41_UNIHAN").unwrap(), &selected).unwrap();
    let unihan = DictionaryArtifact::new(
        selected.clone(),
        "1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e".into(),
    )
    .unwrap();
    let repo = LanguageResourceRepository::new(paths.0.join("settings"));
    let configured = repo
        .save(1, ResourceAction::Select(ResourceSlot::Base, base))
        .unwrap();
    let mut writer = Store::open(paths.0.join("users")).unwrap();
    let mut manual = writer.load().unwrap();
    manual.add("云笺测式", "yun jian ce shi").unwrap();
    writer.save(&manual, 0).unwrap();
    let first = reopen(&paths, 81);
    first.poll_until(|| unsafe { cloudleaf_session_status(first.0).resource_state == 4 });
    assert_eq!(entries(first.0), 64);
    drop(writer);
    first.poll_until(|| entries(first.0) == 123_545);
    let rejected = repo
        .save(
            configured.revision,
            ResourceAction::Select(ResourceSlot::Base, unihan),
        )
        .unwrap();
    fs::write(selected, b"invalid SHA-256").unwrap();
    first.poll_until(|| unsafe {
        matches!(cloudleaf_session_status(first.0).resource_state, 5 | 6)
    });
    assert_eq!(entries(first.0), 123_545);
    drop(first);
    let second = reopen(&paths, 82);
    second.poll_until(|| unsafe { cloudleaf_session_status(second.0).resource_state == 7 });
    assert_eq!(entries(second.0), 123_545);
    unsafe {
        assert_eq!(
            cloudleaf_session_status(second.0).desired_resource_revision,
            rejected.revision
        );
    }
}

fn reopen(paths: &Paths, document: u64) -> Context {
    let runtime = paths.open();
    let context = Context::open(runtime, document);
    unsafe { cloudleaf_runtime_free(runtime) };
    context
}

fn entries(session: *const Session) -> usize {
    unsafe {
        (*session)
            .engine
            .search_resources()
            .unwrap()
            .0
            .entries()
            .len()
    }
}

unsafe fn describe(session: *const Session) -> (u64, u64, String, String, String) {
    let offer = unsafe { cloudleaf_session_prepare_commit(session) };
    (
        offer.id,
        offer.revision,
        value(offer.text),
        value(offer.original),
        value(offer.candidate_id),
    )
}
