use cloudleaf_settings::{InputPreferences, InputScheme};
use cloudleaf_translation::*;
use cloudleaf_translation_panel::center::UserAction;
use cloudleaf_translation_panel::controller::{PanelController, ViewStatus};
use cloudleaf_translation_panel::definitions::DefinitionDirection;
use cloudleaf_translation_panel::platform::{CredentialStore, PlatformError};
use cloudleaf_translation_panel::resources::ResourceSlot;
use cloudleaf_translation_panel::settings::{DirectionChoice, ProviderChoice, Settings};
use ring::digest::{SHA256, digest};
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
struct FixtureStore(SessionSecretStore);
impl SecretStore for FixtureStore {
    fn get(&self, r: &str) -> Result<Secret, TranslationError> {
        self.0.get(r)
    }
}
impl CredentialStore for FixtureStore {
    fn set(&self, r: &str, s: Secret) -> Result<(), PlatformError> {
        self.0
            .insert(r.into(), s)
            .map_err(|_| PlatformError::Unavailable)
    }
    fn delete(&self, r: &str) -> Result<bool, PlatformError> {
        self.0.remove(r).map_err(|_| PlatformError::Unavailable)
    }
}
static NEXT: AtomicUsize = AtomicUsize::new(1);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "cloudleaf-r12-controller-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn catalog(&self) -> PathBuf {
        let package = self.0.join("dictionary");
        fs::create_dir_all(&package).unwrap();
        let mut hashes = Vec::new();
        for (name, text) in [
            ("LICENSE.txt", "MIT original mechanism fixture"),
            ("NOTICE.txt", "Not product gold"),
            ("SOURCE.json", "{}"),
        ] {
            fs::write(package.join(name), text).unwrap();
            hashes.push(
                digest(&SHA256, text.as_bytes())
                    .as_ref()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            );
        }
        let value = json!({"format":"cloudleaf-translation-dictionary-v1","schema_version":1,"version":"r12-mechanism",
            "sources":[{"id":"fixture","version":"1","artifact_sha256":"1".repeat(64),"license_id":"MIT","license_file":"LICENSE.txt","license_sha256":hashes[0],"notice_file":"NOTICE.txt","notice_sha256":hashes[1],"source_lock_file":"SOURCE.json","source_lock_sha256":hashes[2],"review_status":"approved_bounded_scope","scope":["raw_gloss"]}],
            "entries":[{"id":"fixture-1","source_id":"fixture","source_record_id":"original-1","headword":"你好🙂","raw_glosses":["mechanism gloss🙂"],"status":"research_only"}],"mappings":[]});
        let path = package.join("catalog.json");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn wait(panel: &mut PanelController, predicate: impl Fn(&PanelController) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        panel.tick();
        if predicate(panel) {
            break;
        }
        assert!(
            Instant::now() < end,
            "status {:?} error {:?}",
            panel.status,
            panel.error
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn active_dictionary_identity_invalidates_panel_definition_and_translation() {
    use cloudleaf_settings::{
        DictionaryIdentity, LanguageResourceIdentity, LanguageResourceRepository,
        ResourceAdmission, ResourceReceipt, ResourceState,
    };
    let fixation = Fixture::new();
    let repo = LanguageResourceRepository::new(fixation.0.clone());
    let catalog = fixation.catalog();
    let sha = "a".repeat(64);
    let index = json!({
        "format":"cloudleaf-semantic-lookup-v1","schema_version":1,"scope":"research_only",
        "bundle_manifest_sha256":sha,"content_sha256":sha,
        "catalogs":[{"namespace":"zh","language":"zh","manifest_sha256":sha,"facts_sha256":sha,"runtime_sha256":sha}],
        "sources":[{"id":"fixture","version":"1","artifact_sha256":sha,"license_id":"MIT","status":"research_only"}],
        "entries":[{"namespace":"zh","entry_id":"word:1","headword":"你好🙂"}],
        "senses":[{"id":"sense:1","namespace":"zh","entry_id":"word:1","language":"zh","definition":"hello",
                   "english_source_gloss":true,"part_of_speech":null,
                   "assertions":[{"source_id":"fixture","unit_id":"1","pointer":"test:1","sha256":sha}]}],
        "relations":[],"phrases":[]
    });
    let index_bytes = serde_json::to_vec(&index).unwrap();
    let index_sha: String = digest(&SHA256, &index_bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let index_path = fixation.0.join("definitions.json");
    fs::write(&index_path, index_bytes).unwrap();
    let mut panel = PanelController::new(
        fixation.0.clone(),
        Some(catalog),
        Arc::new(FixtureStore::default()),
    )
    .unwrap();
    wait(&mut panel, |state| state.available());
    let mut receipt = ResourceReceipt {
        host_id: "owned-test".into(),
        process_id: std::process::id(),
        configuration_directory: None,
        user_directory: None,
        desired_revision: 1,
        active_revision: 1,
        generation: 1,
        active: LanguageResourceIdentity {
            base: DictionaryIdentity {
                version: "old".into(),
                runtime_sha256: sha.clone(),
                source_id: "fixture".into(),
                source_sha256: None,
                source_lock: None,
                source_lock_sha256: None,
                license_id: "MIT".into(),
                license_sha256: None,
                admission: ResourceAdmission::StartupUnregistered,
            },
            supplement: None,
            snapshot_sha256: sha,
            model_sha256: None,
        },
        user_generation: None,
        user_error: None,
        state: ResourceState::Applied,
        error: None,
    };
    repo.publish_receipt(&receipt).unwrap();
    panel.refresh_runtime_settings();
    wait(&mut panel, |state| {
        state.dictionary_hosts == [receipt.clone()]
    });
    panel.set_text("你好🙂".into());
    start_after_queue_drains(&mut panel);
    wait(&mut panel, |state| state.result().is_some());
    panel
        .lookup_definition(index_path, index_sha, DefinitionDirection::ChineseHeadword)
        .unwrap();
    wait(&mut panel, |state| {
        state.definitions.contents.contains("sense:1")
    });
    let copied = panel.definition_text_to_copy().unwrap();
    assert!(copied.contains("hello"));
    assert!(copied.contains("来源：fixture"));
    receipt.desired_revision = 2;
    receipt.state = ResourceState::Deferred;
    repo.publish_receipt(&receipt).unwrap();
    panel.refresh_runtime_settings();
    wait(&mut panel, |state| {
        state.dictionary_hosts == [receipt.clone()]
    });
    assert!(panel.result().is_some());
    assert!(panel.definitions.contents.contains("sense:1"));

    receipt.active_revision = 2;
    receipt.generation += 1;
    receipt.active.base.version = "new".into();
    receipt.active.snapshot_sha256 = "b".repeat(64);
    receipt.state = ResourceState::Applied;
    repo.publish_receipt(&receipt).unwrap();
    panel.refresh_runtime_settings();
    wait(&mut panel, |state| {
        state.dictionary_hosts == [receipt.clone()]
    });
    assert_eq!(panel.text, "你好🙂");
    assert!(panel.definitions.contents.is_empty());
    assert!(panel.result().is_none());
    assert!(panel.copy_text().is_err());
}

#[test]
fn definitions_keep_long_source_entries_and_drop_pending_results_after_edit() {
    let local = Fixture::new();
    let sha = "a".repeat(64);
    let long = "完整释义坐标和来源。".repeat(65);
    let index = json!({
        "format": "cloudleaf-semantic-lookup-v1", "schema_version": 1, "scope": "research_only",
        "bundle_manifest_sha256": sha, "content_sha256": sha,
        "catalogs": [{"namespace":"zh", "language":"zh", "manifest_sha256":sha, "facts_sha256":sha, "runtime_sha256":sha}],
        "sources": [{"id":"fixture", "version":"1", "artifact_sha256":sha, "license_id":"MIT", "status":"research_only"}],
        "entries": [{"namespace":"zh", "entry_id":"word:1", "headword":"问候语"}],
        "senses": [{"id":"sense:1", "namespace":"zh", "entry_id":"word:1", "language":"zh",
                    "definition":long, "english_source_gloss":true, "part_of_speech":null,
                    "assertions":[{"source_id":"fixture", "unit_id":"1", "pointer":"test:1", "sha256":sha}]}],
        "relations":[],"phrases":[]
    });
    let path = local.0.join("lookup.json");
    let bytes = serde_json::to_vec(&index).unwrap();
    fs::write(&path, &bytes).unwrap();
    let exact: String = digest(&SHA256, &bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut panel =
        PanelController::new(local.0.clone(), None, Arc::new(FixtureStore::default())).unwrap();
    panel.set_text("问候语".into());
    panel
        .lookup_definition(
            path.clone(),
            exact.clone(),
            DefinitionDirection::ChineseHeadword,
        )
        .unwrap();
    wait(&mut panel, |panel| !panel.definitions.pending);
    assert!(panel.definitions.contents.contains(&long));
    assert!(panel.definitions.contents.contains("word:1"));
    assert!(panel.definitions.contents.contains("sense:1"));
    assert!(panel.definitions.contents.contains("来源未提供"));
    assert!(panel.definitions.contents.contains("fixture · 1 · test:1"));
    assert!(panel.result().is_none() && panel.copy_text().is_err());

    panel.set_text(long.clone());
    panel
        .lookup_definition(
            path.clone(),
            exact.clone(),
            DefinitionDirection::EnglishGloss,
        )
        .unwrap();
    wait(&mut panel, |panel| !panel.definitions.pending);
    assert!(panel.definitions.contents.contains("sense:1"));
    panel
        .lookup_definition(
            path.clone(),
            exact.clone(),
            DefinitionDirection::EnglishGloss,
        )
        .unwrap();
    let prior = panel.definitions.task.unwrap();
    panel.set_text("修改原文".into());
    panel
        .lookup_definition(path.clone(), exact, DefinitionDirection::ChineseHeadword)
        .unwrap();
    let current = panel.definitions.task.unwrap();
    assert!(current.id > prior.id && current.input_revision > prior.input_revision);
    wait(&mut panel, |panel| !panel.definitions.pending);
    assert_eq!(panel.definitions.notice, "没有对应释义");
    assert!(!panel.definitions.contents.contains(&long));

    panel.set_text("问候语".into());
    panel
        .lookup_definition(path, "0".repeat(64), DefinitionDirection::ChineseHeadword)
        .unwrap();
    wait(&mut panel, |panel| !panel.definitions.pending);
    assert!(!panel.definitions.notice.is_empty());
    assert!(panel.definitions.contents.is_empty());
}

#[test]
fn dictionary_inspection_keeps_two_slots_and_preserves_previous_verified_identity() {
    let local = Fixture::new();
    let lexicon = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\nnihao\tni hao\t你好\t\tunknown\t\tfixture\trow1\tMIT\n";
    let path = local.0.join("runtime.tsv");
    fs::write(&path, lexicon).unwrap();
    let sha: String = digest(&SHA256, lexicon.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut panel =
        PanelController::new(local.0.clone(), None, Arc::new(FixtureStore::default())).unwrap();
    panel.inspect_resource(ResourceSlot::Base, path.clone(), sha.clone());
    panel.inspect_resource(ResourceSlot::Supplement, path.clone(), "0".repeat(64));
    wait(&mut panel, |panel| {
        panel.resources[0].is_some() && panel.resource_notice[1] == "词典格式或 SHA-256 不符"
    });
    let base = panel.resources[0].as_ref().unwrap();
    assert_eq!(base.sha256, sha);
    assert_eq!(base.entries, 1);
    assert_eq!(base.sources, ["fixture (MIT)"]);
    assert!(panel.resources[1].is_none());
    panel.inspect_resource(ResourceSlot::Base, path.clone(), "0".repeat(64));
    panel.inspect_resource(ResourceSlot::Supplement, path, sha.clone());
    wait(&mut panel, |panel| {
        panel.resource_notice[0] == "词典格式或 SHA-256 不符" && panel.resources[1].is_some()
    });
    assert_eq!(panel.resources[0].as_ref().unwrap().sha256, sha);
    assert!(panel.result().is_none() && panel.copy_text().is_err());
}

#[test]
fn unavailable_definition_index_reports_resource_and_disables_copy() {
    let fixture = Fixture::new();
    let mut panel =
        PanelController::new(fixture.0.clone(), None, Arc::new(FixtureStore::default())).unwrap();
    panel.set_text("问候语".into());
    panel
        .lookup_definition(
            fixture.0.join("missing.json"),
            "a".repeat(64),
            DefinitionDirection::ChineseHeadword,
        )
        .unwrap();
    wait(&mut panel, |panel| !panel.definitions.pending);
    assert_eq!(
        panel.definitions.notice,
        "无法读取语义索引。请检查资源路径及访问权限"
    );
    assert!(panel.definition_text_to_copy().is_none());
}

#[test]
#[ignore = "需要本地固定 ResearchOnly 语义索引"]
fn definitions_replay_fixed_research_index() {
    use cloudleaf_translation_ipc::{
        CANDIDATE_DEFINITION_VERSION, CandidateDefinitionOutcome, CandidateDefinitionReply,
        CandidateDefinitionRequest, read_frame, write_frame,
    };
    use cloudleaf_translation_panel::{
        definitions::{CandidateDefinitionSource, save_candidate_definition_source},
        native_definition_broker,
    };
    let index = PathBuf::from(std::env::var_os("CLOUDLEAF_DEFINITION_INDEX").expect("固定索引"));
    let sha = std::env::var("CLOUDLEAF_DEFINITION_SHA256").expect("固定索引 SHA-256");
    let fixture = Fixture::new();
    let mut panel =
        PanelController::new(fixture.0.clone(), None, Arc::new(FixtureStore::default())).unwrap();
    let dictionary: serde_json::Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
    let catalogs = dictionary["catalogs"].as_array().unwrap();
    let entry = dictionary["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| {
            entry["headword"] == "请问"
                && catalogs.iter().any(|catalog| {
                    catalog["language"] == "zh" && catalog["namespace"] == entry["namespace"]
                })
        })
        .unwrap();
    let sense = dictionary["senses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sense| {
            sense["namespace"] == entry["namespace"]
                && sense["entry_id"] == entry["entry_id"]
                && sense["english_source_gloss"] == true
        })
        .unwrap();
    save_candidate_definition_source(
        &fixture.0,
        Some(CandidateDefinitionSource::new(index.clone(), sha.clone()).unwrap()),
    )
    .unwrap();
    for (text, direction) in [
        ("请问", DefinitionDirection::ChineseHeadword),
        (
            sense["definition"].as_str().unwrap(),
            DefinitionDirection::EnglishGloss,
        ),
    ] {
        panel.set_text(text.into());
        panel
            .lookup_definition(index.clone(), sha.clone(), direction)
            .unwrap();
        wait(&mut panel, |panel| !panel.definitions.pending);
        let contents = &panel.definitions.contents;
        assert!(contents.contains("ResearchOnly"));
        assert!(contents.contains(sense["id"].as_str().unwrap()));
        assert!(contents.contains(sense["assertions"][0]["source_id"].as_str().unwrap()));
        assert!(panel.result().is_none());
    }

    for (query, expect_match) in [
        (sense["definition"].as_str().unwrap(), true),
        ("Cloudleaf missing exact source gloss", false),
    ] {
        let mut request = Vec::new();
        write_frame(
            &mut request,
            &CandidateDefinitionRequest {
                version: CANDIDATE_DEFINITION_VERSION,
                id: 41,
                headword: query.into(),
            },
        )
        .unwrap();
        let mut output = Vec::new();
        native_definition_broker::run_english(&fixture.0, request.as_slice(), &mut output).unwrap();
        let reply = read_frame::<CandidateDefinitionReply>(output.as_slice())
            .unwrap()
            .unwrap();
        assert!(reply.matches_request(41));
        match reply.outcome {
            CandidateDefinitionOutcome::Ready { contents } if expect_match => {
                assert!(contents.contains("ResearchOnly"));
                assert!(contents.contains(sense["id"].as_str().unwrap()));
                assert!(contents.contains(sense["assertions"][0]["source_id"].as_str().unwrap()));
            }
            CandidateDefinitionOutcome::Empty if !expect_match => {}
            _ => panic!("原始英文义项的精确索引输出不符合预期"),
        }
        assert!(panel.result().is_none());
    }
}

fn start_after_queue_drains(panel: &mut PanelController) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match panel.start() {
            Ok(()) => return,
            Err(TranslationError::Busy) => {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            Err(error) => panic!("unexpected request failure: {error}"),
        }
    }
}

#[test]
fn round27_settings_save_failure_preserves_active_translation_and_original() {
    let f = Fixture::new();
    let directory = f.0.join("settings");
    let mut panel = PanelController::new(
        directory.clone(),
        Some(f.catalog()),
        Arc::new(FixtureStore::default()),
    )
    .unwrap();
    wait(&mut panel, |p| {
        p.status == ViewStatus::Idle && !p.input_settings.working
    });
    let old = panel.settings.clone();
    let identity = panel.provider_identity().cloned();
    panel.set_text("你好🙂".into());
    panel.mark_settings_dirty();
    fs::write(&directory, b"isolated failure fixture").unwrap();
    panel
        .apply(Settings {
            provider: ProviderChoice::OfflineModel,
            offline_catalog: None,
            ..old.clone()
        })
        .unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Idle);
    assert!(panel.notice.contains("保存失败"));
    assert!(panel.available());
    assert!(!panel.dirty);
    assert_eq!(panel.settings, old);
    assert_eq!(panel.provider_identity().cloned(), identity);
    assert_eq!(panel.text, "你好🙂");
    panel.start().unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Completed);
    assert_eq!(panel.copy_text().unwrap(), "mechanism gloss🙂");
}

