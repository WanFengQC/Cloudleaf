//! 真正调用本适配器 COM 回调的故障注入；不冒充 Windows 应用验收。
use super::*;
use windows::Win32::Foundation::{E_NOTIMPL, S_OK};
use windows_core::{BOOL, GUID, HRESULT, Ref};

#[implement(ITfContext, Agile = false)]
struct FaultContext {
    mode: u8,
    readonly: bool,
}
impl ITfContext_Impl for FaultContext_Impl {
    fn RequestEditSession(
        &self,
        _tid: u32,
        edit: Ref<ITfEditSession>,
        flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    ) -> Result<HRESULT> {
        if self.mode < 3 {
            assert!(flags.contains(TF_ES_SYNC));
        }
        match self.mode {
            0 => Err(Error::from_hresult(E_FAIL)),
            1 => Ok(TS_E_SYNCHRONOUS),
            _ => {
                // 安全：本测试宿主显式授予有效的测试编辑 cookie。
                Ok(unsafe { edit.as_ref().unwrap().DoEditSession(7) }
                    .map_or_else(|e| e.code(), |_| S_OK))
            }
        }
    }
    fn InWriteSession(&self, _tid: u32) -> Result<BOOL> {
        Ok(false.into())
    }
    fn GetStatus(&self) -> Result<TS_STATUS> {
        Ok(TS_STATUS {
            dwDynamicFlags: if self.readonly { TS_SD_READONLY } else { 0 },
            ..Default::default()
        })
    }
    fn GetSelection(
        &self,
        _ec: u32,
        _index: u32,
        _count: u32,
        _selection: *mut TF_SELECTION,
        _fetched: *mut u32,
    ) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn SetSelection(&self, _ec: u32, _count: u32, _selection: *const TF_SELECTION) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn GetStart(&self, _ec: u32) -> Result<ITfRange> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn GetEnd(&self, _ec: u32) -> Result<ITfRange> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn GetActiveView(&self) -> Result<ITfContextView> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn EnumViews(&self) -> Result<IEnumTfContextViews> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn GetProperty(&self, _guid: *const GUID) -> Result<ITfProperty> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn GetAppProperty(&self, _guid: *const GUID) -> Result<ITfReadOnlyProperty> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn TrackProperties(
        &self,
        _properties: *const *const GUID,
        _count: u32,
        _app: *const *const GUID,
        _app_count: u32,
    ) -> Result<ITfReadOnlyProperty> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn EnumProperties(&self) -> Result<IEnumTfProperties> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn CreateRangeBackup(&self, _ec: u32, _range: Ref<ITfRange>) -> Result<ITfRangeBackup> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
}

pub(crate) fn host(mode: u8, readonly: bool) -> Shared {
    let host = Host::new().unwrap();
    *host.context.borrow_mut() = Some(FaultContext { mode, readonly }.into());
    host.engine.borrow_mut().handle(InputEvent::Activate);
    host
}

#[test]
fn rejected_sync_lock_preserves_core_queue_and_original_key() {
    for mode in [0, 1] {
        let host = host(mode, false);
        let before = host.engine.borrow().frame();
        assert!(!host.key(Key::Char('n')).unwrap());
        assert_eq!(before, host.engine.borrow().frame());
        assert!(host.queue.borrow().is_empty());
        assert!(!host.scheduled.get());
        assert!(!host.quarantined.get());
    }
}

#[test]
fn readonly_write_callback_does_not_consume_or_mutate_core() {
    let host = host(2, true);
    let before = host.engine.borrow().frame();
    assert!(!host.key(Key::Char('n')).unwrap());
    assert_eq!(before, host.engine.borrow().frame());
    assert!(host.queue.borrow().is_empty());
}

#[test]
fn missing_input_scope_fails_closed_without_consuming_key() {
    let host = host(2, false);
    let before = host.engine.borrow().frame();
    assert!(!host.key(Key::Char('n')).unwrap());
    assert_eq!(before, host.engine.borrow().frame());
    assert!(!host.quarantined.get());
}

#[test]
fn late_edit_does_not_clear_new_epoch_queue_or_schedule() {
    let host = host(0, false);
    let context = host.context.borrow().clone().unwrap();
    let old: ITfEditSession = Edit {
        host: host.clone(),
        epoch: host.epoch.get(),
        context,
        operation: 1,
    }
    .into();
    host.invalidate().unwrap();
    host.engine.borrow_mut().handle(InputEvent::Activate);
    host.queue.borrow_mut().push_back(Operation::Cancel);
    host.scheduled.set(true);
    let before = host.engine.borrow().frame();
    // 安全：直接触发已失效回调，验证其在访问宿主文本之前被拒绝。
    unsafe {
        old.DoEditSession(7).unwrap();
    }
    assert_eq!(before, host.engine.borrow().frame());
    assert_eq!(host.queue.borrow().len(), 1);
    assert!(host.scheduled.get());
}

