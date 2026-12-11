//! TSF 组合文本显示属性提供者与编辑会话属性应用；不依赖活动输入会话。
use super::{boundary, service::Lease};
use std::cell::Cell;
use windows::Win32::{
    Foundation::{E_INVALIDARG, E_POINTER, S_FALSE},
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        Variant::VARIANT,
    },
    UI::TextServices::*,
};
use windows_core::{BSTR, Error, GUID, Result, implement};

/// 云笺活动组合文本显示属性 GUID。
pub const INPUT_ATTRIBUTE_ID: GUID = GUID::from_u128(0x6fe409b0_af3e_4b99_9631_278ca331fe2d);

/// 返回标准输入组合态默认显示属性（虚线下划线、沿用系统前/背景色）。
pub fn default_input_attribute() -> TF_DISPLAYATTRIBUTE {
    TF_DISPLAYATTRIBUTE {
        crText: TF_DA_COLOR {
            r#type: TF_CT_NONE,
            ..Default::default()
        },
        crBk: TF_DA_COLOR {
            r#type: TF_CT_NONE,
            ..Default::default()
        },
        lsStyle: TF_LS_DOT,
        fBoldLine: false.into(),
        crLine: TF_DA_COLOR {
            r#type: TF_CT_NONE,
            ..Default::default()
        },
        bAttr: TF_ATTR_INPUT,
    }
}

#[implement(ITfDisplayAttributeInfo, Agile = false)]
struct InputAttributeInfo {
    value: Cell<TF_DISPLAYATTRIBUTE>,
    _lease: Lease,
}

impl InputAttributeInfo {
    fn create() -> ITfDisplayAttributeInfo {
        Self {
            value: Cell::new(default_input_attribute()),
            _lease: Lease::new(),
        }
        .into()
    }
}

impl ITfDisplayAttributeInfo_Impl for InputAttributeInfo_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        boundary(|| Ok(INPUT_ATTRIBUTE_ID))
    }

    fn GetDescription(&self) -> Result<BSTR> {
        boundary(|| Ok(BSTR::from("云笺输入组合")))
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        boundary(|| {
            if pda.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            // 安全：TSF 调用方提供非空可写结果槽，仅写入按值复制的显示属性。
            unsafe {
                pda.write(self.value.get());
            }
            Ok(())
        })
    }

    fn SetAttributeInfo(&self, pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        boundary(|| {
            if pda.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            // 安全：调用方按 COM 契约传入有效只读指针。
            let next = unsafe { *pda };
            self.value.set(next);
            Ok(())
        })
    }

    fn Reset(&self) -> Result<()> {
        boundary(|| {
            self.value.set(default_input_attribute());
            Ok(())
        })
    }
}

#[implement(IEnumTfDisplayAttributeInfo, Agile = false)]
struct AttributeEnumerator {
    index: Cell<usize>,
    _lease: Lease,
}

impl AttributeEnumerator {
    fn at(index: usize) -> IEnumTfDisplayAttributeInfo {
        Self {
            index: Cell::new(index.min(1)),
            _lease: Lease::new(),
        }
        .into()
    }
}

impl IEnumTfDisplayAttributeInfo_Impl for AttributeEnumerator_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        boundary(|| Ok(AttributeEnumerator::at(self.index.get())))
    }

    fn Next(
        &self,
        ulcount: u32,
        rginfo: *mut Option<ITfDisplayAttributeInfo>,
        pcfetched: *mut u32,
    ) -> Result<()> {
        boundary(|| {
            if ulcount > 0 && rginfo.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            if ulcount > 1 && pcfetched.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            let mut fetched = 0u32;
            if ulcount > 0 && self.index.get() == 0 {
                // 安全：rginfo 非空且至少有 ulcount >= 1 个可写槽位。
                unsafe {
                    rginfo.write(Some(InputAttributeInfo::create()));
                }
                self.index.set(1);
                fetched = 1;
            }
            if !pcfetched.is_null() {
                // 安全：pcfetched 非空由调用方提供。
                unsafe {
                    pcfetched.write(fetched);
                }
            }
            if fetched == ulcount {
                Ok(())
            } else {
                Err(Error::from_hresult(S_FALSE))
            }
        })
    }

    fn Reset(&self) -> Result<()> {
        boundary(|| {
            self.index.set(0);
            Ok(())
        })
    }

    fn Skip(&self, ulcount: u32) -> Result<()> {
        boundary(|| {
            let remaining = 1usize.saturating_sub(self.index.get());
            let advance = (ulcount as usize).min(remaining);
            self.index.set(self.index.get() + advance);
            if ulcount as usize <= remaining {
                Ok(())
            } else {
                Err(Error::from_hresult(S_FALSE))
            }
        })
    }
}