#[test]
fn round27_settings_center_replays_input_profile_and_real_user_store_operations() {
    let f = Fixture::new();
    let profile = f.0.join("settings");
    let words = f.0.join("words");
    let export = f.0.join("backup.clu");
    let mut panel =
        PanelController::new(profile.clone(), None, Arc::new(FixtureStore::default())).unwrap();
    wait(&mut panel, |p| !p.input_settings.working);
    panel.set_text("仍在编辑的原文".into());
    let value = InputPreferences {
        scheme: InputScheme::Abbreviated,
        mixed_input: true,
        page_size: 7,
        ..panel.input_settings.settings.clone()
    };
    panel.save_input_settings(value).unwrap();
    wait(&mut panel, |p| !p.input_settings.working);
    assert!(panel.input_settings.notice.contains("已保存"));
    let bound = cloudleaf_settings::InputPreferencesRepository::new(profile)
        .load()
        .unwrap();
    assert_eq!(bound.settings, panel.input_settings.settings);
    assert!(bound.settings.mixed_input);
    assert_eq!(panel.text, "仍在编辑的原文");

    fn action(panel: &mut PanelController, words: &std::path::Path, action: UserAction) {
        panel
            .manage_user_dictionary(words.to_owned(), action)
            .unwrap();
        wait(panel, |p| !p.user_settings.working);
        assert_eq!(panel.user_settings.notice, "用户词库操作完成");
    }
    action(&mut panel, &words, UserAction::Inspect);
    action(
        &mut panel,
        &words,
        UserAction::Add {
            text: "云笺".into(),
            pinyin: "yun jian".into(),
        },
    );
    let id = panel.user_settings.dictionary.entries[0].id.clone();
    action(
        &mut panel,
        &words,
        UserAction::Update {
            id: id.clone(),
            text: "云端".into(),
            pinyin: "yun duan".into(),
        },
    );
    action(&mut panel, &words, UserAction::ChangeLearning(true));
    assert!(panel.user_settings.dictionary.learning);
    action(&mut panel, &words, UserAction::Export(export.clone()));
    assert!(export.is_file());
    action(&mut panel, &words, UserAction::Remove(id));
    assert!(panel.user_settings.dictionary.entries.is_empty());
    action(&mut panel, &words, UserAction::Import(export));
    assert_eq!(panel.user_settings.dictionary.entries[0].text, "云端");
    action(&mut panel, &words, UserAction::ClearLearning);
    assert_eq!(panel.user_settings.dictionary.entries.len(), 1);
    assert!(!panel.user_settings.dictionary.backups.is_empty());
    assert_eq!(panel.text, "仍在编辑的原文");
    panel.begin_close();
    wait(&mut panel, PanelController::close_ready);
}