#[test]
fn rejected_candidate_lock_keeps_revision_text_and_candidates_for_retry() {
    let host = host(1, false);
    host.engine
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char('n')));
    let frame = host
        .engine
        .borrow_mut()
        .handle(InputEvent::Key(Key::Char('i')))
        .frame;
    let selected = frame.candidates[0].id.clone();
    assert!(host.select(frame.revision, selected).is_err());
    assert_eq!(frame, host.engine.borrow().frame());
    assert!(host.queue.borrow().is_empty());
    assert!(!host.scheduled.get());
}

#[test]
fn expired_layout_callback_quarantines_without_running_queued_operations() {
    let host = host(0, false);
    let context = host.context.borrow().clone().unwrap();
    *host.pending_layout.borrow_mut() = Some((8, Instant::now() - Duration::from_secs(1)));
    host.scheduled.set(true);
    host.queue.borrow_mut().push_back(Operation::Cancel);
    let before = host.engine.borrow().frame();
    let edit: ITfEditSession = Edit {
        host: host.clone(),
        epoch: host.epoch.get(),
        context,
        operation: 8,
    }
    .into();
    // 安全：过期回调不得触及上下文，只转入显式隔离状态。
    assert!(unsafe { edit.DoEditSession(7) }.is_err());
    assert_eq!(before, host.engine.borrow().frame());
    assert!(host.quarantined.get());
    assert_eq!(host.queue.borrow().len(), 1);
}

#[test]
fn duplicate_layout_callback_is_not_a_second_dispatch() {
    let host = host(0, false);
    let context = host.context.borrow().clone().unwrap();
    *host.pending_layout.borrow_mut() = Some((9, Instant::now()));
    let edit: ITfEditSession = Edit {
        host: host.clone(),
        epoch: host.epoch.get(),
        context,
        operation: 9,
    }
    .into();
    // 安全：空布局队列首次回调完成，重复通知不能清新排队操作。
    unsafe {
        edit.DoEditSession(7).unwrap();
    }
    host.queue.borrow_mut().push_back(Operation::Cancel);
    unsafe {
        edit.DoEditSession(7).unwrap();
    }
    assert_eq!(host.queue.borrow().len(), 1);
}

#[test]
fn sync_callback_object_is_used_once_even_if_first_scope_check_rejects() {
    let host = host(2, false);
    let context = host.context.borrow().clone().unwrap();
    let edit: ITfEditSession = KeyEdit {
        host: host.clone(),
        epoch: host.epoch.get(),
        context,
        action: Operation::Key(Key::Char('n')),
        executed: Rc::new(Cell::new(false)),
        called: Rc::new(Cell::new(false)),
    }
    .into();
    // 安全：首次缺 scope 返回失败；同一回调重入/迟到再次派发必须无操作成功返回。
    assert!(unsafe { edit.DoEditSession(7) }.is_err());
    let before = host.engine.borrow().frame();
    unsafe {
        edit.DoEditSession(7).unwrap();
    }
    assert_eq!(before, host.engine.borrow().frame());
    assert!(host.queue.borrow().is_empty());
}

#[test]
fn reentrant_candidate_abort_is_queued_even_while_rendering() {
    let host = host(0, false);
    host.scheduled.set(true);
    host.cancel().unwrap();
    assert!(matches!(
        host.queue.borrow().front(),
        Some(Operation::Cancel)
    ));
}

#[implement(ITfComposition, Agile = false)]
struct UnknownComposition {
    range_reads: Rc<Cell<usize>>,
    endings: Rc<Cell<usize>>,
}
impl ITfComposition_Impl for UnknownComposition_Impl {
    fn GetRange(&self) -> Result<ITfRange> {
        self.range_reads.set(self.range_reads.get() + 1);
        Err(Error::from_hresult(E_FAIL))
    }
    fn ShiftStart(&self, _ec: u32, _range: Ref<ITfRange>) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn ShiftEnd(&self, _ec: u32, _range: Ref<ITfRange>) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
    fn EndComposition(&self, _ec: u32) -> Result<()> {
        self.endings.set(self.endings.get() + 1);
        Ok(())
    }
}

