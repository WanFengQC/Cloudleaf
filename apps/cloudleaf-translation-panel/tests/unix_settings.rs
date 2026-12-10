#![cfg(unix)]

use cloudleaf_settings::InputPreferencesRepository;
use cloudleaf_translation_ipc::{read_frame, write_frame};
use cloudleaf_translation_panel::settings::SettingsRepository;
use cloudleaf_user::Store;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    root: PathBuf,
    config: PathBuf,
    user: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "cloudleaf-unix-settings-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        #[cfg(target_os = "macos")]
        let (config, user) = {
            let config = root.join("Library/Application Support/Cloudleaf");
            let user = config.join("user");
            (config, user)
        };
        #[cfg(not(target_os = "macos"))]
        let (config, user) = (root.join("config/cloudleaf"), root.join("data/cloudleaf"));
        Self { root, config, user }
    }

    fn start(&self) -> Center {
        let mut process = Command::new(env!("CARGO_BIN_EXE_cloudleaf-translation-panel"))
            .arg("--native-settings")
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stream = process.stdout.take().unwrap();
        let (send, replies) = mpsc::sync_channel::<Value>(1);
        let reader = thread::spawn(move || {
            while let Ok(Some(reply)) = read_frame(&mut stream) {
                if send.send(reply).is_err() {
                    break;
                }
            }
        });
        Center {
            process,
            replies,
            reader: Some(reader),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Center {
    process: Child,
    replies: mpsc::Receiver<Value>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Center {
    fn send(&mut self, command: Value) -> Value {
        let input = self.process.stdin.as_mut().unwrap();
        write_frame(input, &json!({"version": 1, "command": command})).unwrap();
        let reply = self.replies.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(reply["version"], 1);
        reply
    }

    fn wait(&mut self, check: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let reply = self.send(json!({"op": "status"}));
            if check(&reply) {
                return reply;
            }
            assert!(Instant::now() < deadline, "设置后台未达到预期：{reply}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn submit(&mut self, action: Value, generation: &Value) {
        let reply = self.send(json!({"op": "user", "generation": generation, "action": action}));
        assert!(reply["fault"].is_null(), "{reply}");
    }

    fn finish(&mut self) {
        self.process.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                assert!(status.success(), "设置后台关闭失败：{status}");
                self.reader.take().unwrap().join().unwrap();
                return;
            }
            assert!(Instant::now() < deadline, "设置后台未在期限内退出");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Center {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn settings_backend_drives_input_configuration_and_rejects_old_translation_revision() {
    let fixture = Fixture::new();
    let mut one = fixture.start();
    let mut two = fixture.start();
    let ready = |reply: &Value| {
        reply["input_serial"].as_u64().unwrap() > 0
            && reply["translation_serial"].as_u64().unwrap() > 0
    };
    let first = one.wait(ready);
    let second = two.wait(ready);
    let revision = first["input"]["revision"].as_u64().unwrap();
    let mut preferences = json!({
        "op": "input", "revision": revision, "scheme": "xiaohe", "fuzzy_pairs": ["zh_z"],
        "correction": false, "mixed_input": true, "page_size": 7, "max_candidates": 59,
        "punctuation": "ascii", "candidate_annotations": false, "candidate_definitions": true,
        "candidate_shortcut": "j", "selection_shortcut": ""
    });
    assert!(one.send(preferences.clone())["fault"].is_null());
    let invalid = one.wait(|reply| {
        reply["input_working"] == false
            && reply["input_notice"]
                .as_str()
                .is_some_and(|notice| notice.contains("输入设置无效"))
    });
    assert_eq!(invalid["input"]["revision"], revision);
    preferences["max_candidates"] = json!(49);
    let reply = one.send(preferences);
    assert!(reply["fault"].is_null());
    one.wait(|reply| reply["input"]["revision"] == revision + 1);
    let stored = InputPreferencesRepository::new(fixture.config.clone())
        .load()
        .unwrap()
        .settings;
    assert_eq!(stored.page_size, 7);
    assert_eq!(stored.max_candidates, 49);
    assert_eq!(stored.translation_shortcuts.candidate, Some('J'));
    assert!(stored.mixed_input);
    assert!(!stored.candidate_annotations);
    assert_eq!(serde_json::to_value(stored).unwrap()["scheme"], "xiaohe");

    let profile = |revision: &Value, model: &str| {
        json!({
            "op": "translation", "revision": revision, "provider": "online",
            "direction": "auto_english", "endpoint": "https://example.invalid/translation",
            "model": model, "connect_timeout_secs": 4, "total_timeout_secs": 12,
            "cache_enabled": true, "network_enabled": true, "allow_loopback_http": false,
            "offline_catalog": null, "offline_glossary": null
        })
    };
    let old = &first["translation"]["revision"];
    assert_eq!(old, &second["translation"]["revision"]);
    assert!(one.send(profile(old, "authoritative"))["fault"].is_null());
    one.wait(|reply| reply["translation"]["model"] == "authoritative");
    two.send(profile(old, "stale"));
    let rejected = two.wait(|reply| {
        reply["translation_notice"]
            .as_str()
            .unwrap()
            .contains("其他窗口")
    });
    assert_ne!(rejected["translation"]["model"], "stale");
    let persisted = SettingsRepository::new(fixture.config.clone())
        .load()
        .unwrap()
        .settings;
    assert_eq!(persisted.model, "authoritative");
    assert!(
        two.send(json!({"op": "probe", "revision": old, "confirmed": false}))["fault"].is_string()
    );
    one.finish();
    two.finish();
    let mut reopened = fixture.start();
    let applied = reopened.wait(ready);
    assert_eq!(applied["translation"]["model"], "authoritative");
    assert_eq!(applied["translation"]["network_enabled"], true);
    reopened.finish();
}

fn seed_words(directory: &Path) {
    let mut store = Store::open(directory.to_owned()).unwrap();
    let mut dictionary = store.load().unwrap();
    for code in 0x4e00..0x4e00 + 50 {
        dictionary
            .add(&format!("云{}", char::from_u32(code).unwrap()), "yun jian")
            .unwrap();
    }
    store.save(&dictionary, 0).unwrap();
}

#[test]
fn settings_backend_manages_real_user_generations_and_preserves_conflicts() {
    let fixture = Fixture::new();
    seed_words(&fixture.user);
    let mut one = fixture.start();
    let initial = one.wait(|reply| reply["user"]["generation"] == 1);
    let lock = Store::open(fixture.user.clone()).unwrap();
    let mut two = fixture.start();
    let blocked = two.wait(|reply| reply["user"]["notice"] == "另一实例正在管理用户词库");
    assert!(blocked["user"]["generation"].is_null());
    drop(lock);
    let refresh = two.send(json!({"op": "refresh"}));
    assert!(refresh["fault"].is_null(), "{refresh}");
    two.wait(|reply| reply["user"]["generation"] == 1);
    let page = one.send(json!({"op": "query", "text": "Yun'Jian", "page": 1}));
    assert_eq!(page["user"]["matches"], 50);
    assert_eq!(page["user"]["pages"], 2);
    assert_eq!(page["user"]["entries"].as_array().unwrap().len(), 2);
    one.send(json!({"op": "query", "text": "云笺", "page": 0}));
    one.submit(
        json!({"op": "add", "text": "云笺", "pinyin": "yun jian"}),
        &initial["user"]["generation"],
    );
    let added = one.wait(|reply| reply["user"]["generation"] == 2);
    let id = &added["user"]["entries"][0]["id"];
    assert_eq!(added["user"]["entries"][0]["text"], "云笺");

    two.submit(
        json!({"op": "add", "text": "云端", "pinyin": "yun duan"}),
        &initial["user"]["generation"],
    );
    two.wait(|reply| reply["user"]["needs_refresh"] == true);
    assert_eq!(one.send(json!({"op": "status"}))["user"]["generation"], 2);
    one.submit(
        json!({"op": "update", "id": id, "text": "云端", "pinyin": "yun duan"}),
        &json!(2),
    );
    one.wait(|reply| reply["user"]["generation"] == 3);
    one.submit(
        json!({"op": "enabled", "id": id, "enabled": false}),
        &json!(3),
    );
    one.wait(|reply| reply["user"]["generation"] == 4);
    let updated = one.send(json!({"op": "query", "text": "yun duan", "page": 0}));
    assert_eq!(updated["user"]["entries"][0]["id"], *id);
    assert_eq!(updated["user"]["entries"][0]["enabled"], false);
    let denied = one.send(json!({"op": "user", "generation": 4,
        "action": {"op": "remove", "id": id, "confirmed": false}}));
    assert!(denied["fault"].is_string());

    let path = fixture.root.join("dictionary.clu");
    one.submit(json!({"op": "export", "path": path}), &json!(4));
    one.wait(|reply| !reply["user"]["working"].as_bool().unwrap() && path.is_file());
    one.submit(
        json!({"op": "remove", "id": id, "confirmed": true}),
        &json!(4),
    );
    one.wait(|reply| reply["user"]["generation"] == 5);
    one.submit(json!({"op": "import", "path": path}), &json!(5));
    one.wait(|reply| reply["user"]["generation"] == 6);
    let imported = one.send(json!({"op": "query", "text": "云端", "page": 0}));
    assert_eq!(imported["user"]["entries"][0]["text"], "云端");

    let broken = fixture.root.join("broken.tsv");
    fs::write(&broken, b"invalid format").unwrap();
    one.submit(json!({"op": "import", "path": broken}), &json!(6));
    one.wait(|reply| {
        reply["user"]["notice"]
            .as_str()
            .unwrap()
            .contains("导入文件")
    });
    one.submit(json!({"op": "learning", "enabled": true}), &json!(6));
    let learning = one.wait(|reply| reply["user"]["generation"] == 7);
    assert_eq!(learning["user"]["learning"], true);
    one.submit(
        json!({"op": "clear_learning", "confirmed": true}),
        &json!(7),
    );
    one.wait(|reply| reply["user"]["generation"] == 8);
    // 清除学习会有意销毁旧代次。再保存一次用户编辑，建立可恢复的前一代。
    one.submit(
        json!({"op": "add", "text": "测试", "pinyin": "ce shi"}),
        &json!(8),
    );
    one.wait(|reply| reply["user"]["generation"] == 9);
    one.finish();
    two.finish();

    fs::write(
        fixture.user.join("generation-00000000000000000009.clu"),
        b"damaged",
    )
    .unwrap();
    let mut recovery = fixture.start();
    let review = recovery.wait(|reply| reply["user"]["recovery_required"] == true);
    assert!(
        review["user"]["backups"]
            .as_array()
            .unwrap()
            .contains(&json!(8))
    );
    recovery.submit(
        json!({"op": "restore", "backup": 8, "confirmed": true}),
        &review["user"]["generation"],
    );
    recovery.wait(|reply| reply["user"]["generation"] == 10);
    recovery.finish();
}
