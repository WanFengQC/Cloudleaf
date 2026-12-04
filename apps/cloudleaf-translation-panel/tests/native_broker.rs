#![cfg(unix)]

use cloudleaf_translation_ipc::{
    CANDIDATE_DEFINITION_VERSION, CandidateDefinitionOutcome, CandidateDefinitionReply,
    CandidateDefinitionRequest, Direction, NATIVE_PANEL_PROTOCOL, NativePanelCommand,
    NativePanelReply, RequestKey, SourceIdentity, read_frame, write_frame,
};
use cloudleaf_translation_panel::settings::{ProviderChoice, Settings, SettingsRepository};
use std::{
    net::TcpListener,
    path::PathBuf,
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
        let reply = loop {
            let reply = replies.recv_timeout(Duration::from_secs(3)).unwrap();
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
fn portable_broker_refuses_online_and_loopback_without_authorization_prompt() {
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
        assert!(reply.snapshot.message.contains("只启用离线"));
    }
    assert_eq!(
        local.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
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