#[test]
fn unknown_cleanup_never_obtains_or_erases_text_range() {
    let range_reads = Rc::new(Cell::new(0));
    let endings = Rc::new(Cell::new(0));
    let cleanup: ITfEditSession = Cleanup {
        context: None,
        composition: UnknownComposition {
            range_reads: range_reads.clone(),
            endings: endings.clone(),
        }
        .into(),
        erase: false,
        clear_attribute: false,
        called: Rc::new(Cell::new(false)),
        deadline: None,
        _lease: super::super::service::Lease::new(),
    }
    .into();
    // 安全：测试直接调用清理回调，不注册或激活任何系统服务。
    unsafe {
        cleanup.DoEditSession(7).unwrap();
        cleanup.DoEditSession(7).unwrap();
    }
    assert_eq!(range_reads.get(), 0);
    assert_eq!(endings.get(), 1);
}

#[test]
fn expired_async_cleanup_does_not_touch_or_end_old_composition() {
    let reads = Rc::new(Cell::new(0));
    let endings = Rc::new(Cell::new(0));
    let cleanup: ITfEditSession = Cleanup {
        context: None,
        composition: UnknownComposition {
            range_reads: reads.clone(),
            endings: endings.clone(),
        }
        .into(),
        erase: false,
        clear_attribute: false,
        called: Rc::new(Cell::new(false)),
        deadline: Some(Instant::now() - Duration::from_secs(1)),
        _lease: super::super::service::Lease::new(),
    }
    .into();
    // 安全：故障宿主交还超时旧回调，不能再触及宿主组合。
    assert!(unsafe { cleanup.DoEditSession(7) }.is_err());
    assert_eq!(reads.get(), 0);
    assert_eq!(endings.get(), 0);
}

#[test]
fn layout_queue_overflow_reports_failure_and_quarantines_without_dropping_owned_work() {
    let host = host(0, false);
    host.retry_layout.set(true);
    for _ in 0..QUEUE_LIMIT {
        host.queue.borrow_mut().push_back(Operation::Refresh);
    }
    let observer: ITfTextLayoutSink = LayoutObserver {
        host: Rc::downgrade(&host),
        epoch: host.epoch.get(),
        _lease: super::super::service::Lease::new(),
    }
    .into();
    let before = host.engine.borrow().frame();
    // 安全：仅注入本测试 COM 的布局通知，满队列不能静默丢已有操作。
    assert!(
        unsafe {
            observer.OnLayoutChange(host.context.borrow().as_ref().unwrap(), TF_LC_CHANGE, None)
        }
        .is_err()
    );
    assert_eq!(host.queue.borrow().len(), QUEUE_LIMIT);
    assert!(host.quarantined.get());
    assert_eq!(before, host.engine.borrow().frame());
}

#[test]
fn unknown_marker_is_consumed_even_without_composition() {
    let host = host(0, false);
    host.unknown_text.set(true);
    host.invalidate().unwrap();
    assert!(!host.unknown_text.get());
    assert!(!host.quarantined.get());
}

#[test]
fn focus_loss_during_uncertain_commit_only_ends_old_composition() {
    let host = host(3, false);
    let reads = Rc::new(Cell::new(0));
    let endings = Rc::new(Cell::new(0));
    *host.composition.borrow_mut() = Some(
        UnknownComposition {
            range_reads: reads.clone(),
            endings: endings.clone(),
        }
        .into(),
    );
    host.unknown_text.set(true);
    host.invalidate().unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(endings.get(), 1);
    assert!(host.composition.borrow().is_none());
    assert!(host.context.borrow().is_none());
    assert!(!host.unknown_text.get());
}

