use super::*;
use cloudleaf_settings::{
    InputPreferences, InputPreferencesRepository, InputScheme, RuntimeSettingsStatus,
    read_runtime_receipts,
};
use cloudleaf_types::{InputEvent, Key};
use cloudleaf_user::{ErrorKind, Store};

struct Fixture {
    directory: PathBuf,
    settings: PathBuf,
    users: PathBuf,
}
impl Fixture {
    fn new(host: &Host) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "cloudleaf-round40-runtime-{}-{}",
            std::process::id(),
            host.instance
        ));
        let settings = directory.join("TranslationPanel");
        let users = directory.join("user-dictionary");
        std::fs::create_dir_all(&settings).unwrap();
        Self {
            directory,
            settings,
            users,
        }
    }

    fn runtime(&self, host: &Host) -> Runtime {
        Runtime::start_at(host, self.settings.clone(), self.users.clone()).unwrap()
    }

    fn preferences(&self) -> InputPreferencesRepository {
        InputPreferencesRepository::new(self.settings.clone())
    }

    fn input_file(&self) -> PathBuf {
        self.settings.join("input-settings.json")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[track_caller]
fn wait(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !predicate() {
        assert!(Instant::now() < deadline, "等待宿主边界的后台回执超时");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn handle(host: &Host, event: InputEvent) {
    let actual = host.engine.borrow_mut().handle(event).frame;
    let mut projected = host.projection.borrow_mut().handle(event).frame;
    projected.revision = actual.revision;
    assert_eq!(actual, projected);
}

fn activate(host: &Host) {
    handle(host, InputEvent::Activate);
}

fn text(host: &Host, value: &str) {
    for c in value.chars() {
        handle(host, InputEvent::Key(Key::Char(c)));
    }
}

#[test]
fn round40_two_native_hosts_apply_only_at_safe_boundaries_and_retire_receipts() {
    let first = new_host().unwrap();
    let second = new_host().unwrap();
    activate(&first);
    activate(&second);
    let test = Fixture::new(&first);
    let mut a = test.runtime(&first);
    let mut b = test.runtime(&second);
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        read_runtime_receipts(&test.settings).is_ok_and(|r| r.len() == 2)
            && a.active_user.is_some()
            && b.active_user.is_some()
    });

    let repo = test.preferences();
    let original = repo.save(&InputPreferences::default()).unwrap();
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        a.active_settings_revision() == original.revision
            && b.active_settings_revision() == original.revision
    });
    let original_bytes = std::fs::read(test.input_file()).unwrap();
    text(&first, "ni");
    let before = first.engine.borrow().frame();
    let next = repo
        .save(&InputPreferences {
            scheme: InputScheme::Abbreviated,
            page_size: 3,
            ..original.clone()
        })
        .unwrap();
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, true);
        read_runtime_receipts(&test.settings).is_ok_and(|r| {
            r.len() == 2
                && r.iter().all(|row| {
                    row.status == RuntimeSettingsStatus::Deferred
                        && row.active.revision == original.revision
                        && row.pending_revision == Some(next.revision)
                        && row.configuration_directory.as_ref() == Some(&test.settings)
                })
        })
    });
    assert_eq!(first.engine.borrow().frame(), before);
    handle(&first, InputEvent::Key(Key::Escape));
    first.quarantined.set(true);
    a.tick(&first, false);
    assert_eq!(a.active_settings_revision(), original.revision);
    first.quarantined.set(false);
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        a.active_settings_revision() == next.revision
            && b.active_settings_revision() == next.revision
    });
    assert_eq!(first.engine.borrow().frame().page_size, 3);
    assert_eq!(
        second.projection.borrow().pinyin_scheme(),
        first.engine.borrow().pinyin_scheme()
    );

    let next = repo
        .save(&InputPreferences {
            scheme: InputScheme::Xiaohe,
            ..next
        })
        .unwrap();
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        a.active_settings_revision() == next.revision
            && b.active_settings_revision() == next.revision
    });
    assert_eq!(
        first.engine.borrow().pinyin_scheme(),
        Some(&next.scheme_config())
    );

    // 有效的旧文件不能降级当前已经应用的双拼设置。
    std::fs::write(test.input_file(), original_bytes).unwrap();
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        read_runtime_receipts(&test.settings).is_ok_and(|r| {
            r.len() == 2
                && r.iter().all(|row| {
                    row.status == RuntimeSettingsStatus::Rejected
                        && row.reason
                            == Some(cloudleaf_settings::RuntimeSettingsReason::StaleRevision)
                        && row.pending_revision == Some(original.revision)
                        && row.active.revision == next.revision
                })
        })
    });
    assert_eq!(a.active_settings_revision(), next.revision);
    assert_eq!(b.active_settings_revision(), next.revision);

    std::fs::write(test.input_file(), b"broken").unwrap();
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        read_runtime_receipts(&test.settings).is_ok_and(|r| {
            r.len() == 2
                && r.iter().all(|row| {
                    row.status == RuntimeSettingsStatus::Rejected
                        && row.active.revision == next.revision
                })
        })
    });
    let host_a = a.host_id.clone();
    drop(a);
    wait(|| {
        b.tick(&second, false);
        read_runtime_receipts(&test.settings)
            .is_ok_and(|r| r.len() == 1 && r.iter().all(|row| row.host_id != host_a))
            && cloudleaf_settings::LanguageResourceRepository::new(test.settings.clone())
                .receipts()
                .is_ok_and(|r| r.len() == 1 && r[0].host_id == b.host_id)
    });
    let restarted = test.runtime(&first);
    assert_ne!(restarted.host_id, host_a);
    assert_eq!(restarted.active_settings_revision(), 1);
    assert_eq!(
        first.engine.borrow().pinyin_scheme(),
        Some(&InputPreferences::default().scheme_config())
    );
}

