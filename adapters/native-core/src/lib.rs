//! 原生宿主各自拥有会话，拼音、排序、翻页和提交请求由共享核心处理。

use cloudleaf_dictionary::{Dictionary, PROTOTYPE_TSV};
use cloudleaf_input::InputEngine;
use cloudleaf_types::{
    CommitRequest, EventResult, InputEvent, InputFrame, InputMode, Key, KeyDisposition,
    utf8_to_utf16_offset,
};
use std::{ptr, sync::OnceLock};

mod product;
#[cfg(test)]
mod product_tests;
mod transaction;
#[cfg(unix)]
mod translation;
pub use product::{Runtime, Status};
pub use transaction::Commit;

pub struct Session {
    engine: InputEngine,
    frame: InputFrame,
    pending: Option<CommitRequest>,
    delivered: String,
    product: Option<product::Active>,
    transaction: transaction::State,
    #[cfg(unix)]
    task: Option<translation::Task>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text {
    bytes: *const u8,
    length: usize,
}

impl Text {
    const EMPTY: Self = Self {
        bytes: ptr::null(),
        length: 0,
    };

    fn view(text: &str) -> Self {
        Self {
            bytes: text.as_ptr(),
            length: text.len(),
        }
    }
}

#[repr(C)]
pub struct Frame {
    revision: u64,
    preedit: Text,
    cursor_bytes: usize,
    cursor_utf16: usize,
    candidate_count: usize,
    highlighted: usize,
    page_start: usize,
    page_size: usize,
}

impl Frame {
    const EMPTY: Self = Self {
        revision: 0,
        preedit: Text::EMPTY,
        cursor_bytes: 0,
        cursor_utf16: 0,
        candidate_count: 0,
        highlighted: usize::MAX,
        page_start: 0,
        page_size: 0,
    };
}

impl Session {
    fn remember(&mut self, result: EventResult) -> bool {
        if result.error.is_some() {
            return false;
        }
        #[cfg(unix)]
        if self.frame.revision != result.frame.revision {
            self.task = None;
        }
        self.frame = result.frame;
        self.pending = result.commit;
        result.handled
    }

    fn remember_event(&mut self, result: EventResult, candidate: Option<String>) -> bool {
        if result.error.is_some() {
            return false;
        }
        if let Some(commit) = &result.commit {
            let candidate = candidate.or_else(|| {
                self.engine
                    .pending_selection()
                    .map(|evidence| evidence.candidate_id.clone())
            });
            self.transaction.prepare(
                commit.id,
                self.frame.revision,
                self.product
                    .as_ref()
                    .map_or(0, |active| active.resource_generation()),
                self.frame.preedit.clone(),
                candidate.unwrap_or_default(),
            );
        }
        self.remember(result)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn cloudleaf_session_new() -> *mut Session {
    boundary(ptr::null_mut(), || {
        static DICTIONARY: OnceLock<Option<Dictionary>> = OnceLock::new();
        let Some(dictionary) = DICTIONARY.get_or_init(|| Dictionary::from_tsv(PROTOTYPE_TSV).ok())
        else {
            return ptr::null_mut();
        };
        let engine = InputEngine::new(dictionary.clone());
        let frame = engine.frame();
        Box::into_raw(Box::new(Session {
            engine,
            frame,
            pending: None,
            delivered: String::new(),
            product: None,
            transaction: transaction::State::legacy(),
            #[cfg(unix)]
            task: None,
        }))
    })
}

/// # Safety
/// 非空指针必须由 cloudleaf_session_new 创建，且尚未释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_free(session: *mut Session) {
    boundary((), || {
        if !session.is_null() {
            // 安全：指针由 Box::into_raw 创建，宿主为唯一所有者。
            drop(unsafe { Box::from_raw(session) });
        }
    })
}

/// # Safety
/// 非空指针须指向仍有效、当前线程独占访问的会话。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_lifecycle(session: *mut Session, event: u32) {
    boundary((), || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return;
        };
        let event = match event {
            1 => InputEvent::Activate,
            2 => InputEvent::Deactivate,
            3 => InputEvent::FocusLost,
            _ => return,
        };
        session.delivered.clear();
        if !matches!(event, InputEvent::Activate) {
            session.transaction.invalidate();
            #[cfg(unix)]
            {
                session.task = None;
            }
        }
        let result = session.engine.handle(event);
        session.remember(result);
    })
}