#[test]
fn offline_setup_is_lazy_and_reports_invalid_glossary_with_no_worker() {
    let f = Fixture::new();
    let catalog = f.0.join("catalog.json");
    fs::write(&catalog, b"invalid catalog contents").unwrap();
    let dir = f.0.join("settings");
    let settings = Settings {
        provider: ProviderChoice::OfflineModel,
        offline_catalog: Some(catalog),
        ..Settings::default()
    };
    cloudleaf_translation_panel::settings::SettingsRepository::new(dir.clone())
        .save(&settings)
        .unwrap();
    let mut panel = PanelController::new(dir, None, Arc::new(FixtureStore::default())).unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Idle);
    assert!(panel.worker_snapshot().is_some_and(|snapshot| {
        snapshot.stage == WorkerStage::NotStarted && snapshot.child_pid.is_none()
    }));
    panel.set_text("保留原文".into());
    panel
        .apply(Settings {
            offline_glossary: Some(f.0.join("unavailable-glossary.tsv")),
            ..settings
        })
        .unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::ProviderUnavailable);
    assert!(
        panel
            .error
            .as_ref()
            .is_some_and(|error| error.contains("术语表"))
    );
    assert!(panel.worker_snapshot().is_none());
    assert_eq!(panel.text, "保留原文");
    panel.begin_close();
    wait(&mut panel, PanelController::close_ready);
}

