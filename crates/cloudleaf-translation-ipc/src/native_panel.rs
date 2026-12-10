//! 原生文本宿主与翻译面板 Broker 的独立私有管道协议。
use crate::{Direction, IpcError, MAX_INPUT_BYTES, MAX_OUTPUT_BYTES, RequestKey, validate_text};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const NATIVE_PANEL_PROTOCOL: u32 = 2;

#[derive(Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativePanelCommand {
    Start {
        protocol: u32,
        request: RequestKey,
        directory: PathBuf,
        direction: Direction,
        original: String,
    },
    Authorize {
        protocol: u32,
        request: RequestKey,
        config_revision: u64,
    },
    CheckWrite {
        protocol: u32,
        request: RequestKey,
        confirmation: u64,
        task_id: u64,
        version: u32,
        config_revision: u64,
    },
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativePanelResult {
    pub task_id: u64,
    pub version: u32,
    pub request: RequestKey,
    pub direction: Direction,
    pub provider: String,
    pub provider_version: String,
    pub config_revision: u64,
    pub text: String,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativePanelConsent {
    pub origin: String,
    pub config_revision: u64,
    pub requires_key: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativePanelSnapshot {
    pub message: String,
    pub consent: Option<NativePanelConsent>,
    pub ready: Option<NativePanelResult>,
    pub needs_review: bool,
    pub confirmation: Option<u64>,
    pub terminal: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativePanelReply {
    pub protocol: u32,
    pub request: RequestKey,
    pub snapshot: NativePanelSnapshot,
}

pub fn validate_native_begin(
    protocol: u32,
    key: RequestKey,
    original: &str,
) -> Result<(), IpcError> {
    if protocol != NATIVE_PANEL_PROTOCOL
        || key.request_id == 0
        || key.generation == 0
        || key.source.session == 0
        || key.source.epoch == 0
        || key.source.input_revision == 0
    {
        return Err(IpcError::InvalidProtocolVersion);
    }
    validate_text(original, MAX_INPUT_BYTES)
}

impl NativePanelReply {
    pub fn check(&self, key: RequestKey, direction: Direction) -> Result<(), IpcError> {
        let state = &self.snapshot;
        if self.protocol != NATIVE_PANEL_PROTOCOL
            || self.request != key
            || state.message.len() > 2_048
            || state.consent.as_ref().is_some_and(|consent| {
                !valid_display_origin(&consent.origin)
                    || consent.config_revision == 0
                    || state.terminal
                    || state.ready.is_some()
            })
        {
            return Err(IpcError::InvalidResponse);
        }
        if let Some(result) = &state.ready {
            if state.confirmation == Some(0)
                || result.request != key
                || result.task_id == 0
                || result.version != crate::RESULT_VERSION
                || result.direction != direction
                || result.config_revision == 0
                || !state.terminal
                || result.provider.is_empty()
                || result.provider.len() > 128
                || result.provider_version.is_empty()
                || result.provider_version.len() > 256
            {
                return Err(IpcError::InvalidResponse);
            }
            validate_text(&result.text, MAX_OUTPUT_BYTES)?;
        } else if state.needs_review || state.confirmation.is_some() {
            return Err(IpcError::InvalidResponse);
        }
        Ok(())
    }
}

fn valid_display_origin(origin: &str) -> bool {
    origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .is_some_and(|host| {
            !host.is_empty()
                && host.len() <= 300
                && host.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':')
                })
        })
}