/// # Safety
/// 非空指针须指向仍有效、当前线程独占访问的会话。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_key(
    session: *mut Session,
    kind: u32,
    scalar: u32,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        if !session.transaction.accepts_input() {
            return 0;
        }
        let key = match kind {
            0 => {
                let Some(character) = char::from_u32(scalar) else {
                    return 0;
                };
                Key::Char(character)
            }
            1 => Key::Backspace,
            2 => Key::Space,
            3 => Key::Enter,
            4 => Key::Escape,
            5 => Key::Up,
            6 => Key::Down,
            7 => Key::Left,
            8 => Key::Right,
            9 => Key::PageUp,
            10 => Key::PageDown,
            _ => return 0,
        };
        if session.engine.key_disposition(key) != KeyDisposition::Handle {
            return 0;
        }
        session.delivered.clear();
        if key == Key::Escape {
            session.transaction.cancel();
        }
        let result = session.engine.handle(InputEvent::Key(key));
        session.remember_event(result, None).into()
    })
}

/// # Safety
/// 非空指针须指向仍有效、当前线程独占访问的会话。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_select(
    session: *mut Session,
    revision: u64,
    index: usize,
) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        if !session.transaction.accepts_input() || revision != session.frame.revision {
            return 0;
        }
        let Some(candidate) = session.frame.candidates.get(index) else {
            return 0;
        };
        let candidate = candidate.id.clone();
        let result = session.engine.select_candidate(revision, &candidate);
        session.remember_event(result, Some(candidate)).into()
    })
}

/// # Safety
/// 非空指针须指向仍有效的会话，消费视图期间不得修改或释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_frame(session: *const Session) -> Frame {
    boundary(Frame::EMPTY, || {
        let Some(session) = (unsafe { session.as_ref() }) else {
            return Frame::EMPTY;
        };
        let frame = &session.frame;
        Frame {
            revision: frame.revision,
            preedit: Text::view(&frame.preedit),
            cursor_bytes: frame.cursor,
            cursor_utf16: utf8_to_utf16_offset(&frame.preedit, frame.cursor).unwrap_or_default(),
            candidate_count: frame.candidates.len(),
            highlighted: frame.highlighted.unwrap_or(usize::MAX),
            page_start: frame.page_start,
            page_size: frame.page_size,
        }
    })
}

/// # Safety
/// 非空指针须指向仍有效的会话，消费视图期间不得修改或释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_candidate(
    session: *const Session,
    revision: u64,
    index: usize,
) -> Text {
    boundary(Text::EMPTY, || {
        let Some(session) = (unsafe { session.as_ref() }) else {
            return Text::EMPTY;
        };
        if revision != session.frame.revision {
            return Text::EMPTY;
        }
        session
            .frame
            .candidates
            .get(index)
            .map_or(Text::EMPTY, |candidate| Text::view(&candidate.text))
    })
}

/// # Safety
/// 非空指针须指向仍有效、当前线程独占访问的会话，立即复制返回视图。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_take_unknown(session: *mut Session) -> Text {
    boundary(Text::EMPTY, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return Text::EMPTY;
        };
        if session.product.is_some() {
            return Text::EMPTY;
        }
        let Some(commit) = session.pending.take() else {
            return Text::EMPTY;
        };
        // 框架调用没有文档写入回执，退休此次源组合，不产生成功确认或自动重放。
        let retired = session.engine.handle(InputEvent::FocusLost);
        session.remember(retired);
        session.delivered = commit.text;
        Text::view(&session.delivered)
    })
}

fn boundary<T>(failure: T, operation: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)).unwrap_or(failure)
}

#[unsafe(no_mangle)]
pub extern "C" fn cloudleaf_native_abi_version() -> u32 {
    2
}

#[unsafe(no_mangle)]
pub extern "C" fn cloudleaf_native_capabilities() -> u64 {
    0b111 | if cfg!(unix) { 8 } else { 0 }
}

/// # Safety
/// 会话必须有效，由其所有者独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_literal(session: *mut Session, revision: u64) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        if !session.transaction.accepts_input() {
            return 0;
        }
        let result = session.engine.confirm_literal(revision, "");
        session.remember_event(result, None).into()
    })
}