#[test]
fn actual_dictionary_roundtrip_keeps_research_status_original_and_capabilities() {
    let f = Fixture::new();
    let catalog = f.catalog();
    let mut panel = PanelController::new(
        f.0.join("settings"),
        Some(catalog),
        Arc::new(FixtureStore::default()),
    )
    .unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Idle);
    assert!(panel.worker_snapshot().is_none());
    assert!(!panel.supports_kind(TranslationKind::Sentence));
    assert!(panel.supports_auto());
    panel.set_text("你好🙂".into());
    panel.start().unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Completed);
    assert_eq!(panel.copy_text().unwrap(), "mechanism gloss🙂");
    assert_eq!(panel.text, "你好🙂");
    assert_eq!(
        panel.result().unwrap().output.quality,
        QualityStatus::ResearchOnly
    );
    panel.set_direction(DirectionChoice::EnglishChinese);
    assert!(panel.result().is_none());
    panel.set_text("mechanism gloss🙂".into());
    panel.start().unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Completed);
    assert_eq!(panel.copy_text().unwrap(), "你好🙂");
    panel.set_text("中文English\n🙂".repeat(2000));
    assert_eq!(panel.start(), Err(TranslationError::InputTooLong));
    panel.begin_close();
    wait(&mut panel, PanelController::close_ready);
}

