//! 使用现有面板控制器执行生产原生宿主的单任务。此入口仅在私有继承管道上运行。
use crate::{
    controller::{PanelController, ViewStatus},
    platform::PlatformCredentialStore,
    settings::{DirectionChoice, ProviderChoice, SettingsRepository},
};
use cloudleaf_translation::{TranslationContext, TranslationKind, endpoint_origin};
use cloudleaf_translation_ipc::{
    Direction, NATIVE_PANEL_PROTOCOL, NativePanelCommand, NativePanelConsent, NativePanelReply,
    NativePanelResult, NativePanelSnapshot, RequestKey, read_frame, validate_native_begin,
    write_frame,
};
use std::{
    io,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

pub fn run() -> i32 {
    let (send, commands) = mpsc::sync_channel(2);
    let reader = thread::Builder::new()
        .name("cloudleaf-native-broker-commands".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            while let Ok(Some(command)) = read_frame::<NativePanelCommand>(&mut input) {
                if send.try_send(command).is_err() {
                    break;
                }
            }
        });
    if reader.is_err() {
        return 2;
    }
    let Ok(NativePanelCommand::Start {
        protocol,
        request,
        directory,
        direction,
        original,
    }) = commands.recv_timeout(Duration::from_secs(5))
    else {
        return 2;
    };
    if !directory.is_absolute() || validate_native_begin(protocol, request, &original).is_err() {
        return 2;
    }
    let repository = SettingsRepository::new(directory.clone());
    let mut output = io::stdout().lock();
    #[cfg(unix)]
    let initial = match repository.load_native_primary() {
        Ok(settings) if settings.provider == ProviderChoice::OfflineModel => settings,
        Ok(settings) if settings.provider.uses_network() && settings.network_enabled => settings,
        Ok(settings) if settings.provider.uses_network() => {
            return refuse_unix(&mut output, request, "网络翻译尚未启用，原文未发送");
        }
        Ok(_) => {
            return refuse_unix(
                &mut output,
                request,
                "词典提供者不支持整句，可用候选释义或配置离线模型",
            );
        }
        Err(_) => {
            return refuse_unix(&mut output, request, "翻译主配置缺失或无效，未启动提供者");
        }
    };
    let Ok(exe) = std::env::current_exe() else {
        return 2;
    };
    let store = Arc::new(PlatformCredentialStore::default());
    #[cfg(not(unix))]
    let panel = PanelController::for_native_host(directory, store, exe);
    #[cfg(unix)]
    let panel = PanelController::for_configured_native_host(directory, store, exe, initial);
    let Ok(mut panel) = panel else {
        return 2;
    };
    let mut next_config = Instant::now();
    let mut started = false;
    let mut allow = false;
    let mut confirmation = None;
    let mut last = NativePanelSnapshot::default();
    let context = TranslationContext {
        session: request.source.session,
        epoch: request.source.epoch,
        input_revision: request.source.input_revision,
    };
    let choice = match direction {
        Direction::ZhEn => DirectionChoice::ChineseEnglish,
        Direction::EnZh => DirectionChoice::EnglishChinese,
    };
    loop {
        let mut check_config = false;
        match commands.try_recv() {
            Ok(NativePanelCommand::Authorize {
                protocol,
                request: supplied,
                config_revision,
            }) if protocol == NATIVE_PANEL_PROTOCOL && supplied == request => {
                if !started
                    && last
                        .consent
                        .as_ref()
                        .is_some_and(|c| c.config_revision == config_revision)
                {
                    allow = true;
                    check_config = true;
                }
            }
            Ok(NativePanelCommand::CheckWrite {
                protocol,
                request: supplied,
                confirmation: number,
                task_id,
                version,
                config_revision,
            }) if protocol == NATIVE_PANEL_PROTOCOL
                && supplied == request
                && number > confirmation.unwrap_or(0)
                && last.ready.as_ref().is_some_and(|result| {
                    (result.task_id, result.version, result.config_revision)
                        == (task_id, version, config_revision)
                }) =>
            {
                confirmation = Some(number);
                check_config = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            _ => break,
        }
        panel.tick();
        let mut snapshot = NativePanelSnapshot {
            message: panel.error.clone().unwrap_or_else(|| panel.notice.clone()),
            ..Default::default()
        };
        if panel.available()
            && panel.supports_kind(TranslationKind::Sentence)
            && (check_config || Instant::now() >= next_config)
        {
            next_config = Instant::now() + Duration::from_millis(250);
            #[cfg(unix)]
            let unchanged = repository
                .load_native_primary()
                .is_ok_and(|current| current == panel.settings);
            #[cfg(not(unix))]
            let unchanged = repository.load_primary().is_ok_and(|current| {
                let mut active = panel.settings.clone();
                active.network_enabled = false;
                current == active
            });
            if !unchanged {
                let _ = publish(
                    &mut output,
                    request,
                    NativePanelSnapshot {
                        terminal: true,
                        message: "翻译配置已变更，请重新发起翻译".into(),
                        ..Default::default()
                    },
                );
                break;
            }
        }
        if !started && panel.status != ViewStatus::Preparing {
            if !panel.available() || !panel.supports_kind(TranslationKind::Sentence) {
                snapshot.terminal = true;
                if panel.error.is_none() {
                    snapshot.message =
                        "所选提供者无法翻译整句，请在设置中心选择可用的句子提供者".into();
                }
            } else {
                let network = panel.settings.provider.uses_network();
                if !network || allow {
                    panel.set_text(original.clone());
                    panel.set_direction(choice);
                    panel.set_kind(TranslationKind::Sentence);
                    panel.authorized = network;
                    started = true;
                    if let Err(error) = panel.start_native(context) {
                        panel.record_error(error);
                        snapshot.message = panel.error.clone().unwrap_or_default();
                        snapshot.terminal = true;
                    }
                } else {
                    let Ok(origin) = endpoint_origin(&panel.settings.endpoint) else {
                        return 2;
                    };
                    snapshot.consent = Some(NativePanelConsent {
                        origin,
                        config_revision: panel.settings.revision,
                        requires_key: panel.settings.provider == ProviderChoice::Online,
                    });
                    snapshot.message = "等待本次发送授权；原文尚未发送".into();
                }
            }
        } else if started {
            snapshot.ready = panel
                .result()
                .filter(|result| result.context == context)
                .map(|result| NativePanelResult {
                    task_id: result.task_id.0,
                    version: result.result_version,
                    request,
                    direction,
                    provider: result.provider.id.clone(),
                    provider_version: result.provider.version.clone(),
                    config_revision: panel.settings.revision,
                    text: result.output.translated_text.clone(),
                });
            snapshot.confirmation = confirmation.filter(|_| snapshot.ready.is_some());
            snapshot.needs_review = panel
                .integrity_report()
                .is_some_and(|report| report.requires_acknowledgement());
            snapshot.terminal = !matches!(
                panel.status,
                ViewStatus::Queued | ViewStatus::Running | ViewStatus::Preparing
            );
            if !snapshot.terminal {
                snapshot.message = "正在翻译，可继续输入或取消".into();
            } else if snapshot.ready.is_some() {
                snapshot.message = if snapshot.needs_review {
                    "请核对关键内容，再确认写入".into()
                } else {
                    "译文已就绪，可明确确认写入".into()
                };
            }
        }
        if panel.status != ViewStatus::Preparing {
            let label = match panel.settings.provider {
                ProviderChoice::Dictionary => "本地词典",
                ProviderChoice::Online => "已配置的在线服务",
                ProviderChoice::OfflineModel => "本地离线模型",
                ProviderChoice::LocalService => "本机回环服务",
            };
            snapshot.message = format!("提供者：{label}\n{}", snapshot.message);
        }
        if snapshot != last {
            if !publish(&mut output, request, snapshot.clone()) {
                break;
            }
            last = snapshot;
        }
        if last.terminal && last.ready.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panel.begin_close();
    while !panel.close_ready() {
        panel.tick();
        #[cfg(unix)]
        if panel.close_deadline_reached() {
            return 2;
        }
        thread::sleep(Duration::from_millis(25));
    }
    0
}

#[cfg(unix)]
fn refuse_unix(output: &mut impl io::Write, request: RequestKey, message: &str) -> i32 {
    if publish(
        output,
        request,
        NativePanelSnapshot {
            terminal: true,
            message: message.into(),
            ..Default::default()
        },
    ) {
        0
    } else {
        2
    }
}

fn publish(out: &mut impl io::Write, request: RequestKey, snapshot: NativePanelSnapshot) -> bool {
    write_frame(
        out,
        &NativePanelReply {
            protocol: NATIVE_PANEL_PROTOCOL,
            request,
            snapshot,
        },
    )
    .is_ok()
}