/// # Safety
/// 会话必须有效，由其所有者独占。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_mode(session: *mut Session, english: u32) -> u32 {
    boundary(0, || {
        let Some(session) = (unsafe { session.as_mut() }) else {
            return 0;
        };
        let mode = match english {
            0 => InputMode::Chinese,
            1 => InputMode::English,
            _ => return 0,
        };
        if !session.transaction.accepts_input() || !session.engine.idle_for_preferences() {
            return 0;
        }
        let result = session.engine.handle(InputEvent::SetMode(mode));
        session.remember(result).into()
    })
}

/// # Safety
/// 会话必须有效，必须在调用任何可修改会话的操作前复制文本。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cloudleaf_session_candidate_annotation(
    session: *const Session,
    revision: u64,
    index: usize,
) -> Text {
    boundary(Text::EMPTY, || {
        let Some(session) = (unsafe { session.as_ref() }) else {
            return Text::EMPTY;
        };
        if revision != session.frame.revision
            || session
                .product
                .as_ref()
                .is_some_and(|active| !active.annotations())
        {
            return Text::EMPTY;
        }
        session
            .frame
            .candidates
            .get(index)
            .and_then(|row| row.annotation.as_deref())
            .map_or(Text::EMPTY, Text::view)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Context(*mut Session);

    impl Context {
        fn new() -> Self {
            let session = cloudleaf_session_new();
            assert!(!session.is_null());
            unsafe { cloudleaf_session_lifecycle(session, 1) };
            Self(session)
        }

        fn type_pinyin(&self, pinyin: &str) {
            for character in pinyin.chars() {
                assert_eq!(
                    unsafe { cloudleaf_session_key(self.0, 0, character.into()) },
                    1
                );
            }
        }

        fn frame(&self) -> Frame {
            unsafe { cloudleaf_session_frame(self.0) }
        }
    }

    impl Drop for Context {
        fn drop(&mut self) {
            unsafe { cloudleaf_session_free(self.0) };
        }
    }

    fn text(view: Text) -> String {
        if view.length == 0 {
            return String::new();
        }
        String::from_utf8(unsafe { std::slice::from_raw_parts(view.bytes, view.length) }.to_vec())
            .unwrap()
    }

    #[test]
    fn native_frame_uses_shared_candidates_and_retires_one_delivery() {
        let first = Context::new();
        let second = Context::new();
        first.type_pinyin("nihao");
        let offered = first.frame();
        assert_eq!(text(offered.preedit), "nihao");
        assert_eq!((offered.cursor_bytes, offered.cursor_utf16), (5, 5));
        assert_eq!(second.frame().candidate_count, 0);
        assert_eq!(
            text(unsafe { cloudleaf_session_candidate(first.0, offered.revision, 0) }),
            "你好"
        );
        assert_eq!(
            unsafe { cloudleaf_session_select(first.0, offered.revision, 0) },
            1
        );
        assert_eq!(
            text(unsafe { cloudleaf_session_take_unknown(first.0) }),
            "你好"
        );
        assert_eq!(unsafe { cloudleaf_session_take_unknown(first.0) }.length, 0);
        assert_eq!(
            unsafe { cloudleaf_session_select(first.0, offered.revision, 0) },
            0
        );
        assert!(unsafe { (*first.0).engine.pending_selection() }.is_none());
        first.type_pinyin("ni");
        assert_eq!(text(first.frame().preedit), "ni");
    }

    #[test]
    fn focus_lost_and_cancel_invalidate_old_candidate_list() {
        let session = Context::new();
        session.type_pinyin("ni");
        let old = session.frame();
        assert_eq!(unsafe { cloudleaf_session_key(session.0, 4, 0) }, 1);
        assert_eq!(
            unsafe { cloudleaf_session_select(session.0, old.revision, 0) },
            0
        );
        session.type_pinyin("ni");
        let old = session.frame();
        unsafe { cloudleaf_session_lifecycle(session.0, 3) };
        assert_eq!(
            unsafe { cloudleaf_session_candidate(session.0, old.revision, 0) }.length,
            0
        );
        assert_eq!(unsafe { cloudleaf_session_key(session.0, 0, 0xd800) }, 0);
    }
}