#[test]
fn repeated_actions_changes_and_focus_invalidate_without_losing_input() {
    let f = Fixture::new();
    let catalog = f.catalog();
    let mut p = PanelController::new(
        f.0.join("s"),
        Some(catalog),
        Arc::new(FixtureStore::default()),
    )
    .unwrap();
    wait(&mut p, |p| p.status == ViewStatus::Idle);
    p.set_text("你好🙂".into());
    for _ in 0..30 {
        let result = p.start();
        assert!(result.is_ok() || result == Err(TranslationError::Busy));
    }
    p.cancel();
    for _ in 0..20 {
        p.tick();
        thread::yield_now();
    }
    assert!(p.result().is_none());
    assert_eq!(p.text, "你好🙂");
    start_after_queue_drains(&mut p);
    p.focus(false);
    p.tick();
    assert!(p.result().is_none());
    assert_eq!(p.start(), Err(TranslationError::StaleResult));
    p.focus(true);
    start_after_queue_drains(&mut p);
    p.mark_settings_dirty();
    assert!(p.result().is_none());
    assert_eq!(p.start(), Err(TranslationError::Busy));
    p.begin_close();
    wait(&mut p, PanelController::close_ready);
}

struct Server {
    endpoint: String,
    stop: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let (s, r) = (stop.clone(), requests.clone());
        let worker = thread::spawn(move || {
            let threads = Mutex::new(Vec::new());
            while !s.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let r = r.clone();
                        threads.lock().unwrap().push(thread::spawn(move||{
            let mut raw=Vec::new();let mut buffer=[0;4096];let body=loop{let n=socket.read(&mut buffer).unwrap_or(0);if n==0{return;}raw.extend_from_slice(&buffer[..n]);if let Some(pos)=raw.windows(4).position(|v|v==b"\r\n\r\n"){let head=String::from_utf8_lossy(&raw[..pos]);let len=head.lines().find_map(|l|l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v|v.trim().parse::<usize>().ok())).unwrap();if raw.len()>=pos+4+len{break String::from_utf8(raw[pos+4..].to_vec()).unwrap();}}};
            r.fetch_add(1,Ordering::AcqRel);let delayed=body.contains("old")||body.contains("timeout");if delayed{thread::sleep(Duration::from_millis(if body.contains("timeout"){1600}else{350}));}
            let (code,body)=if body.contains("old-error"){(401,"{}".to_string())}else{(200,json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"local server generated fixture"}}]}).to_string())};
            let _=write!(socket,"HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
        }));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(_) => break,
                }
            }
            for t in threads.into_inner().unwrap() {
                t.join().unwrap();
            }
        });
        Self {
            endpoint,
            stop,
            requests,
            worker: Some(worker),
        }
    }
    fn await_request(&self, n: usize) {
        let end = Instant::now() + Duration::from_secs(4);
        while self.requests.load(Ordering::Acquire) < n {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(2));
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}
fn online(f: &Fixture, server: &Server) -> (PanelController, Arc<FixtureStore>) {
    let store = Arc::new(FixtureStore::default());
    let mut p = PanelController::new(f.0.join("s"), None, store.clone()).unwrap();
    wait(&mut p, |p| p.status != ViewStatus::Preparing);
    let settings = Settings {
        provider: ProviderChoice::Online,
        endpoint: server.endpoint.clone(),
        model: "fixture-only".into(),
        network_enabled: true,
        allow_loopback_http: true,
        connect_timeout_secs: 1,
        total_timeout_secs: 1,
        ..Settings::default()
    };
    store
        .set(
            &settings.credential_reference(),
            Secret::new("fixture-not-real".into()).unwrap(),
        )
        .unwrap();
    p.apply(settings).unwrap();
    wait(&mut p, |p| p.status == ViewStatus::Idle);
    (p, store)
}