#[test]
fn round41_native_preferences_preserve_composition_while_display_policy_changes() {
    use cloudleaf_settings::PunctuationPreference;
    use cloudleaf_types::{InputMode, KeyDisposition};
    let host = new_host().unwrap();
    activate(&host);
    let fixture = Fixture::new(&host);
    let mut runtime = fixture.runtime(&host);
    let repo = fixture.preferences();
    let original = repo.save(&InputPreferences::default()).unwrap();
    wait(|| {
        runtime.tick(&host, false);
        runtime.active_settings_revision() == original.revision
    });
    let source = runtime.candidate_presentation().definition_generation;
    std::fs::write(
        fixture.settings.join("candidate-definitions.json"),
        br#"{"version":1,"source":null}"#,
    )
    .unwrap();
    wait(|| {
        runtime.tick(&host, false);
        runtime.candidate_presentation().definition_generation != source
    });
    text(&host, "nihao");
    let frame = host.engine.borrow().frame();
    let changed = repo
        .save(&InputPreferences {
            punctuation: PunctuationPreference::Ascii,
            candidate_annotations: false,
            candidate_definitions: false,
            ..original.clone()
        })
        .unwrap();
    wait(|| {
        runtime.tick(&host, true);
        let view = runtime.candidate_presentation();
        !view.annotations && !view.definitions
    });
    assert_eq!(host.engine.borrow().frame(), frame);
    assert_eq!(runtime.active_settings_revision(), original.revision);
    let prior = host
        .engine
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char(',')))
        .commit
        .unwrap();
    let pending = host
        .projection
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char(',')))
        .commit
        .unwrap();
    assert_eq!(prior, pending);
    assert!(prior.text.ends_with('，'));
    runtime.tick(&host, false);
    assert_eq!(runtime.active_settings_revision(), original.revision);
    handle(&host, InputEvent::CommitSucceeded { id: prior.id });
    wait(|| {
        runtime.tick(&host, false);
        runtime.active_settings_revision() == changed.revision
    });
    assert_eq!(
        host.engine.borrow().key_disposition(Key::Char(',')),
        KeyDisposition::PassThrough
    );
    text(&host, "nihao");
    let ascii = host
        .engine
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char(',')))
        .commit
        .unwrap();
    let same = host
        .projection
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char(',')))
        .commit
        .unwrap();
    assert_eq!(ascii, same);
    assert!(ascii.text.ends_with(','));
    handle(&host, InputEvent::CommitSucceeded { id: ascii.id });
    handle(&host, InputEvent::SetMode(InputMode::English));
    assert_eq!(
        host.engine.borrow().key_disposition(Key::Char(',')),
        KeyDisposition::PassThrough
    );
    assert_eq!(
        host.projection.borrow().key_disposition(Key::Char(',')),
        KeyDisposition::PassThrough
    );
    handle(&host, InputEvent::SetMode(InputMode::Chinese));
    drop(runtime);
    std::fs::remove_file(fixture.input_file()).unwrap();
    let mut restarted = fixture.runtime(&host);
    assert_eq!(restarted.active_settings_revision(), 1);
    assert_eq!(
        host.engine.borrow().key_disposition(Key::Char(',')),
        KeyDisposition::Handle
    );
    restarted.tick(&host, false);
    assert_eq!(
        host.projection.borrow().key_disposition(Key::Char(',')),
        KeyDisposition::Handle
    );
}