/// 枚举本服务公开的显示属性对象，不要求先激活输入服务。
pub(crate) fn enumerate() -> IEnumTfDisplayAttributeInfo {
    AttributeEnumerator::at(0)
}

/// 按 GUID 返回显示属性对象，未知 GUID 返回 E_INVALIDARG。
pub(crate) fn get(guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
    if guid.is_null() {
        return Err(Error::from_hresult(E_POINTER));
    }
    // 安全：调用方传入非空 GUID 指针，仅按值读取。
    if unsafe { *guid } == INPUT_ATTRIBUTE_ID {
        Ok(InputAttributeInfo::create())
    } else {
        Err(Error::from_hresult(E_INVALIDARG))
    }
}

/// 向系统类别管理器注册显示属性 GUID 以获取 TfGuidAtom；不可用时返回 None 安全降级。
pub(crate) fn register_atom() -> Option<u32> {
    // 安全：在调用方已初始化的 COM apartment 中查询系统类，失败直接降级。
    let manager: ITfCategoryMgr =
        unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER).ok()? };
    let atom = unsafe { manager.RegisterGUID(&INPUT_ATTRIBUTE_ID).ok()? };
    (atom != 0).then_some(atom)
}

/// 在有效读写编辑锁内给组合 range 写入显示属性；宿主不支持时静默降级不阻断输入。
pub(crate) fn apply_to_range(context: &ITfContext, ec: u32, range: &ITfRange, atom: Option<u32>) {
    let Some(atom) = atom else {
        return;
    };
    let variant = VARIANT::from(atom as i32);
    // 安全：仅在有效编辑锁内操作当前组合 range，任何错误均降级忽略。
    unsafe {
        if let Ok(property) = context.GetProperty(&GUID_PROP_ATTRIBUTE) {
            let _ = property.SetValue(ec, range, &variant);
        }
    }
}