#[test]
fn local_service_switch_reuses_panel_and_keeps_original_and_consent() {
    let fixture = Fixture::new();
    let catalog = fixture.catalog();
    let server = Server::new();
    let directory = fixture.0.join("settings");
    let mut panel = PanelController::new(
        directory.clone(),
        Some(catalog.clone()),
        Arc::new(FixtureStore::default()),
    )
    .unwrap();
    wait(&mut panel, |p| p.available());
    assert_eq!(panel.provider_identity().unwrap().id, "local-dictionary");
    panel.set_text("只在确认后发送🙂".into());

    let settings = Settings {
        provider: ProviderChoice::LocalService,
        dictionary_path: Some(catalog),
        endpoint: server.endpoint.clone(),
        model: "本机测试模型".into(),
        network_enabled: true,
        ..Settings::default()
    };
    assert_eq!(
        Settings {
            endpoint: "https://example.com/chat".into(),
            ..settings.clone()
        }
        .validate(),
        Err(cloudleaf_translation_panel::settings::SettingsError::InvalidConfig)
    );
    panel.apply(settings).unwrap();
    wait(&mut panel, |p| p.available());
    assert_eq!(panel.provider_identity().unwrap().id, "local-service");
    assert_eq!(panel.start(), Err(TranslationError::OnlineNotAuthorized));
    assert_eq!(server.requests.load(Ordering::Acquire), 0);

    panel.authorized = true;
    panel.test_connection().unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Completed);
    assert!(panel.result().is_none());
    assert!(!panel.authorized);
    panel.authorized = true;
    panel.start().unwrap();
    wait(&mut panel, |p| p.status == ViewStatus::Completed);
    assert!(!panel.copy_text().unwrap().is_empty());
    assert_eq!(panel.text, "只在确认后发送🙂");
    assert_eq!(server.requests.load(Ordering::Acquire), 2);

    let restored = cloudleaf_translation_panel::settings::SettingsRepository::new(directory)
        .load()
        .unwrap();
    assert_eq!(restored.settings.provider, ProviderChoice::LocalService);
    assert!(!restored.settings.network_enabled);
    panel.begin_close();
    wait(&mut panel, PanelController::close_ready);
}

