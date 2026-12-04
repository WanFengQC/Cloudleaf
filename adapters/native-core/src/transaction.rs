use crate::{Session, Text, boundary};
use cloudleaf_types::InputEvent;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Context {
    document: u64,
    epoch: u64,
    sensitive: bool,
}

#[repr(C)]
pub struct Commit {
    pub id: u64,
    pub document: u64,
    pub epoch: u64,
    pub revision: u64,
    pub resource_generation: u64,
    pub text: Text,
    pub original: Text,
    pub candidate_id: Text,
}

impl Commit {
    const NONE: Self = Self {
        id: 0,
        document: 0,
        epoch: 0,
        revision: 0,
        resource_generation: 0,
        text: Text::EMPTY,
        original: Text::EMPTY,
        candidate_id: Text::EMPTY,
    };
}

struct Pending {
    id: u64,
    context: Context,
    revision: u64,
    resource_generation: u64,
    original: String,
    candidate: String,
    started: bool,
}

#[derive(Default)]
pub(super) struct State {
    context: Context,
    pending: Option<Pending>,
    recovery: Option<u64>,
    outcome: u32,
    legacy: bool,
}

impl State {
    pub(super) fn legacy() -> Self {
        Self {
            legacy: true,
            ..Self::default()
        }
    }

    pub(super) fn accepts_input(&self) -> bool {
        self.legacy
            || (!self.context.sensitive
                && self.context.document != 0
                && self.context.epoch != 0
                && !self.pending.as_ref().is_some_and(|pending| pending.started))
    }

    #[cfg(unix)]
    pub(super) fn live_source(&self) -> Option<(u64, u64)> {
        (self.accepts_input() && self.pending.is_none() && self.recovery.is_none())
            .then_some((self.context.document, self.context.epoch))
    }

    #[cfg(unix)]
    pub(super) fn bind_original(&mut self, original: String) {
        if let Some(pending) = &mut self.pending {
            pending.original = original;
        }
    }

    pub(super) fn prepare(
        &mut self,
        id: u64,
        revision: u64,
        resource_generation: u64,
        original: String,
        candidate: String,
    ) {
        if !self.legacy {
            self.recovery = None;
            self.outcome = 0;
            self.pending = Some(Pending {
                id,
                context: self.context,
                revision,
                resource_generation,
                original,
                candidate,
                started: false,
            });
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.cancel();
        self.context = Context::default();
    }

    pub(super) fn cancel(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.outcome = if pending.started { 3 } else { 2 };
        }
        self.recovery = None;
    }
}

/// # Safety
/// 非空句柄必须有效并由当前线程独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_bind_context(
    session: *mut Session,
    document: u64,
    epoch: u64,
    sensitive: u32,
) {
    boundary((), || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return;
        };
        let context = Context {
            document,
            epoch,
            sensitive: sensitive != 0,
        };
        if session.transaction.context != context {
            session.transaction.invalidate();
            #[cfg(unix)]
            {
                session.task = None;
            }
            let event = session.engine.handle(InputEvent::FocusLost);
            session.remember(event);
            session.transaction.context = context;
        }
    });
}

/// # Safety
/// 非空句柄必须有效。借用视图在下一次会话修改前复制。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_prepare_commit(session: *const Session) -> Commit {
    boundary(Commit::NONE, || {
        let Some(session) = (unsafe { session.as_ref() }) else {
            return Commit::NONE;
        };
        let Some(pending) = session
            .transaction
            .pending
            .as_ref()
            .filter(|pending| !pending.started)
        else {
            return Commit::NONE;
        };
        let Some(request) = session
            .pending
            .as_ref()
            .filter(|request| request.id == pending.id)
        else {
            return Commit::NONE;
        };
        Commit {
            id: pending.id,
            document: pending.context.document,
            epoch: pending.context.epoch,
            revision: pending.revision,
            resource_generation: pending.resource_generation,
            text: Text::view(&request.text),
            original: Text::view(&pending.original),
            candidate_id: Text::view(&pending.candidate),
        }
    })
}

/// # Safety
/// 非空句柄必须有效并由当前线程独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_begin_commit(
    session: *mut Session,
    id: u64,
    document: u64,
    epoch: u64,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        let state = &mut session.transaction;
        let Some(pending) = state.pending.as_mut() else {
            return 0;
        };
        if pending.started
            || pending.id != id
            || pending.context != state.context
            || pending.context.document != document
            || pending.context.epoch != epoch
            || pending.context.sensitive
            || session
                .product
                .as_ref()
                .map_or(0, |active| active.resource_generation())
                != pending.resource_generation
        {
            return 0;
        }
        pending.started = true;
        1
    })
}

/// # Safety
/// 非空句柄必须有效并由当前线程独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_finish_commit(
    session: *mut Session,
    id: u64,
    outcome: u32,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        let state = &mut session.transaction;
        let Some(pending) = state.pending.as_ref() else {
            return 0;
        };
        if pending.id != id
            || pending.context != state.context
            || !matches!(outcome, 1..=3)
            || (!pending.started && outcome != 2)
        {
            return 0;
        }
        state.pending = None;
        state.outcome = outcome;
        state.recovery = (outcome == 2).then_some(id);
        let result = session.engine.handle(match outcome {
            1 => InputEvent::CommitSucceeded { id },
            2 => InputEvent::CommitFailed { id },
            _ => InputEvent::FocusLost,
        });
        // CommitFailed 有意带失败结果，原组合与这一版帧依旧有效。
        session.frame = result.frame;
        session.pending = None;
        1
    })
}

/// # Safety
/// 非空句柄必须有效，由所属线程读取。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_last_outcome(session: *const Session) -> u32 {
    unsafe { session.as_ref() }.map_or(0, |session| session.transaction.outcome)
}

/// # Safety
/// 非空句柄必须有效并由当前线程独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_recover_original(
    session: *mut Session,
    id: u64,
    document: u64,
    epoch: u64,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        let state = &session.transaction;
        if state.recovery != Some(id)
            || state.context.document != document
            || state.context.epoch != epoch
            || state.context.sensitive
        {
            return 0;
        }
        let result = session.engine.confirm_failed_original(id);
        session.remember_event(result, None).into()
    })
}
