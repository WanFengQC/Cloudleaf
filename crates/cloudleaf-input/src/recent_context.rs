//! 研究宿主显式使用的短期连续输入上下文。

use crate::InputEngine;
use cloudleaf_types::{CommitOutcome, EventResult, InputEvent, InputMode, Key};

pub struct ResearchLocalInput {
    engine: InputEngine,
    target: Option<u64>,
    caret_known: bool,
    eligible_commit: Option<u64>,
    previous: Option<char>,
}

impl ResearchLocalInput {
    pub fn new(engine: InputEngine) -> Self {
        Self {
            engine,
            target: None,
            caret_known: false,
            eligible_commit: None,
            previous: None,
        }
    }

    /// 仅在宿主能绑定目标且能观测光标连续性时使用。敏感场景传 false。
    pub fn bind_target(&mut self, target_epoch: u64, caret_known: bool) {
        if self.target != Some(target_epoch) {
            self.engine.handle(InputEvent::FocusLost);
            self.invalidate();
        }
        if !caret_known {
            self.invalidate();
        }
        self.target = Some(target_epoch);
        self.caret_known = caret_known;
    }

    pub fn previous_character(&self) -> Option<char> {
        self.previous
    }

    pub fn engine(&self) -> &InputEngine {
        &self.engine
    }

    /// 用于外部光标、词典、模型、模式或设置变化。重新绑定前没有可靠上下文。
    pub fn invalidate(&mut self) {
        self.caret_known = false;
        self.eligible_commit = None;
        self.previous = None;
    }

    pub fn engine_after_invalidation(&mut self) -> &mut InputEngine {
        self.invalidate();
        &mut self.engine
    }

    pub fn handle(&mut self, event: InputEvent) -> EventResult {
        match event {
            InputEvent::Deactivate | InputEvent::FocusLost => {
                self.invalidate();
                self.target = None;
            }
            InputEvent::Key(Key::Escape)
            | InputEvent::SetMode(_)
            | InputEvent::CommitSucceeded { .. }
            | InputEvent::CommitFailed { .. } => self.invalidate(),
            _ => {}
        }
        let key = matches!(&event, InputEvent::Key(_));
        let result = self.engine.handle(event);
        if key && !result.handled {
            self.invalidate();
        }
        self.mark_commit(&result);
        result
    }

    pub fn select_candidate(&mut self, revision: u64, candidate_id: &str) -> EventResult {
        let result = self.engine.select_candidate(revision, candidate_id);
        self.mark_commit(&result);
        result
    }

    pub fn confirm_literal(&mut self, revision: u64) -> EventResult {
        let result = self.engine.confirm_literal(revision, "");
        self.mark_commit(&result);
        result
    }

    fn mark_commit(&mut self, result: &EventResult) {
        if let Some(request) = &result.commit {
            self.eligible_commit =
                (self.caret_known && result.frame.mode == InputMode::Chinese).then_some(request.id);
        }
    }

    /// 必须使用来自当前宿主写入的实际回执。Unknown 保持核心事务未决。
    pub fn acknowledge(
        &mut self,
        target_epoch: u64,
        commit_id: u64,
        outcome: CommitOutcome,
    ) -> Option<EventResult> {
        let pending = self.engine.pending_commit.as_ref()?;
        if self.target != Some(target_epoch) || pending.id != commit_id {
            return None;
        }
        let value = (outcome == CommitOutcome::Applied
            && self.eligible_commit == Some(commit_id)
            && self.engine.pending_selection().is_some_and(|evidence| {
                evidence.commit_id == commit_id && !evidence.entries.is_empty()
            }))
        .then(|| {
            pending
                .text
                .chars()
                .next_back()
                .filter(|c| han_character(*c))
        })
        .flatten();
        self.eligible_commit = None;
        let event = match outcome {
            CommitOutcome::Applied => InputEvent::CommitSucceeded { id: commit_id },
            CommitOutcome::NotApplied => InputEvent::CommitFailed { id: commit_id },
            CommitOutcome::Unknown => {
                self.invalidate();
                return None;
            }
        };
        let result = self.engine.handle(event);
        self.previous = if result.error.is_none() { value } else { None };
        Some(result)
    }
}

fn han_character(character: char) -> bool {
    matches!(
        u32::from(character),
        0x3007 | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af
    )
}