#[test]
#[ignore = "需要两个固定且已核准的生产词典原件"]
fn round41_native_recovers_verified_previous_base_after_damaged_cold_start() {
    use cloudleaf_settings::{
        DictionaryArtifact, LanguageResourceRepository, ResourceAction, ResourceSlot, ResourceState,
    };
    let host = new_host().unwrap();
    activate(&host);
    let fixture = Fixture::new(&host);
    let repo = LanguageResourceRepository::new(fixture.settings.clone());
    let previous = DictionaryArtifact::new(
        std::env::var_os("CLOUDLEAF_ROUND29_BASE").unwrap().into(),
        "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431".into(),
    )
    .unwrap();
    let selected = repo
        .save(
            1,
            ResourceAction::Select(ResourceSlot::Base, previous.clone()),
        )
        .unwrap();
    let replacement = fixture.directory.join("new-base.tsv");
    std::fs::copy(
        std::env::var_os("CLOUDLEAF_ROUND29_UNIHAN").unwrap(),
        &replacement,
    )
    .unwrap();
    let replacement_artifact = DictionaryArtifact::new(
        replacement.clone(),
        "1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e".into(),
    )
    .unwrap();
    let desired = repo
        .save(
            selected.revision,
            ResourceAction::Select(ResourceSlot::Base, replacement_artifact),
        )
        .unwrap();
    std::fs::write(&replacement, b"bad resource").unwrap();

    let mut runtime = fixture.runtime(&host);
    assert_eq!(
        runtime.resources.receipt().state,
        ResourceState::StartupFallback
    );
    wait(|| {
        runtime.tick(&host, false);
        runtime.resources.receipt().state == ResourceState::Recovered
    });
    let receipt = runtime.resources.receipt();
    assert_eq!(receipt.desired_revision, desired.revision);
    assert_ne!(receipt.active_revision, desired.revision);
    assert_eq!(receipt.active.base.runtime_sha256, previous.sha256());
    assert!(receipt.active.supplement.is_none());
    assert!(receipt.error.as_deref().unwrap().contains("校验失败"));
    assert_eq!(repo.load().unwrap(), desired);
    for engine in [&host.engine, &host.projection] {
        assert_eq!(
            engine
                .borrow()
                .search_resources()
                .unwrap()
                .0
                .entries()
                .len(),
            123_544
        );
    }
}

fn update_dictionary(
    test: &Fixture,
    change: impl FnOnce(&mut cloudleaf_user::UserDictionary),
) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut store = loop {
        match Store::open(test.users.clone()) {
            Ok(store) => break store,
            Err(error) if error.kind == ErrorKind::Busy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25))
            }
            Err(error) => panic!("设置端无法编辑用户词库：{error}"),
        }
    };
    let mut dictionary = store.load().unwrap();
    let generation = dictionary.generation();
    change(&mut dictionary);
    store.save(&dictionary, generation).unwrap().generation()
}