#[test]
fn online_requires_explicit_authorization_and_late_errors_cannot_replace_new_success() {
    let f = Fixture::new();
    let server = Server::new();
    let (mut p, _) = online(&f, &server);
    p.set_text("old-error".into());
    assert_eq!(p.start(), Err(TranslationError::OnlineNotAuthorized));
    assert_eq!(server.requests.load(Ordering::Acquire), 0);
    p.authorized = true;
    p.start().unwrap();
    assert!(!p.authorized, "单次发送授权在构造请求后消费");
    server.await_request(1);
    p.set_text("new request".into());
    p.authorized = true;
    p.start().unwrap();
    wait(&mut p, |p| p.status == ViewStatus::Completed);
    let id = p.result().unwrap().task_id;
    thread::sleep(Duration::from_millis(400));
    p.tick();
    assert_eq!(p.status, ViewStatus::Completed);
    assert_eq!(p.result().unwrap().task_id, id);
    assert_eq!(p.text, "new request");
    let mut settings = p.settings.clone();
    settings.model = "changed-model".into();
    p.apply(settings).unwrap();
    wait(&mut p, |p| p.status == ViewStatus::Idle);
    assert!(!p.authorized);
    assert!(p.result().is_none());
    assert_eq!(p.start(), Err(TranslationError::OnlineNotAuthorized));
    p.begin_close();
    wait(&mut p, PanelController::close_ready);
}

#[test]
fn round27_api_check_sends_only_a_fixed_probe_and_consumes_explicit_consent() {
    let f = Fixture::new();
    // 回环测试端在请求体包含 timeout 时故意超过截止时间。
    let server = Server::new();
    let (mut p, _) = online(&f, &server);
    p.set_text("timeout remains an unsent private fixture".into());
    assert_eq!(
        p.test_connection(),
        Err(TranslationError::OnlineNotAuthorized)
    );
    assert_eq!(server.requests.load(Ordering::Acquire), 0);
    p.authorized = true;
    p.test_connection().unwrap();
    wait(&mut p, |p| p.status == ViewStatus::Completed);
    assert_eq!(server.requests.load(Ordering::Acquire), 1);
    assert!(p.notice.contains("已收到 API 测试响应"));
    assert!(!p.authorized);
    assert_eq!(p.text, "timeout remains an unsent private fixture");
    assert!(p.result().is_none());
    assert_eq!(p.copy_text(), Err(TranslationError::StaleResult));
    p.begin_close();
    wait(&mut p, PanelController::close_ready);
}

#[test]
fn cancel_late_success_timeout_offline_and_provider_switch_are_real() {
    let f = Fixture::new();
    let server = Server::new();
    let (mut p, _) = online(&f, &server);
    p.set_text("old-success".into());
    p.authorized = true;
    p.start().unwrap();
    server.await_request(1);
    p.cancel();
    thread::sleep(Duration::from_millis(400));
    p.tick();
    assert_eq!(p.status, ViewStatus::Cancelled);
    assert!(p.result().is_none());
    p.set_text("timeout".into());
    p.authorized = true;
    p.start().unwrap();
    server.await_request(2);
    wait(&mut p, |p| p.status == ViewStatus::TimedOut);
    assert!(p.result().is_none());
    let mut s = p.settings.clone();
    s.network_enabled = false;
    p.apply(s).unwrap();
    wait(&mut p, |p| p.status == ViewStatus::ProviderUnavailable);
    assert!(!p.available());
    p.authorized = true;
    assert_eq!(p.start(), Err(TranslationError::ProviderUnavailable));
    assert_eq!(server.requests.load(Ordering::Acquire), 2);
    let mut s = p.settings.clone();
    s.provider = ProviderChoice::OfflineModel;
    p.apply(s).unwrap();
    wait(&mut p, |p| p.status == ViewStatus::ProviderUnavailable);
    assert!(p.notice.contains("未安装"));
    p.set_text("不可用时仍保留原文".into());
    assert_eq!(p.status, ViewStatus::ProviderUnavailable);
    p.set_direction(DirectionChoice::EnglishChinese);
    assert_eq!(p.status, ViewStatus::ProviderUnavailable);
    assert_eq!(p.start(), Err(TranslationError::ProviderUnavailable));
    p.begin_close();
    wait(&mut p, PanelController::close_ready);
}

