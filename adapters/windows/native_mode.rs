//! 原生语言栏只在当前空闲会话切换模式。
use super::{Host, InputEvent, InputMode};
use cloudleaf_types::InputState;
use windows::Win32::Foundation::E_FAIL;
use windows_core::{Error, Result};

impl Host {
    pub(in crate::native) fn native_input_mode(&self) -> (InputMode, bool) {
        let actual = self.engine.borrow();
        let projected = self.projection.borrow();
        let frame = actual.frame();
        let projection = projected.frame();
        let ready = self.context.borrow().is_some()
            && self.translation_idle()
            && !self.ending.get()
            && !self.unknown_text.get()
            && self.composition.borrow().is_none()
            && frame.state == InputState::Idle
            && projection.state == InputState::Idle
            && frame.mode == projection.mode
            && actual.idle_for_preferences()
            && projected.idle_for_preferences()
            && frame.revision != u64::MAX
            && projection.revision != u64::MAX;
        (frame.mode, ready)
    }

    pub(in crate::native) fn set_native_input_mode(&self, target: InputMode) -> Result<()> {
        self.check()?;
        let (current, ready) = self.native_input_mode();
        if !ready {
            return Err(Error::new(
                E_FAIL,
                "请先结束当前组合或核对未决提交，再切换输入模式",
            ));
        }
        if current != target {
            // 两个引擎都已验证空闲。更新期间没有外部回调。
            let event = InputEvent::SetMode(target);
            self.engine.borrow_mut().handle(event);
            self.projection.borrow_mut().handle(event);
            self.scope_proof.set(None);
            self.cancel_native_translation();
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn round40_language_bar_mode_uses_both_engines_and_preserves_active_input() {
    use super::render_tests::fixture;
    use crate::native::translation_menu::menu_for_review;
    use cloudleaf_types::{InputEvent, InputMode, Key};

    let (host, _, _) = fixture();
    let menu = menu_for_review(&host);
    let set_mode = |id| unsafe { menu.OnMenuSelect(id) };

    assert_eq!(host.native_input_mode(), (InputMode::Chinese, true));
    set_mode(5).unwrap();
    assert_eq!(host.native_input_mode(), (InputMode::English, true));
    set_mode(4).unwrap();
    assert_eq!(host.native_input_mode(), (InputMode::Chinese, true));

    host.engine
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char('n')));
    let original = host.engine.borrow().frame();
    assert!(set_mode(5).is_err());
    assert_eq!(host.engine.borrow().frame(), original);

    host.engine
        .borrow_mut()
        .handle(InputEvent::Key(Key::Escape));
    host.quarantined.set(true);
    assert!(set_mode(5).is_err());
    assert_eq!(host.native_input_mode(), (InputMode::Chinese, false));
}