pub(crate) fn sentence_host(mode: u8, readonly: bool) -> Shared {
    // 仅为组件组合/页面映射构造的原创研发fixture，不是正式语言gold。
    const WORDS: &str = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\nwo\two\t我\t\tunknown\t\tcloudleaf:windows-round14-fixture\two\tMIT\nzhengzai\tzheng zai\t正在\t\tunknown\t\tcloudleaf:windows-round14-fixture\tzhengzai\tMIT\nkaifa\tkai fa\t开发\t\tunknown\t\tcloudleaf:windows-round14-fixture\tkaifa\tMIT\nyi\tyi\t一\t\tunknown\t\tcloudleaf:windows-round14-fixture\tyi\tMIT\nkuan\tkuan\t款\t\tunknown\t\tcloudleaf:windows-round14-fixture\tkuan\tMIT\nzhongwen\tzhong wen\t中文\t\tunknown\t\tcloudleaf:windows-round14-fixture\tzhongwen\tMIT\nshurufa\tshu ru fa\t输入法\t\tunknown\t\tcloudleaf:windows-round14-fixture\tshurufa\tMIT\nni0\tni\t你\t\tunknown\t\tcloudleaf:windows-round14-fixture\tni0\tMIT\nni1\tni\t倪\t\tunknown\t\tcloudleaf:windows-round14-fixture\tni1\tMIT\nni2\tni\t呢\t\tunknown\t\tcloudleaf:windows-round14-fixture\tni2\tMIT\nni3\tni\t尼\t\tunknown\t\tcloudleaf:windows-round14-fixture\tni3\tMIT\nni4\tni\t泥\t\tunknown\t\tcloudleaf:windows-round14-fixture\tni4\tMIT\nhao\thao\t好\t\tunknown\t\tcloudleaf:windows-round14-fixture\thao\tMIT\n";
    const WORDS_SHA256: &str = "a9bf9026e0a58a2e6dfbbbe5b313b745d6c85e5e9f8f9f2f2fa04215b384a7f6";
    let snapshot = Arc::new(SearchSnapshot::from_verified_tsv(WORDS, WORDS_SHA256).unwrap());
    let host = Host::with_search(
        snapshot,
        cloudleaf_search::Config {
            method: cloudleaf_search::Method::PositionDag,
            ranker: cloudleaf_search::Ranker::Structural,
            output_k: 5,
            ..cloudleaf_search::Config::default()
        },
        InputConfig {
            page_size: 2,
            max_candidates: 5,
        },
        false,
    )
    .unwrap();
    *host.context.borrow_mut() = Some(FaultContext { mode, readonly }.into());
    host.engine.borrow_mut().handle(InputEvent::Activate);
    host.projection.borrow_mut().handle(InputEvent::Activate);
    host
}

pub(crate) fn language_host() -> Shared {
    language_host_kind(false)
}

pub(crate) fn character_host() -> Shared {
    language_host_kind(true)
}

fn language_host_kind(character: bool) -> Shared {
    // 原创组件数据只验证实际Host和语言配置，不构成人工gold。
    const WORDS: &str = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\na\tma\t甲\t\tunknown\t\tfixture\ta\tMIT\nb\tma\t乙\t\tunknown\t\tfixture\tb\tMIT\nc\tna\t丙\t\tunknown\t\tfixture\tc\tMIT\n";
    const MODEL: &str = "# cloudleaf-language-v1\nlexicon_sha256\t1b17bd61d0012078be97202bb09f50ef47544e0f704b96cde05d11990e9fd9cb\nsource_sha256\taaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tstable-ids\nusage\tmechanical\nkind\tlexical\ntraining_split\ttrain\nprevious\tnext\tcount\n<lexical>\ta\t1\n<lexical>\tb\t100\n";
    let snapshot = Arc::new(
        SearchSnapshot::from_verified_tsv(
            WORDS,
            "1b17bd61d0012078be97202bb09f50ef47544e0f704b96cde05d11990e9fd9cb",
        )
        .unwrap(),
    );
    const CHARACTER_MODEL: &str = "# cloudleaf-language-v1\nlexicon_sha256\t1b17bd61d0012078be97202bb09f50ef47544e0f704b96cde05d11990e9fd9cb\nsource_sha256\taaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsource_id\tmechanical\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\tcharacter_bigram\ntraining_split\ttrain\nprevious\tnext\tcount\n<bos>\t甲\t1\n<bos>\t乙\t100\n甲\t<eos>\t1\n乙\t<eos>\t100\n";
    let language = Arc::new(
        cloudleaf_input::LanguageSnapshot::from_verified_tsv(
            if character { CHARACTER_MODEL } else { MODEL },
            if character {
                "c4b68be440707480477542527e608f092161a88d3a63f17e6725be0bd4ee369c"
            } else {
                "690e01bac9f53c9936cb8d651cedebf065b0cf3acbe8d29b0948d6bfecad4222"
            },
            &snapshot,
        )
        .unwrap(),
    );
    let host = Host::with_language(
        snapshot,
        cloudleaf_search::Config {
            method: if character {
                cloudleaf_search::Method::ExactDag
            } else {
                cloudleaf_search::Method::PositionDag
            },
            ranker: if character {
                cloudleaf_search::Ranker::CharacterBigram
            } else {
                cloudleaf_search::Ranker::Lexical
            },
            ..cloudleaf_search::Config::default()
        },
        language,
        InputConfig::default(),
        false,
    )
    .unwrap();
    host.engine.borrow_mut().handle(InputEvent::Activate);
    host.projection.borrow_mut().handle(InputEvent::Activate);
    host
}