#[cfg(windows)]
#[test]
fn controller_key_commands_use_real_isolated_windows_credentials() {
    use cloudleaf_translation_panel::platform::WindowsCredentialStore;
    let f = Fixture::new();
    let namespace = format!(
        "Cloudleaf/TranslationPanel.Test.controller-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let store = Arc::new(WindowsCredentialStore::new(&namespace).unwrap());
    let mut p = PanelController::new(f.0.join("s"), None, store.clone()).unwrap();
    wait(&mut p, |p| p.status != ViewStatus::Preparing);
    let settings = Settings {
        endpoint: "https://example.invalid/v1/chat/completions".into(),
        model: "fixture".into(),
        ..Settings::default()
    };
    let reference = settings.credential_reference();
    struct Cleanup(Arc<WindowsCredentialStore>, String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.delete(&self.1);
        }
    }
    let _cleanup = Cleanup(store.clone(), reference.clone());
    p.save_key(
        settings.clone(),
        Secret::new("isolated-controller-fixture".into()).unwrap(),
    )
    .unwrap();
    wait(&mut p, |p| p.notice.contains("密钥已保存"));
    assert_eq!(
        store.read(&reference).unwrap().expose(),
        "isolated-controller-fixture"
    );
    assert!(
        !fs::read_to_string(f.0.join("s/settings.json"))
            .unwrap_or_default()
            .contains("isolated-controller-fixture")
    );
    p.delete_key(settings).unwrap();
    wait(&mut p, |p| p.notice.contains("已删除"));
    assert_eq!(store.read(&reference).unwrap_err(), PlatformError::NotFound);
    p.begin_close();
    wait(&mut p, PanelController::close_ready);
}

#[test]
fn round39_user_settings_pages_toggle_and_preserve_conflicting_generations() {
    let f = Fixture::new();
    let words = f.0.join("user");
    let directory = f.0.join("settings");
    let mut store = cloudleaf_user::Store::open(words.clone()).unwrap();
    let mut dictionary = store.load().unwrap();
    for code in 0x4e00..0x4e00 + 56 {
        let word = format!("云{}", char::from_u32(code).unwrap());
        dictionary.add(&word, "yun jian").unwrap();
    }
    let initial = store.save(&dictionary, 0).unwrap().generation();
    drop(store);

    let mut panel =
        PanelController::new(directory, None, Arc::new(FixtureStore::default())).unwrap();
    let act = |panel: &mut PanelController, action| {
        panel.manage_user_dictionary(words.clone(), action).unwrap();
        wait(panel, |p| !p.user_settings.working);
    };
    act(&mut panel, UserAction::Inspect);
    assert_eq!(panel.user_settings.dictionary.generation, Some(initial));

    let page = panel.user_settings.dictionary.page("Yun'Jian", usize::MAX);
    assert_eq!(
        (page.index, page.pages, page.matches, page.entries.len()),
        (1, 2, 56, 8)
    );
    let selected = page.entries[0].clone();
    assert_eq!(
        panel
            .user_settings
            .dictionary
            .page(&selected.text, 0)
            .entries[0]
            .id,
        selected.id
    );
    assert!(
        panel
            .user_settings
            .dictionary
            .page("没有此词", 0)
            .entries
            .is_empty()
    );

    act(
        &mut panel,
        UserAction::SetEnabled {
            id: selected.id.clone(),
            enabled: false,
        },
    );
    let changed_generation = panel.user_settings.dictionary.generation.unwrap();
    assert_eq!(changed_generation, initial + 1);
    let entry = panel
        .user_settings
        .dictionary
        .page(&selected.text, 0)
        .entries[0];
    assert_eq!(entry.id, selected.id);
    assert!(!entry.enabled);

    act(
        &mut panel,
        UserAction::Add {
            text: selected.text.clone(),
            pinyin: selected.pinyin.clone(),
        },
    );
    assert!(panel.user_settings.notice.contains("相同词语和读音"));
    assert!(!panel.user_settings.needs_refresh);
    assert_eq!(
        panel.user_settings.dictionary.generation,
        Some(changed_generation)
    );

    let bad_file = f.0.join("bad.clu");
    fs::write(&bad_file, b"invalid format").unwrap();
    act(&mut panel, UserAction::Import(bad_file));
    assert!(panel.user_settings.notice.contains("导入文件"));
    assert!(!panel.user_settings.needs_refresh);
    let mut store = cloudleaf_user::Store::open(words.clone()).unwrap();
    let mut disk = store.load().unwrap();
    assert_eq!(disk.generation(), changed_generation);
    assert!(!disk.get(&selected.id).unwrap().enabled);
    disk.set_enabled(&selected.id, true).unwrap();
    let later = store.save(&disk, changed_generation).unwrap().generation();
    drop(store);

    act(&mut panel, UserAction::Remove(selected.id.clone()));
    assert!(panel.user_settings.needs_refresh);
    assert!(panel.user_settings.notice.contains("重新读取"));
    act(&mut panel, UserAction::Inspect);
    assert!(!panel.user_settings.needs_refresh);
    assert_eq!(panel.user_settings.dictionary.generation, Some(later));
    let refreshed = panel
        .user_settings
        .dictionary
        .page(&selected.text, 0)
        .entries[0];
    assert_eq!(refreshed.id, selected.id);
    assert!(refreshed.enabled);
    panel.begin_close();
    wait(&mut panel, PanelController::close_ready);
}
