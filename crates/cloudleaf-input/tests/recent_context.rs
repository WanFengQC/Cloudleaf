use cloudleaf_input::{InputConfig, InputEngine, ResearchLocalInput, SearchSnapshot};
use cloudleaf_search::Config;
use cloudleaf_types::{CommitOutcome, CommitRequest, ErrorCode, InputEvent, InputMode, Key};
use ring::digest::{SHA256, digest};
use std::sync::Arc;

fn session() -> ResearchLocalInput {
    let data = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\nfirst\txuan ze\t选择\t\tunknown\t\tcloudleaf:test\tfirst\tMIT\nsecond\tdai biao\t代表\t\tunknown\t\tcloudleaf:test\tsecond\tMIT\n";
    let sha: String = digest(&SHA256, data.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let snapshot = Arc::new(SearchSnapshot::from_verified_tsv(data, &sha).unwrap());
    let engine =
        InputEngine::with_search(snapshot, Config::default(), InputConfig::default()).unwrap();
    let mut session = ResearchLocalInput::new(engine);
    session.handle(InputEvent::Activate);
    session.bind_target(1, true);
    session
}

fn type_keys(session: &mut ResearchLocalInput, keys: &str) {
    for c in keys.chars() {
        assert!(
            session
                .handle(InputEvent::Key(Key::Char(c)))
                .error
                .is_none()
        );
    }
}

fn choose(session: &mut ResearchLocalInput, keys: &str) -> CommitRequest {
    type_keys(session, keys);
    let frame = session.engine().frame();
    session
        .select_candidate(frame.revision, &frame.candidates[0].id)
        .commit
        .unwrap()
}

#[test]
fn trusted_applied_uses_last_han_scalar_in_the_same_target_only() {
    let mut one = session();
    let mut two = session();
    let first = choose(&mut one, "xuanze");
    assert_eq!(first.text, "选择");
    assert!(
        one.acknowledge(2, first.id, CommitOutcome::Applied)
            .is_none()
    );
    assert_eq!(one.previous_character(), None);
    assert!(
        one.acknowledge(1, first.id, CommitOutcome::Applied)
            .unwrap()
            .error
            .is_none()
    );
    assert!(
        one.acknowledge(1, first.id, CommitOutcome::Applied)
            .is_none()
    );
    assert_eq!(one.previous_character(), Some('择'));
    assert_eq!(two.previous_character(), None);
    let second = choose(&mut two, "daibiao");
    two.acknowledge(1, second.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(two.previous_character(), Some('表'));
    one.bind_target(2, true);
    assert_eq!(one.previous_character(), None);
    assert_eq!(two.previous_character(), Some('表'));
}

#[test]
fn unknown_and_old_acknowledgements_cannot_seed_or_replay_context() {
    let mut probe = session();
    let pending = choose(&mut probe, "xuanze");
    assert!(
        probe
            .acknowledge(1, pending.id, CommitOutcome::Unknown)
            .is_none()
    );
    assert_eq!(probe.previous_character(), None);
    assert_eq!(
        probe.handle(InputEvent::RetryCommit).error.unwrap().code,
        ErrorCode::CommitPending
    );
    probe.bind_target(1, true);
    assert!(
        probe
            .acknowledge(1, pending.id, CommitOutcome::Applied)
            .unwrap()
            .frame
            .preedit
            .is_empty()
    );
    assert_eq!(probe.previous_character(), None);

    let pending = choose(&mut probe, "daibiao");
    assert_eq!(
        probe
            .acknowledge(1, pending.id, CommitOutcome::NotApplied)
            .unwrap()
            .error
            .unwrap()
            .code,
        ErrorCode::CommitFailed
    );
    assert_eq!(probe.previous_character(), None);
    assert!(
        probe
            .acknowledge(1, pending.id, CommitOutcome::Applied)
            .is_none()
    );
    probe.handle(InputEvent::Key(Key::Escape));

    let old = choose(&mut probe, "xuanze");
    probe.handle(InputEvent::FocusLost);
    probe.bind_target(9, true);
    let fresh = choose(&mut probe, "daibiao");
    assert_ne!(old.id, fresh.id);
    assert!(
        probe
            .acknowledge(1, old.id, CommitOutcome::Applied)
            .is_none()
    );
    probe
        .acknowledge(9, fresh.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(probe.previous_character(), Some('表'));
}

#[test]
fn external_edits_sensitive_input_mode_and_literal_transactions_clear_state() {
    let mut probe = session();
    let first = choose(&mut probe, "xuanze");
    probe
        .acknowledge(1, first.id, CommitOutcome::Applied)
        .unwrap();
    probe.invalidate();
    assert_eq!(probe.previous_character(), None);
    probe.bind_target(1, false);
    let sensitive = choose(&mut probe, "daibiao");
    probe
        .acknowledge(1, sensitive.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(probe.previous_character(), None);

    probe.bind_target(1, true);
    let first = choose(&mut probe, "xuanze");
    probe
        .acknowledge(1, first.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(probe.previous_character(), Some('择'));
    type_keys(&mut probe, "Daibiao");
    let literal = probe
        .confirm_literal(probe.engine().revision())
        .commit
        .unwrap();
    assert_eq!(literal.text, "Daibiao");
    assert!(probe.engine().pending_selection().is_none());
    probe
        .acknowledge(1, literal.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(probe.previous_character(), None);

    let first = choose(&mut probe, "xuanze");
    probe
        .acknowledge(1, first.id, CommitOutcome::Applied)
        .unwrap();
    probe
        .engine_after_invalidation()
        .reconfigure_mixed_input(true)
        .unwrap();
    assert_eq!(probe.previous_character(), None);

    probe.bind_target(1, true);
    let first = choose(&mut probe, "xuanze");
    probe
        .acknowledge(1, first.id, CommitOutcome::Applied)
        .unwrap();
    probe.handle(InputEvent::SetMode(InputMode::English));
    assert_eq!(probe.previous_character(), None);
    probe.handle(InputEvent::Deactivate);
    assert_eq!(probe.previous_character(), None);
}

#[test]
fn passthrough_key_invalidates_confirmed_continuity_until_rebound() {
    let mut probe = session();
    let first = choose(&mut probe, "xuanze");
    probe
        .acknowledge(1, first.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(probe.previous_character(), Some('择'));
    assert!(!probe.handle(InputEvent::Key(Key::Left)).handled);
    assert_eq!(probe.previous_character(), None);
    let second = choose(&mut probe, "daibiao");
    probe
        .acknowledge(1, second.id, CommitOutcome::Applied)
        .unwrap();
    assert_eq!(probe.previous_character(), None);
}
