//! 研究宿主显式使用的短期连续输入上下文。

use crate::{DeepCandidateRequest, DeepCandidateResult, InputEngine};
use cloudleaf_types::{
    CommitOutcome, CoreError, ErrorCode, EventResult, InputEvent, InputFrame, InputMode, Key,
};
use std::sync::Arc;

pub struct ResearchLocalInput {
    engine: InputEngine,
    target: Option<u64>,
    caret_known: bool,
    eligible_commit: Option<u64>,
    previous: Option<char>,
    previous_word: Option<String>,
    word_commit: Option<u64>,
    context_identity: Arc<()>,
}

impl ResearchLocalInput {
    pub fn new(engine: InputEngine) -> Self {
        Self {
            engine,
            target: None,
            caret_known: false,
            eligible_commit: None,
            previous: None,
            previous_word: None,
            word_commit: None,
            context_identity: Arc::new(()),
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

    pub fn prepare_deep_candidates(&mut self) -> Result<DeepCandidateRequest, CoreError> {
        self.engine.prepare_deep_candidates().map(|request| {
            request.with_previous_word(self.previous_word.clone(), self.context_identity.clone())
        })
    }

    pub fn publish_deep_candidates(
        &mut self,
        revision: u64,
        result: &DeepCandidateResult,
    ) -> Result<InputFrame, CoreError> {
        if result
            .context_identity
            .as_ref()
            .is_none_or(|id| !Arc::ptr_eq(id, &self.context_identity))
        {
            return Err(CoreError::new(
                ErrorCode::StaleCandidate,
                "当前输入上下文已失效",
            ));
        }
        self.engine.publish_deep_candidates(revision, result)
    }

    /// 用于外部光标、词典、模型、模式或设置变化。重新绑定前没有可靠上下文。
    pub fn invalidate(&mut self) {
        self.caret_known = false;
        self.eligible_commit = None;
        self.previous = None;
        self.previous_word = None;
        self.word_commit = None;
        self.context_identity = Arc::new(());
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
        self.mark_commit(&result, key);
        result
    }

    pub fn select_candidate(&mut self, revision: u64, candidate_id: &str) -> EventResult {
        let result = self.engine.select_candidate(revision, candidate_id);
        self.mark_commit(&result, true);
        result
    }

    pub fn confirm_literal(&mut self, revision: u64) -> EventResult {
        let result = self.engine.confirm_literal(revision, "");
        self.mark_commit(&result, false);
        result
    }

    fn mark_commit(&mut self, result: &EventResult, can_select: bool) {
        if let Some(request) = &result.commit {
            self.eligible_commit =
                (self.caret_known && result.frame.mode == InputMode::Chinese).then_some(request.id);
            self.word_commit = (can_select
                && self.eligible_commit.is_some()
                && self.engine.search_diagnostic().is_some_and(|diagnostic| {
                    self.engine.candidates.iter().any(|candidate| {
                        candidate.text == request.text
                            && diagnostic.paths.iter().any(|path| {
                                path.candidate_id == candidate.id
                                    && path.provenance.is_none()
                                    && !path.edges.is_empty()
                                    && path.features.interpretation_cost.edits == 0
                                    && path.features.interpretation_cost.fuzzy == 0
                            })
                    })
                }))
            .then_some(request.id);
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
        let eligible = outcome == CommitOutcome::Applied
            && self.eligible_commit == Some(commit_id)
            && self.engine.pending_selection().is_some_and(|evidence| {
                evidence.commit_id == commit_id && !evidence.entries.is_empty()
            });
        let value = eligible
            .then(|| {
                pending
                    .text
                    .chars()
                    .next_back()
                    .filter(|c| han_character(*c))
            })
            .flatten();
        // 只保留连续且已确认上屏的小词，长句与未经确认的内容不保留。
        let word = (outcome == CommitOutcome::Applied
            && self.word_commit == Some(commit_id)
            && pending.text.len() <= 48
            && pending.text.chars().all(han_character))
        .then(|| pending.text.clone());
        self.eligible_commit = None;
        self.word_commit = None;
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
        self.previous_word = if result.error.is_none() { word } else { None };
        Some(result)
    }
}

fn han_character(character: char) -> bool {
    matches!(
        u32::from(character),
        0x3007 | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af
    )
}
