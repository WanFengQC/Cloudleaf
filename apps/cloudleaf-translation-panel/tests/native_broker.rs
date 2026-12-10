#![cfg(unix)]

use cloudleaf_translation_ipc::{
    CANDIDATE_DEFINITION_VERSION, CandidateDefinitionOutcome, CandidateDefinitionReply,
    CandidateDefinitionRequest, Direction, NATIVE_PANEL_PROTOCOL, NativePanelCommand,
    NativePanelReply, RequestKey, SourceIdentity, read_frame, write_frame,
};
use cloudleaf_translation_panel::settings::{ProviderChoice, Settings, SettingsRepository};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const BINARY: &str = env!("CARGO_BIN_EXE_cloudleaf-translation-panel");
const REQUEST: RequestKey = RequestKey {
    request_id: 3,
    generation: 5,
    source: SourceIdentity {
        session: 7,
        epoch: 11,
        input_revision: 13,
    },
};

struct Directory(PathBuf);
type Replay<T> = (Process, mpsc::Receiver<T>, thread::JoinHandle<()>);

impl Directory {
    fn create() -> Self {
        static CREATED: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "cloudleaf-native-broker-test-{}-{}",
            std::process::id(),
            CREATED.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn terminal(&self, direction: Direction) -> NativePanelReply {
        let (mut child, replies, reader) = self.start(direction);
        let reply = loop {
            let reply = replies.recv_timeout(Duration::from_secs(5)).unwrap();
            reply.check(REQUEST, direction).unwrap();
            assert!(reply.snapshot.consent.is_none());
            assert!(reply.snapshot.ready.is_none());
            if reply.snapshot.terminal {
                break reply;
            }
        };
        child.finish();
        reader.join().unwrap();
        reply
    }

    fn start(&self, direction: Direction) -> Replay<NativePanelReply> {
        let mut child = Process::start("--native-broker", None);
        write_frame(
            child.0.stdin.as_mut().unwrap(),
            &NativePanelCommand::Start {
                protocol: NATIVE_PANEL_PROTOCOL,
                request: REQUEST,
                directory: self.0.clone(),
                direction,
                original: "请勿发送原文。".into(),
            },
        )
        .unwrap();
        let mut output = child.0.stdout.take().unwrap();
        let (sender, replies) = mpsc::channel();
        let reader = thread::spawn(move || {
            while let Ok(Some(reply)) = read_frame::<NativePanelReply>(&mut output) {
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        (child, replies, reader)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Process(Child);

impl Process {
    fn start(action: &str, directory: Option<&Directory>) -> Self {
        let mut process = Command::new(BINARY);
        process
            .arg(action)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(directory) = directory {
            process.arg(&directory.0);
        }
        Self(process.spawn().unwrap())
    }

    fn finish(&mut self) {
        drop(self.0.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("原生后台未在预期时间内退出");
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn portable_broker_refuses_online_and_loopback_with_network_switch_off() {
    let directory = Directory::create();
    let repository = SettingsRepository::new(directory.0.clone());
    let local = TcpListener::bind("127.0.0.1:0").unwrap();
    local.set_nonblocking(true).unwrap();
    let loopback = format!("http://{}/v1", local.local_addr().unwrap());
    for (provider, endpoint, allow_loopback_http) in [
        (ProviderChoice::Online, "https://example.test/v1", false),
        (ProviderChoice::LocalService, loopback.as_str(), true),
    ] {
        repository
            .save(&Settings {
                provider,
                endpoint: endpoint.into(),
                model: "disabled-platform-provider".into(),
                allow_loopback_http,
                ..Settings::default()
            })
            .unwrap();
        let reply = directory.terminal(Direction::ZhEn);
        assert!(reply.snapshot.message.contains("网络翻译尚未启用"));
    }
    assert_eq!(
        local.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn reply_when(
    replies: &mpsc::Receiver<NativePanelReply>,
    predicate: impl Fn(&NativePanelReply) -> bool,
) -> NativePanelReply {
    let limit = Instant::now() + Duration::from_secs(6);
    loop {
        let reply = replies
            .recv_timeout(limit.saturating_duration_since(Instant::now()))
            .unwrap();
        reply.check(REQUEST, Direction::ZhEn).unwrap();
        if predicate(&reply) {
            return reply;
        }
    }
}

fn authorize(process: &mut Process, revision: u64) {
    write_frame(
        process.0.stdin.as_mut().unwrap(),
        &NativePanelCommand::Authorize {
            protocol: NATIVE_PANEL_PROTOCOL,
            request: REQUEST,
            config_revision: revision,
        },
    )
    .unwrap();
}

fn no_connections(listener: &TcpListener) {
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn accept_request(listener: &TcpListener, path: &str, key: Option<&str>) -> TcpStream {
    let limit = Instant::now() + Duration::from_secs(6);
    let (mut stream, _) = loop {
        match listener.accept() {
            Ok(connection) => break connection,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < limit => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("未收到授权后的本机请求：{e}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut request = BufReader::new(&mut stream);
    let mut line = String::new();
    request.read_line(&mut line).unwrap();
    assert!(line.starts_with(&format!("POST {path} ")));
    let mut size = None;
    let mut authenticated = false;
    loop {
        line.clear();
        assert_ne!(request.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        if name.eq_ignore_ascii_case("authorization") {
            assert!(
                key.is_some_and(|expected| value.trim().strip_prefix("Bearer ") == Some(expected))
            );
            authenticated = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            size = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    assert_eq!(authenticated, key.is_some());
    let mut body = vec![0; size.unwrap()];
    request.read_exact(&mut body).unwrap();
    assert!(String::from_utf8(body).unwrap().contains("请勿发送原文。"));
    stream
}

fn translated_response(stream: &mut TcpStream) {
    let body = br#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"Please retain the original."}}]}"#;
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    stream.write_all(body).unwrap();
}

#[test]
fn loopback_authorization_is_once_per_task_and_rechecks_configuration_before_send() {
    let directory = Directory::create();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let settings = Settings {
        provider: ProviderChoice::LocalService,
        endpoint: format!("{origin}/private-service/chat/completions"),
        model: "fixture".into(),
        allow_loopback_http: true,
        network_enabled: true,
        ..Settings::default()
    };
    let repository = SettingsRepository::new(directory.0.clone());
    repository.save(&settings).unwrap();

    let (mut denied, replies, read) = directory.start(Direction::ZhEn);
    let prompt = reply_when(&replies, |r| r.snapshot.consent.is_some())
        .snapshot
        .consent
        .unwrap();
    assert_eq!(prompt.origin, origin);
    assert!(!prompt.requires_key);
    authorize(&mut denied, prompt.config_revision + 1);
    denied.finish();
    read.join().unwrap();
    no_connections(&listener);

    let (mut old, replies, read) = directory.start(Direction::ZhEn);
    let prompt = reply_when(&replies, |r| r.snapshot.consent.is_some())
        .snapshot
        .consent
        .unwrap();
    let revised = Settings {
        revision: settings.revision + 1,
        endpoint: format!("{origin}/other"),
        ..settings
    };
    repository.save(&revised).unwrap();
    authorize(&mut old, prompt.config_revision);
    let failure = reply_when(&replies, |r| r.snapshot.terminal);
    assert!(failure.snapshot.message.contains("配置已变更"));
    old.finish();
    read.join().unwrap();
    no_connections(&listener);

    let (mut allowed, replies, read) = directory.start(Direction::ZhEn);
    let prompt = reply_when(&replies, |r| r.snapshot.consent.is_some())
        .snapshot
        .consent
        .unwrap();
    no_connections(&listener);
    authorize(&mut allowed, prompt.config_revision);
    let mut stream = accept_request(&listener, "/other", None);
    authorize(&mut allowed, prompt.config_revision);
    translated_response(&mut stream);
    let result = reply_when(&replies, |r| r.snapshot.terminal);
    assert_eq!(
        result.snapshot.ready.unwrap().text,
        "Please retain the original."
    );
    allowed.finish();
    read.join().unwrap();
    no_connections(&listener);
}

fn start_settings(home: &Path) -> Replay<Value> {
    let mut child = Command::new(BINARY)
        .arg("--native-settings")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = child.stdout.take().unwrap();
    let (sender, replies) = mpsc::channel();
    let reader = thread::spawn(move || {
        while let Ok(Some(reply)) = read_frame::<Value>(&mut output) {
            if sender.send(reply).is_err() {
                break;
            }
        }
    });
    (Process(child), replies, reader)
}

const FIXTURE_KEY: &str = "cloudleaf-round42-isolated-fixture-key";

fn settings_request(
    process: &mut Process,
    replies: &mpsc::Receiver<Value>,
    command: Value,
    secret: Option<&str>,
) -> Value {
    let input = process.0.stdin.as_mut().unwrap();
    write_frame(&mut *input, &json!({ "version": 1, "command": command })).unwrap();
    if let Some(secret) = secret {
        input
            .write_all(&(secret.len() as u32).to_be_bytes())
            .unwrap();
        input.write_all(secret.as_bytes()).unwrap();
        input.flush().unwrap();
    }
    let reply = replies.recv_timeout(Duration::from_secs(6)).unwrap();
    assert_eq!(reply["version"], 1);
    assert!(!reply.to_string().contains(FIXTURE_KEY));
    reply
}

#[track_caller]
fn settings_until(
    process: &mut Process,
    replies: &mpsc::Receiver<Value>,
    predicate: impl Fn(&Value) -> bool,
) {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let reply = settings_request(process, replies, json!({"op": "status"}), None);
        assert!(reply["fault"].is_null());
        if predicate(&reply) {
            return;
        }
        assert!(
            Instant::now() < end,
            "设置后台尚未完成指定操作，凭据状态 {}，提供者 {}，修订 {}，通知 {}",
            reply["credential"],
            reply["translation"]["provider"],
            reply["translation"]["revision"],
            reply["translation_notice"],
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[track_caller]
fn confirm_credential_status(
    process: &mut Process,
    replies: &mpsc::Receiver<Value>,
    revision: u64,
    expected: &str,
) {
    let answer = settings_request(
        process,
        replies,
        json!({
            "op": "key", "revision": revision, "action": "status",
        }),
        None,
    );
    assert!(answer["fault"].is_null());
    settings_until(process, replies, |reply| reply["credential"] == expected);
}

#[test]
fn settings_saved_key_is_used_by_native_broker() {
    #[cfg(target_os = "macos")]
    let home = {
        if std::env::var("CLOUDLEAF_R42_KEYCHAIN_ISOLATED").as_deref() != Ok("1")
            || std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        {
            return;
        }
        const FIXTURE_HOME: &str = "CLOUDLEAF_R42_KEYCHAIN_TEST_HOME";
        if let Some(sandbox) = std::env::var_os(FIXTURE_HOME) {
            let path = PathBuf::from(sandbox);
            assert_eq!(std::env::var_os("HOME").as_deref(), Some(path.as_os_str()));
            assert!(path.is_dir() && path.is_absolute());
            Directory(path)
        } else {
            let isolated = Directory::create();
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "settings_saved_key_is_used_by_native_broker",
                    "--nocapture",
                ])
                .env("HOME", &isolated.0)
                .env(FIXTURE_HOME, &isolated.0)
                .status()
                .unwrap();
            assert!(status.success(), "隔离 HOME 下的钥匙串回放失败");
            return;
        }
    };
    #[cfg(target_os = "macos")]
    let _chain = private_keychain::TemporaryDefault::create(&home.0);
    #[cfg(not(target_os = "macos"))]
    let home = Directory::create();
    #[cfg(target_os = "linux")]
    if std::env::var("CLOUDLEAF_R42_KEYRING_SCENARIO").as_deref() != Ok("unlocked") {
        return;
    }

    #[cfg(target_os = "macos")]
    let directory = home.0.join("Library/Application Support/Cloudleaf");
    #[cfg(not(target_os = "macos"))]
    let directory = home.0.join("cloudleaf");
    let directory = Directory(directory);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut settings = Settings {
        provider: ProviderChoice::Online,
        endpoint: format!("{origin}/approved-path"),
        model: "fixture".into(),
        allow_loopback_http: true,
        network_enabled: true,
        ..Settings::default()
    };
    let repository = SettingsRepository::new(directory.0.clone());
    repository.save(&settings).unwrap();

    let (mut ui, ui_replies, ui_reader) = start_settings(&home.0);
    settings_until(&mut ui, &ui_replies, |reply| {
        reply["translation"]["provider"] == "online"
            && reply["translation"]["revision"] == settings.revision
    });
    confirm_credential_status(&mut ui, &ui_replies, settings.revision, "missing");
    let action = |op, revision| json!({"op": "key", "revision": revision, "action": op});
    let answer = settings_request(
        &mut ui,
        &ui_replies,
        action("save", settings.revision),
        Some(FIXTURE_KEY),
    );
    assert!(answer["fault"].is_null());
    settings_until(&mut ui, &ui_replies, |reply| {
        reply["translation_notice"]
            .as_str()
            .is_some_and(|notice| notice.contains("密钥已保存"))
    });
    confirm_credential_status(&mut ui, &ui_replies, settings.revision, "saved");

    let (mut broker, replies, read) = directory.start(Direction::ZhEn);
    let prompt = reply_when(&replies, |reply| reply.snapshot.consent.is_some())
        .snapshot
        .consent
        .unwrap();
    assert_eq!(prompt.origin, origin);
    assert!(prompt.requires_key);
    no_connections(&listener);
    authorize(&mut broker, prompt.config_revision);
    let mut stream = accept_request(&listener, "/approved-path", Some(FIXTURE_KEY));
    translated_response(&mut stream);
    let reply = reply_when(&replies, |reply| reply.snapshot.terminal);
    assert_eq!(
        reply.snapshot.ready.unwrap().text,
        "Please retain the original."
    );
    broker.finish();
    read.join().unwrap();
    no_connections(&listener);

    settings.endpoint = format!("{origin}/other-path");
    settings.revision += 1;
    repository.save(&settings).unwrap();
    assert_broker_has_no_key(&directory, &listener);
    settings.endpoint = format!("{origin}/approved-path");
    settings.revision += 1;
    repository.save(&settings).unwrap();
    ui.finish();
    ui_reader.join().unwrap();
    let (mut ui, ui_replies, ui_reader) = start_settings(&home.0);
    settings_until(&mut ui, &ui_replies, |reply| {
        reply["translation"]["revision"] == settings.revision
    });
    confirm_credential_status(&mut ui, &ui_replies, settings.revision, "saved");
    let answer = settings_request(
        &mut ui,
        &ui_replies,
        action("delete", settings.revision),
        None,
    );
    assert!(answer["fault"].is_null());
    settings_until(&mut ui, &ui_replies, |reply| {
        reply["translation_notice"]
            .as_str()
            .is_some_and(|notice| notice.contains("已删除该端点的密钥"))
    });
    confirm_credential_status(&mut ui, &ui_replies, settings.revision, "missing");
    assert_broker_has_no_key(&directory, &listener);
    ui.finish();
    ui_reader.join().unwrap();

    for file in ["settings.json", "settings.json.bak"] {
        let bytes = std::fs::read(directory.0.join(file)).unwrap();
        assert!(
            !bytes
                .windows(FIXTURE_KEY.len())
                .any(|fragment| fragment == FIXTURE_KEY.as_bytes())
        );
    }
    println!("已验证独立系统凭据、两入口一致性、端点隔离、单次回环发送和删除后拒绝");
}

fn assert_broker_has_no_key(directory: &Directory, listener: &TcpListener) {
    let (mut broker, replies, reader) = directory.start(Direction::ZhEn);
    let prompt = reply_when(&replies, |reply| reply.snapshot.consent.is_some())
        .snapshot
        .consent
        .unwrap();
    assert!(prompt.requires_key);
    authorize(&mut broker, prompt.config_revision);
    let reply = reply_when(&replies, |reply| reply.snapshot.terminal);
    assert!(reply.snapshot.ready.is_none());
    assert!(reply.snapshot.message.contains("尚未保存"));
    broker.finish();
    reader.join().unwrap();
    no_connections(listener);
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod private_keychain {
    use core_foundation_sys::base::{CFRelease, OSStatus};
    use security_framework_sys::{
        base::{SecKeychainRef, errSecSuccess},
        keychain::{SecKeychainCopyDomainDefault, SecKeychainCreate, SecPreferencesDomain},
    };
    use std::{ffi::CString, os::unix::ffi::OsStrExt, path::Path, ptr};

    const NO_DEFAULT_KEYCHAIN: OSStatus = -25307;

    unsafe extern "C" {
        fn SecKeychainSetDomainDefault(
            domain: SecPreferencesDomain,
            chain: SecKeychainRef,
        ) -> OSStatus;
        fn SecKeychainSetUserInteractionAllowed(value: u8) -> OSStatus;
        fn SecKeychainDelete(chain: SecKeychainRef) -> OSStatus;
    }

    pub(super) struct TemporaryDefault {
        former: SecKeychainRef,
        owned: SecKeychainRef,
        switched: bool,
    }

    impl TemporaryDefault {
        pub(super) fn create(directory: &Path) -> Self {
            let path =
                CString::new(directory.join("private.keychain").as_os_str().as_bytes()).unwrap();
            let password = b"Round 42 disposable runner";
            let mut fixture = Self {
                former: ptr::null_mut(),
                owned: ptr::null_mut(),
                switched: false,
            };
            assert_eq!(
                unsafe { SecKeychainSetUserInteractionAllowed(0) },
                errSecSuccess
            );
            let previous = unsafe {
                SecKeychainCopyDomainDefault(SecPreferencesDomain::User, &mut fixture.former)
            };
            assert!(
                previous == errSecSuccess || previous == NO_DEFAULT_KEYCHAIN,
                "无法记录临时运行器先前的默认钥匙串：{previous}"
            );
            assert_eq!(
                unsafe {
                    SecKeychainCreate(
                        path.as_ptr(),
                        password.len() as u32,
                        password.as_ptr().cast(),
                        0,
                        ptr::null_mut(),
                        &mut fixture.owned,
                    )
                },
                errSecSuccess,
                "无法创建隔离钥匙串"
            );
            assert_eq!(
                unsafe { SecKeychainSetDomainDefault(SecPreferencesDomain::User, fixture.owned) },
                errSecSuccess,
                "无法使用隔离钥匙串"
            );
            fixture.switched = true;
            fixture
        }
    }

    impl Drop for TemporaryDefault {
        fn drop(&mut self) {
            let (restored, deleted) = unsafe {
                let restored = if self.switched {
                    SecKeychainSetDomainDefault(SecPreferencesDomain::User, self.former)
                } else {
                    errSecSuccess
                };
                let deleted = if !self.owned.is_null() {
                    let code = SecKeychainDelete(self.owned);
                    CFRelease(self.owned.cast());
                    code
                } else {
                    errSecSuccess
                };
                if !self.former.is_null() {
                    CFRelease(self.former.cast());
                }
                (restored, deleted)
            };
            if !std::thread::panicking() {
                assert_eq!(
                    (restored, deleted),
                    (errSecSuccess, errSecSuccess),
                    "无法完整恢复运行器钥匙串状态"
                );
            }
        }
    }
}

#[test]
fn portable_broker_distinguishes_missing_model_and_invalid_primary_with_valid_backup() {
    let directory = Directory::create();
    let repository = SettingsRepository::new(directory.0.clone());
    let settings = Settings {
        provider: ProviderChoice::OfflineModel,
        ..Settings::default()
    };
    repository.save(&settings).unwrap();
    let reply = directory.terminal(Direction::EnZh);
    assert!(reply.snapshot.message.contains("NotInstalled"));
    repository.save(&settings).unwrap();
    assert!(directory.0.join("settings.json.bak").is_file());
    std::fs::write(directory.0.join("settings.json"), b"{ invalid").unwrap();
    let reply = directory.terminal(Direction::EnZh);
    assert!(reply.snapshot.message.contains("主配置缺失或无效"));
}

#[test]
fn portable_definition_uses_same_request_id_and_reports_disabled_by_default() {
    let directory = Directory::create();
    for (command, word) in [
        ("--native-definition", "汉字"),
        ("--native-english-definition", "Chinese character"),
    ] {
        let mut child = Process::start(command, Some(&directory));
        write_frame(
            child.0.stdin.as_mut().unwrap(),
            &CandidateDefinitionRequest {
                version: CANDIDATE_DEFINITION_VERSION,
                id: 9,
                headword: word.into(),
            },
        )
        .unwrap();
        child.finish();
        let reply = read_frame::<CandidateDefinitionReply>(child.0.stdout.take().unwrap())
            .unwrap()
            .unwrap();
        assert!(reply.matches_request(9));
        assert!(matches!(
            reply.outcome,
            CandidateDefinitionOutcome::Disabled
        ));
    }
}