#[test]
fn round40_native_hosts_keep_composition_then_observe_added_and_disabled_word() {
    let first = new_host().unwrap();
    let second = new_host().unwrap();
    activate(&first);
    activate(&second);
    let test = Fixture::new(&first);
    let mut a = test.runtime(&first);
    let mut b = test.runtime(&second);
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        a.active_user.is_some() && b.active_user.is_some()
    });
    text(&first, "nihao");
    let before = first.engine.borrow().frame();
    let mut id = String::new();
    let generation =
        update_dictionary(&test, |current| id = current.add("云笺", "ni hao").unwrap());
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        a.pending_user
            .as_ref()
            .is_some_and(|user| user.generation == generation)
            && b.active_user
                .as_ref()
                .is_some_and(|user| user.generation == generation)
    });
    assert_eq!(first.engine.borrow().frame(), before);
    handle(&first, InputEvent::Key(Key::Escape));
    wait(|| {
        a.tick(&first, false);
        a.active_user
            .as_ref()
            .is_some_and(|user| user.generation == generation)
    });
    for host in [&first, &second] {
        text(host, "nihao");
        assert!(
            host.engine
                .borrow()
                .frame()
                .candidates
                .iter()
                .any(|c| c.text == "云笺")
        );
        handle(host, InputEvent::Key(Key::Escape));
    }

    let generation = update_dictionary(&test, |current| current.set_enabled(&id, false).unwrap());
    wait(|| {
        a.tick(&first, false);
        b.tick(&second, false);
        [&a, &b].iter().all(|runtime| {
            runtime
                .active_user
                .as_ref()
                .is_some_and(|u| u.generation == generation)
        }) && cloudleaf_settings::LanguageResourceRepository::new(test.settings.clone())
            .receipts()
            .is_ok_and(|r| {
                r.len() == 2
                    && r.iter().all(|row| {
                        row.user_generation == Some(generation)
                            && row.user_directory.as_ref() == Some(&test.users)
                    })
            })
    });
    for host in [&first, &second] {
        text(host, "nihao");
        assert!(
            !host
                .engine
                .borrow()
                .frame()
                .candidates
                .iter()
                .any(|c| c.text == "云笺")
        );
    }
}

#[test]
#[ignore = "需要已核验的固定 Unihan 17.0.0 词典原件"]
fn round40_native_fixed_dictionary_changes_reject_damaged_input_with_recovery() {
    use cloudleaf_settings::{
        DictionaryArtifact, LanguageResourceRepository, ResourceAction, ResourceSlot, ResourceState,
    };

    let host = new_host().unwrap();
    activate(&host);
    let test = Fixture::new(&host);
    let path = test.directory.join("verified-unihan.tsv");
    std::fs::copy(std::env::var_os("CLOUDLEAF_ROUND29_UNIHAN").unwrap(), &path).unwrap();
    let artifact = DictionaryArtifact::new(
        path.clone(),
        "1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e".into(),
    )
    .unwrap();
    let repo = LanguageResourceRepository::new(test.settings.clone());
    let mut runtime = test.runtime(&host);
    wait(|| {
        runtime.tick(&host, false);
        runtime.active_user.is_some() && runtime.resources.receipt().active_revision == 1
    });
    let startup = host
        .engine
        .borrow()
        .search_snapshot_version()
        .unwrap()
        .to_owned();
    let config = repo
        .save(
            1,
            ResourceAction::Select(ResourceSlot::Base, artifact.clone()),
        )
        .unwrap();
    wait(|| {
        runtime.tick(&host, false);
        runtime.resources.receipt().active_revision == config.revision
    });
    assert_eq!(
        runtime.resources.receipt().active.base.runtime_sha256,
        artifact.sha256()
    );
    assert_eq!(
        host.engine
            .borrow()
            .search_resources()
            .unwrap()
            .0
            .entries()
            .len(),
        44_431
    );
    let approved = host
        .engine
        .borrow()
        .search_snapshot_version()
        .unwrap()
        .to_owned();
    assert_ne!(approved, startup);

    std::fs::write(&path, b"damaged").unwrap();
    let damaged_revision = config.revision + 1;
    let config_path = test.settings.join("language-resources.json");
    let config_text = std::fs::read_to_string(&config_path).unwrap();
    let current_revision = format!("\"revision\": {}", config.revision);
    assert!(config_text.contains(&current_revision));
    // 注入有效后继配置引用，但原件已经损坏。
    std::fs::write(
        config_path,
        config_text.replace(
            &current_revision,
            &format!("\"revision\": {damaged_revision}"),
        ),
    )
    .unwrap();
    wait(|| {
        runtime.tick(&host, false);
        runtime.resources.receipt().desired_revision == damaged_revision
            && runtime.resources.receipt().state == ResourceState::Rejected
    });
    assert_eq!(runtime.resources.receipt().active_revision, config.revision);
    assert_eq!(
        host.engine.borrow().search_snapshot_version(),
        Some(approved.as_str())
    );
    assert_eq!(
        host.projection.borrow().search_snapshot_version(),
        Some(approved.as_str())
    );

    let reset = repo
        .save(damaged_revision, ResourceAction::ResetBase)
        .unwrap();
    wait(|| {
        runtime.tick(&host, false);
        runtime.resources.receipt().active_revision == reset.revision
    });
    assert_eq!(
        host.engine.borrow().search_snapshot_version(),
        Some(startup.as_str())
    );
}