/// 在提交或撤销组合前清除显示属性；宿主不支持时静默降级。
pub(crate) fn clear_from_range(context: &ITfContext, ec: u32, range: &ITfRange) {
    // 安全：仅在有效编辑锁内清理本组合属性，任何错误均降级忽略。
    unsafe {
        if let Ok(property) = context.GetProperty(&GUID_PROP_ATTRIBUTE) {
            let _ = property.Clear(ec, range);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{
        SERVICE_ID,
        service::{DllCanUnloadNow, DllGetClassObject},
        session::Host,
    };
    use cloudleaf_types::Key;
    use std::cell::RefCell;
    use std::rc::Rc;
    use windows::Win32::{
        Foundation::{E_FAIL, E_NOTIMPL, S_OK},
        System::Com::IClassFactory,
    };
    use windows_core::{BOOL, HRESULT, Interface, OutRef, Ref};

    #[test]
    fn provider_is_queryable_before_activate_and_enumerates_input_attribute() {
        let mut factory_raw = std::ptr::null_mut();
        assert_eq!(
            unsafe { DllGetClassObject(&SERVICE_ID, &IClassFactory::IID, &mut factory_raw) },
            S_OK
        );
        let factory: IClassFactory = unsafe { IClassFactory::from_raw(factory_raw) };
        let provider: ITfDisplayAttributeProvider =
            unsafe { factory.CreateInstance(None) }.expect("类工厂必须暴露显示属性提供者");
        drop(factory);
        // 尚未调用 ITfTextInputProcessor::Activate 即可直接查询与枚举属性。
        let info = unsafe { provider.GetDisplayAttributeInfo(&INPUT_ATTRIBUTE_ID) }.unwrap();
        assert_eq!(unsafe { info.GetGUID() }.unwrap(), INPUT_ATTRIBUTE_ID);
        assert_eq!(
            unsafe { info.GetDescription() }.unwrap().to_string(),
            "云笺输入组合"
        );
        let mut attr = TF_DISPLAYATTRIBUTE::default();
        unsafe { info.GetAttributeInfo(&mut attr) }.unwrap();
        assert_eq!(attr.lsStyle, TF_LS_DOT);
        assert_eq!(attr.bAttr, TF_ATTR_INPUT);
        assert_eq!(attr.crText.r#type, TF_CT_NONE);
        assert_eq!(attr.crBk.r#type, TF_CT_NONE);

        // 修改后再 Reset 必须恢复默认属性。
        let mut custom = attr;
        custom.lsStyle = TF_LS_SOLID;
        custom.fBoldLine = true.into();
        unsafe { info.SetAttributeInfo(&custom) }.unwrap();
        let mut updated = TF_DISPLAYATTRIBUTE::default();
        unsafe { info.GetAttributeInfo(&mut updated) }.unwrap();
        assert_eq!(updated.lsStyle, TF_LS_SOLID);
        assert!(updated.fBoldLine.as_bool());
        unsafe { info.Reset() }.unwrap();
        unsafe { info.GetAttributeInfo(&mut updated) }.unwrap();
        assert_eq!(updated.lsStyle, TF_LS_DOT);
        assert!(!updated.fBoldLine.as_bool());

        // 未知 GUID 必须返回 E_INVALIDARG，空指针返回 E_POINTER。
        let unknown = GUID::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        assert_eq!(
            unsafe { provider.GetDisplayAttributeInfo(&unknown) }
                .unwrap_err()
                .code(),
            E_INVALIDARG
        );
        assert_eq!(
            unsafe { provider.GetDisplayAttributeInfo(std::ptr::null()) }
                .unwrap_err()
                .code(),
            E_POINTER
        );

        // 枚举器：通过 COM 原始虚表核对精确 S_OK / S_FALSE，并验证 Next / Clone / Skip / Reset。
        let enumerator = unsafe { provider.EnumDisplayAttributeInfo() }.unwrap();
        let cloned = unsafe { enumerator.Clone() }.unwrap();
        let mut slots: [Option<ITfDisplayAttributeInfo>; 2] = [None, None];
        let mut fetched = 99;
        let hr = unsafe {
            (enumerator.vtable().Next)(
                enumerator.as_raw(),
                slots.len() as u32,
                slots.as_mut_ptr().cast(),
                &mut fetched,
            )
        };
        assert_eq!(hr, S_FALSE);
        assert_eq!(fetched, 1);
        assert_eq!(
            unsafe { slots[0].as_ref().unwrap().GetGUID() }.unwrap(),
            INPUT_ATTRIBUTE_ID
        );
        assert!(slots[1].is_none());

        // 耗尽后再次 Next 返回 0 与 S_FALSE，Reset 后可再次以 S_OK 读取 1 项。
        let mut single: [Option<ITfDisplayAttributeInfo>; 1] = [None];
        let mut count = 99;
        let hr = unsafe {
            (enumerator.vtable().Next)(
                enumerator.as_raw(),
                1,
                single.as_mut_ptr().cast(),
                &mut count,
            )
        };
        assert_eq!(hr, S_FALSE);
        assert_eq!(count, 0);
        unsafe { enumerator.Reset() }.unwrap();
        let hr = unsafe {
            (enumerator.vtable().Next)(
                enumerator.as_raw(),
                1,
                single.as_mut_ptr().cast(),
                &mut count,
            )
        };
        assert_eq!(hr, S_OK);
        assert_eq!(count, 1);

        // Clone 仍停留在起始位置，Skip(1) 返回 S_OK，再次 Skip(1) 返回 S_FALSE。
        let hr = unsafe { (cloned.vtable().Skip)(cloned.as_raw(), 1) };
        assert_eq!(hr, S_OK);
        let hr = unsafe { (cloned.vtable().Skip)(cloned.as_raw(), 1) };
        assert_eq!(hr, S_FALSE);

        // 只要存在属性或枚举器 COM 对象，DllCanUnloadNow 必须返回 S_FALSE。
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        drop(single);
        drop(slots);
        drop(cloned);
        drop(enumerator);
        drop(info);
        drop(provider);
    }

    #[derive(Default)]
    struct AttrDoc {
        text: RefCell<String>,
        selection: Cell<(usize, usize)>,
        composition_span: Cell<Option<(usize, usize)>>,
        applied_atoms: RefCell<Vec<(usize, usize, i32)>>,
        cleared_spans: RefCell<Vec<(usize, usize)>>,
        last_sink: RefCell<Option<ITfCompositionSink>>,
        last_comp: RefCell<Option<ITfComposition>>,
        reject_property: Cell<bool>,
        fail_set_value: Cell<bool>,
    }

    #[implement(ITfRange, Agile = false)]
    struct AttrRange {
        doc: Rc<AttrDoc>,
        start: Cell<usize>,
        end: Cell<usize>,
    }

    impl ITfRange_Impl for AttrRange_Impl {
        fn GetText(
            &self,
            _ec: u32,
            _flags: u32,
            text: windows_core::PWSTR,
            max: u32,
            fetched: *mut u32,
        ) -> Result<()> {
            let full: Vec<u16> = self.doc.text.borrow().encode_utf16().collect();
            let s = self.start.get().min(full.len());
            let e = self.end.get().min(full.len()).max(s);
            let slice = &full[s..e];
            let count = slice.len().min(max as usize);
            unsafe {
                std::ptr::copy_nonoverlapping(slice.as_ptr(), text.0, count);
                if !fetched.is_null() {
                    *fetched = count as u32;
                }
            }
            Ok(())
        }
        fn SetText(
            &self,
            _ec: u32,
            _flags: u32,
            text: &windows_core::PCWSTR,
            len: i32,
        ) -> Result<()> {
            let slice = if len <= 0 || text.is_null() {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(text.0, len as usize) }
            };
            let replacement = String::from_utf16(slice).map_err(|_| Error::from_hresult(E_FAIL))?;
            let mut units: Vec<u16> = self.doc.text.borrow().encode_utf16().collect();
            let s = self.start.get().min(units.len());
            let e = self.end.get().min(units.len()).max(s);
            let rep_u16: Vec<u16> = replacement.encode_utf16().collect();
            units.splice(s..e, rep_u16.iter().copied());
            *self.doc.text.borrow_mut() =
                String::from_utf16(&units).map_err(|_| Error::from_hresult(E_FAIL))?;
            self.end.set(s + rep_u16.len());
            if self.doc.composition_span.get().is_some() {
                self.doc.composition_span.set(Some((s, self.end.get())));
            }
            Ok(())
        }
        fn GetFormattedText(&self, _ec: u32) -> Result<windows::Win32::System::Com::IDataObject> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetEmbedded(
            &self,
            _ec: u32,
            _guid: *const GUID,
            _iid: *const GUID,
        ) -> Result<windows_core::IUnknown> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn InsertEmbedded(
            &self,
            _ec: u32,
            _flags: u32,
            _obj: Ref<windows::Win32::System::Com::IDataObject>,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn ShiftStart(
            &self,
            _ec: u32,
            delta: i32,
            shifted: *mut i32,
            _halt: *const TF_HALTCOND,
        ) -> Result<()> {
            let units_len = self.doc.text.borrow().encode_utf16().count();
            let before = self.start.get() as isize;
            let after = (before + delta as isize).clamp(0, units_len as isize);
            self.start.set(after as usize);
            if self.end.get() < self.start.get() {
                self.end.set(self.start.get());
            }
            unsafe {
                if !shifted.is_null() {
                    *shifted = (after - before) as i32;
                }
            }
            Ok(())
        }
        fn ShiftEnd(
            &self,
            _ec: u32,
            delta: i32,
            shifted: *mut i32,
            _halt: *const TF_HALTCOND,
        ) -> Result<()> {
            let units_len = self.doc.text.borrow().encode_utf16().count();
            let before = self.end.get() as isize;
            let after = (before + delta as isize).clamp(0, units_len as isize);
            self.end.set(after as usize);
            if self.start.get() > self.end.get() {
                self.start.set(self.end.get());
            }
            unsafe {
                if !shifted.is_null() {
                    *shifted = (after - before) as i32;
                }
            }
            Ok(())
        }
        fn ShiftStartToRange(&self, _ec: u32, _range: Ref<ITfRange>, _pos: TfAnchor) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn ShiftEndToRange(&self, _ec: u32, _range: Ref<ITfRange>, _pos: TfAnchor) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn ShiftStartRegion(&self, _ec: u32, _dir: TfShiftDir) -> Result<BOOL> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn ShiftEndRegion(&self, _ec: u32, _dir: TfShiftDir) -> Result<BOOL> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn IsEmpty(&self, _ec: u32) -> Result<BOOL> {
            Ok((self.start.get() == self.end.get()).into())
        }
        fn Collapse(&self, _ec: u32, pos: TfAnchor) -> Result<()> {
            if pos == TF_ANCHOR_START {
                self.end.set(self.start.get());
            } else {
                self.start.set(self.end.get());
            }
            Ok(())
        }
        fn IsEqualStart(&self, _ec: u32, _with: Ref<ITfRange>, _pos: TfAnchor) -> Result<BOOL> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn IsEqualEnd(&self, _ec: u32, _with: Ref<ITfRange>, _pos: TfAnchor) -> Result<BOOL> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn CompareStart(&self, _ec: u32, _with: Ref<ITfRange>, _pos: TfAnchor) -> Result<i32> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn CompareEnd(&self, _ec: u32, _with: Ref<ITfRange>, _pos: TfAnchor) -> Result<i32> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn AdjustForInsert(&self, _ec: u32, _cch: u32) -> Result<BOOL> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetGravity(&self, _start: *mut TfGravity, _end: *mut TfGravity) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn SetGravity(&self, _ec: u32, _start: TfGravity, _end: TfGravity) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn Clone(&self) -> Result<ITfRange> {
            Ok(AttrRange {
                doc: self.doc.clone(),
                start: Cell::new(self.start.get()),
                end: Cell::new(self.end.get()),
            }
            .into())
        }
        fn GetContext(&self) -> Result<ITfContext> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }

    #[implement(ITfProperty, ITfReadOnlyProperty, Agile = false)]
    struct AttrProperty {
        doc: Rc<AttrDoc>,
    }

    impl ITfReadOnlyProperty_Impl for AttrProperty_Impl {
        fn GetType(&self) -> Result<GUID> {
            Ok(GUID_PROP_ATTRIBUTE)
        }
        fn EnumRanges(
            &self,
            _ec: u32,
            _ppenum: OutRef<IEnumTfRanges>,
            _range: Ref<ITfRange>,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetValue(&self, _ec: u32, _range: Ref<ITfRange>) -> Result<VARIANT> {
            Ok(VARIANT::default())
        }
        fn GetContext(&self) -> Result<ITfContext> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }

    impl ITfProperty_Impl for AttrProperty_Impl {
        fn FindRange(
            &self,
            _ec: u32,
            _range: Ref<ITfRange>,
            _out: OutRef<ITfRange>,
            _pos: TfAnchor,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn SetValueStore(
            &self,
            _ec: u32,
            _range: Ref<ITfRange>,
            _store: Ref<ITfPropertyStore>,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn SetValue(&self, _ec: u32, _range: Ref<ITfRange>, value: *const VARIANT) -> Result<()> {
            if self.doc.fail_set_value.get() {
                return Err(Error::from_hresult(E_FAIL));
            }
            let atom =
                i32::try_from(unsafe { &*value }).map_err(|_| Error::from_hresult(E_FAIL))?;
            let span = self.doc.composition_span.get().unwrap_or((0, 0));
            self.doc
                .applied_atoms
                .borrow_mut()
                .push((span.0, span.1, atom));
            Ok(())
        }
        fn Clear(&self, _ec: u32, _range: Ref<ITfRange>) -> Result<()> {
            let span = self.doc.composition_span.get().unwrap_or((0, 0));
            self.doc.cleared_spans.borrow_mut().push(span);
            Ok(())
        }
    }

    #[implement(ITfReadOnlyProperty, Agile = false)]
    struct EmptyScope;
    impl ITfReadOnlyProperty_Impl for EmptyScope_Impl {
        fn GetType(&self) -> Result<GUID> {
            Ok(GUID_PROP_INPUTSCOPE)
        }
        fn EnumRanges(
            &self,
            _ec: u32,
            _ppenum: OutRef<IEnumTfRanges>,
            _range: Ref<ITfRange>,
        ) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetValue(&self, _ec: u32, _range: Ref<ITfRange>) -> Result<VARIANT> {
            Ok(VARIANT::default())
        }
        fn GetContext(&self) -> Result<ITfContext> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }

    #[implement(ITfComposition, Agile = false)]
    struct AttrComposition {
        doc: Rc<AttrDoc>,
        range: ITfRange,
    }
    impl ITfComposition_Impl for AttrComposition_Impl {
        fn GetRange(&self) -> Result<ITfRange> {
            Ok(self.range.clone())
        }
        fn ShiftStart(&self, _ec: u32, _new: Ref<ITfRange>) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn ShiftEnd(&self, _ec: u32, _new: Ref<ITfRange>) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn EndComposition(&self, _ec: u32) -> Result<()> {
            self.doc.composition_span.set(None);
            Ok(())
        }
    }

    #[implement(ITfContext, ITfContextComposition, ITfSource, Agile = false)]
    struct AttrContext {
        doc: Rc<AttrDoc>,
        next_cookie: Cell<u32>,
    }

    impl AttrContext {
        fn create(doc: Rc<AttrDoc>) -> ITfContext {
            Self {
                doc,
                next_cookie: Cell::new(1),
            }
            .into()
        }
    }

    impl ITfSource_Impl for AttrContext_Impl {
        fn AdviseSink(
            &self,
            _riid: *const GUID,
            _punk: Ref<windows_core::IUnknown>,
        ) -> Result<u32> {
            let cookie = self.next_cookie.get();
            self.next_cookie.set(cookie + 1);
            Ok(cookie)
        }
        fn UnadviseSink(&self, _cookie: u32) -> Result<()> {
            Ok(())
        }
    }

    impl ITfContext_Impl for AttrContext_Impl {
        fn RequestEditSession(
            &self,
            _tid: u32,
            edit: Ref<ITfEditSession>,
            _flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
        ) -> Result<HRESULT> {
            Ok(unsafe { edit.as_ref().unwrap().DoEditSession(11) }
                .map_or_else(|e| e.code(), |_| S_OK))
        }
        fn InWriteSession(&self, _tid: u32) -> Result<BOOL> {
            Ok(false.into())
        }
        fn GetStatus(&self) -> Result<TS_STATUS> {
            Ok(TS_STATUS::default())
        }
        fn GetSelection(
            &self,
            _ec: u32,
            _index: u32,
            count: u32,
            selection: *mut TF_SELECTION,
            fetched: *mut u32,
        ) -> Result<()> {
            if count == 0 || selection.is_null() {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            let (s, e) = self.doc.selection.get();
            let range: ITfRange = AttrRange {
                doc: self.doc.clone(),
                start: Cell::new(s),
                end: Cell::new(e),
            }
            .into();
            unsafe {
                selection.write(TF_SELECTION {
                    range: std::mem::ManuallyDrop::new(Some(range)),
                    style: TF_SELECTIONSTYLE::default(),
                });
                if !fetched.is_null() {
                    *fetched = 1;
                }
            }
            Ok(())
        }
        fn SetSelection(
            &self,
            _ec: u32,
            count: u32,
            _selection: *const TF_SELECTION,
        ) -> Result<()> {
            assert_eq!(count, 1);
            Ok(())
        }
        fn GetStart(&self, _ec: u32) -> Result<ITfRange> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetEnd(&self, _ec: u32) -> Result<ITfRange> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetActiveView(&self) -> Result<ITfContextView> {
            Err(Error::from_hresult(TS_E_NOLAYOUT))
        }
        fn EnumViews(&self) -> Result<IEnumTfContextViews> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn GetProperty(&self, guid: *const GUID) -> Result<ITfProperty> {
            if self.doc.reject_property.get()
                || guid.is_null()
                || unsafe { *guid } != GUID_PROP_ATTRIBUTE
            {
                return Err(Error::from_hresult(E_NOTIMPL));
            }
            Ok(AttrProperty {
                doc: self.doc.clone(),
            }
            .into())
        }
        fn GetAppProperty(&self, _guid: *const GUID) -> Result<ITfReadOnlyProperty> {
            Ok(EmptyScope.into())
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

    impl ITfContextComposition_Impl for AttrContext_Impl {
        fn StartComposition(
            &self,
            _ec: u32,
            range: Ref<ITfRange>,
            sink: Ref<ITfCompositionSink>,
        ) -> Result<ITfComposition> {
            let (s, e) = self.doc.selection.get();
            self.doc.composition_span.set(Some((s, e)));
            let comp: ITfComposition = AttrComposition {
                doc: self.doc.clone(),
                range: range.as_ref().unwrap().clone(),
            }
            .into();
            *self.doc.last_sink.borrow_mut() = sink.as_ref().cloned();
            *self.doc.last_comp.borrow_mut() = Some(comp.clone());
            Ok(comp)
        }
        fn EnumCompositions(&self) -> Result<IEnumITfCompositionView> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn FindComposition(
            &self,
            _ec: u32,
            _range: Ref<ITfRange>,
        ) -> Result<IEnumITfCompositionView> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
        fn TakeOwnership(
            &self,
            _ec: u32,
            _comp: Ref<ITfCompositionView>,
            _sink: Ref<ITfCompositionSink>,
        ) -> Result<ITfComposition> {
            Err(Error::from_hresult(E_NOTIMPL))
        }
    }

    #[test]
    fn composition_applies_updates_and_clears_display_attribute_across_commit_and_focus_switch() {
        let doc = Rc::new(AttrDoc::default());
        let ctx = AttrContext::create(doc.clone());
        let host = Host::new().unwrap();
        host.display_attribute_atom.set(Some(42));
        host.focus(Some(ctx)).unwrap();

        // 连续输入 nihao，每次组合更新均应写入原子 42 且范围跟随增长。
        for ch in ['n', 'i', 'h', 'a', 'o'] {
            assert!(host.key(Key::Char(ch)).unwrap());
        }
        assert_eq!(*doc.text.borrow(), "nihao");
        assert_eq!(
            doc.applied_atoms.borrow().as_slice(),
            &[(0, 1, 42), (0, 2, 42), (0, 3, 42), (0, 4, 42), (0, 5, 42)]
        );
        assert!(doc.cleared_spans.borrow().is_empty());

        // 空格提交候选：提交前必须清除显示属性，且最终文档正文正确。
        assert!(host.key(Key::Space).unwrap());
        assert_eq!(*doc.text.borrow(), "你好");
        assert_eq!(doc.cleared_spans.borrow().len(), 1);
        assert!(doc.composition_span.get().is_none());
        assert!(!host.quarantined.get());

        // 第二次组合后发生焦点切换（失焦清理），必须清除显示属性并不污染新文档。
        let next_doc = Rc::new(AttrDoc::default());
        let next_ctx = AttrContext::create(next_doc.clone());
        doc.selection.set((2, 2));
        assert!(host.key(Key::Char('n')).unwrap());
        assert!(host.key(Key::Char('i')).unwrap());
        assert_eq!(doc.applied_atoms.borrow().last(), Some(&(2, 4, 42)));
        let old_sink = doc
            .last_sink
            .borrow()
            .clone()
            .expect("宿主已收到组合回调对象");
        let old_comp = doc.last_comp.borrow().clone().expect("宿主已收到组合对象");
        host.focus(Some(next_ctx)).unwrap();
        assert_eq!(doc.cleared_spans.borrow().len(), 2);
        assert!(next_doc.applied_atoms.borrow().is_empty());
        assert!(next_doc.text.borrow().is_empty());

        // 切走焦点后，旧组合的迟到 OnCompositionTerminated 回调不能清除或破坏新文档组合。
        assert!(host.key(Key::Char('n')).unwrap());
        assert_eq!(next_doc.applied_atoms.borrow().as_slice(), &[(0, 1, 42)]);
        unsafe { old_sink.OnCompositionTerminated(11, &old_comp) }.unwrap();
        assert!(next_doc.cleared_spans.borrow().is_empty());
        assert_eq!(*next_doc.text.borrow(), "n");

        // 当前活动组合收到外部 OnCompositionTerminated 时应释放当前显示属性并结束组合。
        let current_sink = next_doc
            .last_sink
            .borrow()
            .clone()
            .expect("新文档组合回调对象");
        let current_comp = next_doc.last_comp.borrow().clone().expect("新文档组合对象");
        unsafe { current_sink.OnCompositionTerminated(11, &current_comp) }.unwrap();
        assert_eq!(next_doc.cleared_spans.borrow().len(), 1);
        assert!(host.composition.borrow().is_none());
    }

    #[test]
    fn unsupported_display_attribute_property_degrades_safely_without_blocking_commit() {
        for (reject_property, fail_set_value) in [(true, false), (false, true)] {
            let doc = Rc::new(AttrDoc::default());
            doc.reject_property.set(reject_property);
            doc.fail_set_value.set(fail_set_value);
            let ctx = AttrContext::create(doc.clone());
            let host = Host::new().unwrap();
            host.display_attribute_atom.set(Some(99));
            host.focus(Some(ctx)).unwrap();

            for ch in ['n', 'i', 'h', 'a', 'o'] {
                assert!(host.key(Key::Char(ch)).unwrap());
            }
            assert!(host.key(Key::Space).unwrap());
            assert_eq!(*doc.text.borrow(), "你好");
            assert!(!host.quarantined.get());
        }
    }
}