#[test]
fn round40_native_retired_thread_keeps_budget_until_actual_exit() {
    let reservation = Arc::new(budget::reserve_batch(1, 1024).unwrap());
    let (ready, release) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || release.recv().unwrap());
    Runtime::retire_workers(&reservation, [Some(worker)]);
    reap();
    assert_eq!(Arc::strong_count(&reservation), 2);
    ready.send(()).unwrap();
    wait(|| {
        reap();
        Arc::strong_count(&reservation) == 1
    });
}

#[test]
fn round40_native_backgrounds_stop_when_the_os_owner_exits_without_runtime_drop() {
    let (fixture, mut runtime) = std::thread::spawn(|| {
        let host = new_host().unwrap();
        activate(&host);
        let fixture = Fixture::new(&host);
        let mut runtime = fixture.runtime(&host);
        wait(|| {
            runtime.tick(&host, false);
            let registered = read_runtime_receipts(&fixture.settings).is_ok_and(|r| r.len() == 1);
            let resource =
                cloudleaf_settings::LanguageResourceRepository::new(fixture.settings.clone())
                    .receipts()
                    .is_ok_and(|r| r.len() == 1);
            registered && resource && runtime.active_user.is_some()
        });
        (fixture, runtime)
    })
    .join()
    .unwrap();

    // 保留运行时和信箱，确保只有真实的 owner 线程退出可以结束后台工作。
    wait(|| {
        read_runtime_receipts(&fixture.settings).is_ok_and(|r| r.is_empty())
            && cloudleaf_settings::LanguageResourceRepository::new(fixture.settings.clone())
                .receipts()
                .is_ok_and(|r| r.is_empty())
            && runtime.users.send(user_worker::Work::Refresh).is_err()
    });
    let workers = [
        runtime.settings.stop(),
        runtime.resources.stop(),
        runtime.users.stop_background(),
    ];
    assert!(workers.iter().all(Option::is_some));
    for worker in workers.into_iter().flatten() {
        wait(|| {
            // 安全：测试仍持有此线程句柄，等待零毫秒只证明实际退出。
            unsafe { WaitForSingleObject(HANDLE(worker.as_raw_handle()), 0) == WAIT_OBJECT_0 }
        });
        worker.join().unwrap();
    }
}

#[test]
#[ignore = "需要固定 CC-CEDICT 和研究补充词典原件"]
fn round40_native_approved_dictionary_and_opt_in_supplement_reach_active_frame() {
    use cloudleaf_settings::{
        DictionaryArtifact, LanguageResourceRepository, ResourceAction, ResourceAdmission,
        ResourceSlot, ResourceState,
    };
    let host = new_host().unwrap();
    activate(&host);
    let fixture = Fixture::new(&host);
    let mut runtime = fixture.runtime(&host);
    let repo = LanguageResourceRepository::new(fixture.settings.clone());
    let artifact = |key: &str, sha: &str| {
        DictionaryArtifact::new(std::env::var_os(key).unwrap().into(), sha.to_owned()).unwrap()
    };
    let base = artifact(
        "CLOUDLEAF_ROUND29_BASE",
        "03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431",
    );
    let supplement = artifact(
        "CLOUDLEAF_ROUND29_SUPPLEMENT",
        "edcb27080fac434637c83985eebd4c4f62d12e09943e4278a69fdc000b01e430",
    );
    let selected = repo
        .save(1, ResourceAction::Select(ResourceSlot::Base, base.clone()))
        .unwrap();
    wait_applied_layers(&host, &mut runtime, selected.revision, 123_544);
    assert!(runtime.resources.receipt().active.supplement.is_none());
    assert_eq!(
        runtime.resources.receipt().active.base.runtime_sha256,
        base.sha256()
    );
    let previous = runtime.resources.current.0.clone();
    let selected = repo
        .save(
            selected.revision,
            ResourceAction::Select(ResourceSlot::Supplement, supplement.clone()),
        )
        .unwrap();
    wait_applied_layers(&host, &mut runtime, selected.revision, 123_544);
    assert!(Arc::ptr_eq(&runtime.resources.current.0, &previous));
    assert!(runtime.resources.receipt().active.supplement.is_none());
    drop(previous);
    let enabled = repo
        .save(
            selected.revision,
            ResourceAction::SetSupplementEnabled(true),
        )
        .unwrap();
    wait(|| {
        runtime.tick(&host, false);
        let receipt = runtime.resources.receipt();
        receipt.desired_revision == enabled.revision
            && receipt.state == ResourceState::ReloadRequired
    });
    let receipt = runtime.resources.receipt();
    assert_eq!(receipt.active_revision, selected.revision);
    assert!(receipt.active.supplement.is_none());
    assert!(
        receipt.error.as_deref().unwrap().contains("本模块共享预算"),
        "{:?}",
        receipt.error
    );
    eprintln!(
        "在用词典保留并拒绝超额热切换：{}",
        receipt.error.as_deref().unwrap()
    );
    assert_eq!(
        host.engine
            .borrow()
            .search_resources()
            .unwrap()
            .0
            .entries()
            .len(),
        123_544
    );
    assert_eq!(
        host.engine.borrow().search_snapshot_version(),
        host.projection.borrow().search_snapshot_version(),
    );

    // Runtime 正常停止后，只要 Host 尚持有引擎，资源预算仍受原 Host 保护。
    let active_guard = Arc::downgrade(
        host.native_snapshot_reservation.borrow()[0]
            .as_ref()
            .unwrap(),
    );
    let user_guard = Arc::downgrade(
        host.native_snapshot_reservation.borrow()[1]
            .as_ref()
            .unwrap(),
    );
    drop(runtime);
    assert!(active_guard.upgrade().is_some());
    assert!(user_guard.upgrade().is_some());
    drop(host);
    wait(|| {
        reap();
        repo.receipts().is_ok_and(|rows| rows.is_empty()) && active_guard.upgrade().is_none()
    });

    // 冷启动直接构建明确选中的合并词典，不要求两份大型索引同时常驻。
    let fresh = new_host().unwrap();
    activate(&fresh);
    let mut runtime = fixture.runtime(&fresh);
    wait_applied_layers(&fresh, &mut runtime, enabled.revision, 127_354);
    let active = runtime
        .resources
        .receipt()
        .active
        .supplement
        .as_ref()
        .unwrap();
    assert_eq!(active.runtime_sha256, supplement.sha256());
    assert_eq!(active.admission, ResourceAdmission::ResearchOnly);
    assert_eq!(
        runtime.resources.receipt().active.base.runtime_sha256,
        base.sha256()
    );
    assert!(runtime.resources.receipt().active_revision > selected.revision);
    text(&fresh, "ni");
    assert!(!fresh.engine.borrow().frame().candidates.is_empty());
}

fn wait_applied_layers(host: &Host, runtime: &mut Runtime, revision: u64, rows: usize) {
    use cloudleaf_settings::ResourceState;
    wait(|| {
        runtime.tick(host, false);
        let receipt = runtime.resources.receipt();
        assert!(
            receipt.desired_revision != revision || receipt.state != ResourceState::Rejected,
            "原生资源修订 {revision} 拒绝：{:?}；词库状态：{:?}",
            receipt.error,
            receipt.user_error
        );
        receipt.active_revision == revision
    });
    let engine = host.engine.borrow();
    let projection = host.projection.borrow();
    assert_eq!(
        engine.search_snapshot_version(),
        projection.search_snapshot_version()
    );
    assert_eq!(engine.search_resources().unwrap().0.entries().len(), rows);
}
