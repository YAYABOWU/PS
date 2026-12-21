//! Windows COM 晚期绑定（IDispatch）实现的 Photoshop 驱动。
//!
//! 不依赖类型库：所有成员都通过 `GetIDsOfNames` + `Invoke` 动态调用，
//! 与原 Python 版（win32com.client.dynamic）以及 PowerShell 版的行为一致。
//! 仅支持 Windows；非 Windows 平台编译时会得到一组返回错误的占位实现。

#![allow(non_snake_case)]

use crate::ps::{ComError, ComResult, PsDoc, PsHost, PsLayer, WebExport};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::mem::ManuallyDrop;
    use windows::core::{Interface, BSTR, GUID, IUnknown, PCWSTR, VARIANT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, CLSIDFromProgID, CLSCTX_SERVER,
        COINIT_APARTMENTTHREADED, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET,
        DISPATCH_PROPERTYPUT, DISPATCH_PROPERTYPUTREF, DISPPARAMS, EXCEPINFO, SAFEARRAY,
    };
    use windows::Win32::System::Ole::{
        GetActiveObject, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype,
    };

    const DISPID_PROPERTYPUT: i32 = -3;
    const VT_ARRAY: u16 = 0x2000;
    const VT_BYREF: u16 = 0x4000;
    const VT_VARIANT: u16 = 12;
    const VT_R8: u16 = 5;
    const VT_R4: u16 = 4;
    const VT_DISPATCH: u16 = 9;
    const DISP_E_BADPARAMCOUNT: i32 = -2147352562;
    const DISP_E_TYPEMISMATCH: i32 = -2147352571;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 把 windows 错误（含 EXCEPINFO 描述）转换为引擎使用的 ComError。
    fn com_error_from(err: windows::core::Error, excep: Option<&mut EXCEPINFO>) -> ComError {
        let hresult = err.code().0;
        let mut message = String::new();
        if let Some(ex) = excep {
            // ManuallyDrop<BSTR>：take 后由我们负责释放（Drop 时 SysFreeString）
            let desc = unsafe { ManuallyDrop::take(&mut ex.bstrDescription) };
            let source = unsafe { ManuallyDrop::take(&mut ex.bstrSource) };
            let _help = unsafe { ManuallyDrop::take(&mut ex.bstrHelpFile) };
            let desc_s = desc.to_string();
            let src_s = source.to_string();
            if !desc_s.trim().is_empty() {
                message = desc_s.trim().to_string();
                if !src_s.trim().is_empty() {
                    message = format!("{} [{}]", message, src_s.trim());
                }
            }
        }
        if message.is_empty() {
            message = err.message();
        }
        ComError::new(hresult, message)
    }

    fn com_error(err: windows::core::Error) -> ComError {
        ComError::new(err.code().0, err.message())
    }

    fn variant_error(err: windows::core::Error) -> ComError {
        ComError::new(err.code().0, format!("VARIANT 转换失败: {}", err.message()))
    }

    /// 当前线程的 COM 初始化守卫（与 Python 的 CoInitialize/CoUninitialize 对应）。
    pub struct ComScope {
        initialized: bool,
    }

    impl Drop for ComScope {
        fn drop(&mut self) {
            if self.initialized {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn init_com() -> ComScope {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // S_OK / S_FALSE 都需要配对调用 CoUninitialize；RPC_E_CHANGED_MODE 等失败则不配对
        ComScope { initialized: hr.0 >= 0 }
    }

    /// 一个带 DISPID 缓存的 IDispatch 包装。每个对象实例独立缓存，避免不同类同名成员串号。
    #[derive(Clone)]
    pub(super) struct Dispatch {
        ptr: IDispatch,
        cache: Rc<RefCell<HashMap<String, i32>>>,
    }

    impl Dispatch {
        pub(super) fn new(ptr: IDispatch) -> Self {
            Dispatch {
                ptr,
                cache: Rc::new(RefCell::new(HashMap::new())),
            }
        }

        fn get_id(&self, name: &str) -> ComResult<i32> {
            if let Some(id) = self.cache.borrow().get(name) {
                return Ok(*id);
            }
            let w = wide(name);
            let name_pw = PCWSTR::from_raw(w.as_ptr());
            let mut dispid: i32 = 0;
            let res = unsafe {
                // GetIDsOfNames 的 riid 按规范必须是 IID_NULL（传 IID_IDispatch 时
                // Photoshop 会返回 DISP_E_UNKNOWNINTERFACE）。
                self.ptr.GetIDsOfNames(&GUID::from_u128(0), &name_pw, 1, 0, &mut dispid)
            };
            match res {
                Ok(()) => {
                    self.cache.borrow_mut().insert(name.to_string(), dispid);
                    Ok(dispid)
                }
                Err(e) => Err(com_error(e)),
            }
        }

        fn invoke(&self, name: &str, flags: u16, args: Vec<VARIANT>, named_put: bool) -> ComResult<VARIANT> {
            let dispid = self.get_id(name)?;
            // rgvarg 需要逆序；args 本身是 Vec<VARIANT>（repr(transparent) 包装原始 VARIANT），
            // 生命周期覆盖整个 Invoke 调用。Invoke 不会修改参数内容。
            let mut raw_args = args;
            raw_args.reverse();
            let mut named_id: i32 = DISPID_PROPERTYPUT;
            let params = DISPPARAMS {
                rgvarg: if raw_args.is_empty() {
                    std::ptr::null_mut()
                } else {
                    raw_args.as_mut_ptr()
                },
                rgdispidNamedArgs: if named_put {
                    &mut named_id as *mut i32
                } else {
                    std::ptr::null_mut()
                },
                cArgs: raw_args.len() as u32,
                cNamedArgs: if named_put { 1 } else { 0 },
            };
            let mut result = VARIANT::new();
            let mut excep: EXCEPINFO = unsafe { std::mem::zeroed() };
            let mut arg_err: u32 = 0;
            let res = unsafe {
                self.ptr.Invoke(
                    dispid,
                    &GUID::from_u128(0),
                    0,
                    DISPATCH_FLAGS(flags),
                    &params,
                    Some(&mut result as *mut VARIANT),
                    Some(&mut excep as *mut EXCEPINFO),
                    Some(&mut arg_err as *mut u32),
                )
            };
            match res {
                Ok(()) => Ok(result),
                Err(e) => Err(com_error_from(e, Some(&mut excep))),
            }
        }

        pub(super) fn get(&self, name: &str) -> ComResult<VARIANT> {
            self.invoke(name, DISPATCH_PROPERTYGET.0, Vec::new(), false)
        }

        pub(super) fn call(&self, name: &str, args: Vec<VARIANT>) -> ComResult<VARIANT> {
            self.invoke(name, DISPATCH_METHOD.0 | DISPATCH_PROPERTYGET.0, args, false)
        }

        fn put_with_flag(&self, name: &str, value: &VARIANT, flag: u16) -> ComResult<()> {
            self.invoke(name, flag, vec![value.clone()], true).map(|_| ())
        }

        /// 属性赋值：一般用 PROPERTYPUT；失败时尝试 PROPERTYPUTREF（对象属性常用）。
        pub(super) fn put(&self, name: &str, value: VARIANT) -> ComResult<()> {
            match self.put_with_flag(name, &value, DISPATCH_PROPERTYPUT.0) {
                Ok(()) => Ok(()),
                Err(first) => self
                    .put_with_flag(name, &value, DISPATCH_PROPERTYPUTREF.0)
                    .map_err(|_| first),
            }
        }

        /// 对象属性赋值：优先 PROPERTYPUTREF，失败再退回 PROPERTYPUT。
        pub(super) fn put_object(&self, name: &str, value: &IDispatch) -> ComResult<()> {
            let v = variant_from_dispatch(value);
            match self.put_with_flag(name, &v, DISPATCH_PROPERTYPUTREF.0) {
                Ok(()) => Ok(()),
                Err(first) => self
                    .put_with_flag(name, &v, DISPATCH_PROPERTYPUT.0)
                    .map_err(|_| first),
            }
        }

        pub(super) fn get_str(&self, name: &str) -> ComResult<String> {
            let v = self.get(name)?;
            variant_to_string(&v)
        }

        pub(super) fn get_i32(&self, name: &str) -> ComResult<i32> {
            let v = self.get(name)?;
            i32::try_from(&v).map_err(variant_error)
        }

        #[allow(dead_code)]
    pub(super) fn get_f64(&self, name: &str) -> ComResult<f64> {
            let v = self.get(name)?;
            f64::try_from(&v).map_err(variant_error)
        }

        pub(super) fn get_bool(&self, name: &str) -> ComResult<bool> {
            let v = self.get(name)?;
            bool::try_from(&v).map_err(variant_error)
        }

        pub(super) fn get_dispatch(&self, name: &str) -> ComResult<Dispatch> {
            let v = self.get(name)?;
            dispatch_from_variant(&v)
        }

        pub(super) fn put_i32(&self, name: &str, value: i32) -> ComResult<()> {
            self.put(name, VARIANT::from(value))
        }

        pub(super) fn put_f64(&self, name: &str, value: f64) -> ComResult<()> {
            self.put(name, VARIANT::from(value))
        }

        pub(super) fn put_bool(&self, name: &str, value: bool) -> ComResult<()> {
            self.put(name, VARIANT::from(value))
        }

        pub(super) fn put_str(&self, name: &str, value: &str) -> ComResult<()> {
            self.put(name, VARIANT::from(value))
        }
    }

    /// 把 IDispatch 包装成 VT_DISPATCH 类型的 VARIANT。
    /// windows-core 只提供 `From<IUnknown>`（生成 VT_UNKNOWN），而 Photoshop 的
    /// Export 等接口要求第 3 个参数是 IDispatch 对象（VT_DISPATCH），否则报
    /// “非法参数 - 参数 3 - 应为对象 [Adobe Photoshop]”。
    fn variant_from_dispatch(disp: &IDispatch) -> VARIANT {
        let mut raw: windows::core::imp::VARIANT = unsafe { std::mem::zeroed() };
        raw.Anonymous.Anonymous.vt = 9; // VT_DISPATCH
        raw.Anonymous.Anonymous.Anonymous.pdispVal = disp.clone().into_raw();
        // VARIANT 的 Drop 会调用 VariantClear，负责释放这里 AddRef 得到的引用
        unsafe { VARIANT::from_raw(raw) }
    }

    fn variant_to_string(v: &VARIANT) -> ComResult<String> {
        let raw = v.as_raw();
        let vt = unsafe { raw.Anonymous.Anonymous.vt };
        if vt == 0 {
            return Ok(String::new());
        }
        match BSTR::try_from(v) {
            Ok(b) => Ok(b.to_string()),
            Err(e) => Err(variant_error(e)),
        }
    }

    fn dispatch_from_variant(v: &VARIANT) -> ComResult<Dispatch> {
        let raw = v.as_raw();
        let vt = unsafe { raw.Anonymous.Anonymous.vt };
        let base = vt & 0x0fff;
        if base == VT_DISPATCH {
            let ptr = unsafe { raw.Anonymous.Anonymous.Anonymous.pdispVal };
            if ptr.is_null() {
                return Err(ComError::msg("COM 对象指针为空"));
            }
            // SafeArray/VARIANT 中的接口指针：先借出并 AddRef（clone），不消耗原引用
            let borrowed = unsafe { IUnknown::from_raw(ptr) };
            let owned = borrowed.clone();
            std::mem::forget(borrowed);
            return match owned.cast::<IDispatch>() {
                Ok(d) => Ok(Dispatch::new(d)),
                Err(e) => Err(variant_error(e)),
            };
        }
        if base == 13 {
            // VT_UNKNOWN
            let ptr = unsafe { raw.Anonymous.Anonymous.Anonymous.punkVal };
            if !ptr.is_null() {
                let borrowed = unsafe { IUnknown::from_raw(ptr) };
                let owned = borrowed.clone();
                std::mem::forget(borrowed);
                if let Ok(d) = owned.cast::<IDispatch>() {
                    return Ok(Dispatch::new(d));
                }
            }
        }
        Err(ComError::msg(format!("期望 COM 对象，实际 VARIANT 类型为 0x{:04X}", vt)))
    }

    /// 把 Photoshop 返回的数值 / UnitValue 对象转换为 f64（对应 Python 的 unit_to_float）。
    fn unit_to_float(v: &VARIANT) -> Option<f64> {
        let raw = v.as_raw();
        let vt = unsafe { raw.Anonymous.Anonymous.vt };
        if vt & VT_BYREF != 0 {
            return None;
        }
        let base = vt & 0x0fff;
        match base {
            // VT_I2, VT_I4, VT_R4, VT_R8, VT_I1, VT_UI1, VT_UI2, VT_UI4, VT_I8, VT_UI8, VT_INT, VT_UINT, VT_DECIMAL
            2 | 3 | 4 | 5 | 14 | 16 | 17 | 18 | 19 | 20 | 21 | 22 | 23 => f64::try_from(v).ok(),
            // UnitValue（VT_DISPATCH）：读取 .Value 属性
            VT_DISPATCH => {
                let disp = dispatch_from_variant(v).ok()?;
                for attr in ["Value", "value"] {
                    if let Ok(child) = disp.get(attr) {
                        if let Some(f) = unit_to_float(&child) {
                            return Some(f);
                        }
                    }
                }
                None
            }
            // 字符串数字
            8 => {
                let s = BSTR::try_from(v).ok()?.to_string();
                s.trim().parse::<f64>().ok()
            }
            _ => None,
        }
    }

    /// 从 SafeArray 中逐个读出元素并转为 f64（支持 VT_VARIANT / VT_R8 / VT_R4 / VT_DISPATCH 元素）。
    unsafe fn array_to_floats(v: &VARIANT) -> Option<Vec<Option<f64>>> {
        let raw = v.as_raw();
        let vt = raw.Anonymous.Anonymous.vt;
        if vt & VT_ARRAY == 0 {
            return None;
        }
        let mut parray = raw.Anonymous.Anonymous.Anonymous.parray;
        if vt & VT_BYREF != 0 {
            // 指向 SAFEARRAY 指针的引用
            let pparray = raw.Anonymous.Anonymous.Anonymous.pparray;
            if pparray.is_null() {
                return None;
            }
            parray = *pparray;
        }
        if parray.is_null() {
            return None;
        }
        let psa = parray as *const SAFEARRAY;
        let lb = SafeArrayGetLBound(psa, 1).ok()?;
        let ub = SafeArrayGetUBound(psa, 1).ok()?;
        if ub < lb {
            return Some(Vec::new());
        }
        let elem_vt: u16 = SafeArrayGetVartype(psa).map(|t| t.0).unwrap_or(VT_VARIANT);
        let mut out = Vec::with_capacity((ub - lb + 1) as usize);
        for i in lb..=ub {
            let idx = i;
            let val: Option<f64> = if elem_vt == VT_VARIANT {
                let mut elem = VARIANT::new();
                if SafeArrayGetElement(psa, &idx, &mut elem as *mut VARIANT as *mut c_void).is_err() {
                    out.push(None);
                    continue;
                }
                let r = unit_to_float(&elem);
                // elem 离开作用域时由 VARIANT 的 Drop 调用 VariantClear
                r
            } else if elem_vt == VT_R8 {
                let mut d = 0f64;
                if SafeArrayGetElement(psa, &idx, &mut d as *mut f64 as *mut c_void).is_ok() {
                    Some(d)
                } else {
                    None
                }
            } else if elem_vt == VT_R4 {
                let mut f = 0f32;
                if SafeArrayGetElement(psa, &idx, &mut f as *mut f32 as *mut c_void).is_ok() {
                    Some(f as f64)
                } else {
                    None
                }
            } else if elem_vt == 3 {
                // VT_I4
                let mut n = 0i32;
                if SafeArrayGetElement(psa, &idx, &mut n as *mut i32 as *mut c_void).is_ok() {
                    Some(n as f64)
                } else {
                    None
                }
            } else if elem_vt == VT_DISPATCH {
                let mut p: *mut c_void = std::ptr::null_mut();
                if SafeArrayGetElement(psa, &idx, &mut p as *mut *mut c_void as *mut c_void).is_ok()
                    && !p.is_null()
                {
                    let d: IDispatch = IDispatch::from_raw(p);
                    let disp = Dispatch::new(d);
                    let mut found = None;
                    for attr in ["Value", "value"] {
                        if let Ok(child) = disp.get(attr) {
                            if let Some(f) = unit_to_float(&child) {
                                found = Some(f);
                                break;
                            }
                        }
                    }
                    found
                } else {
                    None
                }
            } else {
                None
            };
            out.push(val);
        }
        Some(out)
    }

    fn create_com_object(progid: &str) -> ComResult<IDispatch> {
        let w = wide(progid);
        let clsid: GUID = unsafe { CLSIDFromProgID(PCWSTR::from_raw(w.as_ptr())) }.map_err(com_error)?;
        let disp: IDispatch =
            unsafe { CoCreateInstance::<Option<&IUnknown>, IDispatch>(&clsid, None, CLSCTX_SERVER) }
                .map_err(com_error)?;
        Ok(disp)
    }

    // ---------- Photoshop 对象实现 ----------

    pub(super) struct ComDoc {
        d: Dispatch,
    }

    impl ComDoc {
        fn new(d: Dispatch) -> Self {
            ComDoc { d }
        }
    }

    fn collection_items(coll: &Dispatch) -> ComResult<Vec<Dispatch>> {
        let count = coll.get_i32("Count")?;
        let mut out = Vec::new();
        for i in 1..=count.max(0) {
            let v = coll.call("Item", vec![VARIANT::from(i)])?;
            out.push(dispatch_from_variant(&v)?);
        }
        Ok(out)
    }

    fn read_layers(coll: &Dispatch) -> ComResult<Vec<Rc<dyn PsLayer>>> {
        let items = collection_items(coll)?;
        Ok(items
            .into_iter()
            .map(|d| Rc::new(ComLayer { l: d }) as Rc<dyn PsLayer>)
            .collect())
    }

    impl PsDoc for ComDoc {
        fn full_name(&self) -> ComResult<String> {
            self.d.get_str("FullName")
        }

        fn layers(&self) -> ComResult<Vec<Rc<dyn PsLayer>>> {
            let coll = self.d.get_dispatch("Layers")?;
            read_layers(&coll)
        }

        fn close(&self, save_options: i32) -> ComResult<()> {
            self.d.call("Close", vec![VARIANT::from(save_options)]).map(|_| ())
        }

        fn export(&self, path: &str, options: &WebExport) -> ComResult<()> {
            let opts = Dispatch::new(create_com_object("Photoshop.ExportOptionsSaveForWeb")?);
            match options {
                WebExport::Png => {
                    opts.put_i32("Format", 13)?; // SaveDocumentType.PNG
                    opts.put_bool("PNG8", false)?;
                    opts.put_bool("Transparency", true)?;
                    opts.put_bool("Interlaced", false)?;
                    opts.put_bool("IncludeProfile", false)?;
                }
                WebExport::Jpg { quality, r, g, b } => {
                    opts.put_i32("Format", 6)?; // SaveDocumentType.JPEG
                    opts.put_i32("Quality", *quality)?;
                    opts.put_bool("Optimized", true)?;
                    opts.put_bool("IncludeProfile", false)?;
                    // 背景色作为 JPEG 的 MatteColor；失败不影响主流程
                    if let Ok(matte) = create_com_object("Photoshop.RGBColor") {
                        let matte = Dispatch::new(matte);
                        let _ = matte.put_f64("Red", *r as f64);
                        let _ = matte.put_f64("Green", *g as f64);
                        let _ = matte.put_f64("Blue", *b as f64);
                        let _ = opts.put_object("MatteColor", &matte.ptr);
                    }
                }
            }
            let args = vec![
                VARIANT::from(path),
                VARIANT::from(2i32), // ExportType.SaveForWeb
                variant_from_dispatch(&opts.ptr),
            ];
            match self.d.call("Export", args) {
                Ok(_) => Ok(()),
                Err(e) if e.hresult == DISP_E_BADPARAMCOUNT || e.hresult == DISP_E_TYPEMISMATCH => {
                    // 旧版本仅支持两参数签名
                    self.d
                        .call("Export", vec![VARIANT::from(path), VARIANT::from(2i32)])
                        .map(|_| ())
                        .map_err(|_| e)
                }
                Err(e) => Err(e),
            }
        }
    }

    pub(super) struct ComLayer {
        l: Dispatch,
    }

    impl ComLayer {
        fn text_item(&self) -> ComResult<Dispatch> {
            self.l.get_dispatch("TextItem")
        }
    }

    impl PsLayer for ComLayer {
        fn kind(&self) -> ComResult<i32> {
            self.l.get_i32("Kind")
        }

        fn visible(&self) -> ComResult<bool> {
            self.l.get_bool("Visible")
        }

        fn all_locked(&self) -> ComResult<bool> {
            self.l.get_bool("AllLocked")
        }

        fn text_contents(&self) -> ComResult<String> {
            self.text_item()?.get_str("Contents")
        }

        fn set_text_contents(&self, value: &str) -> ComResult<()> {
            self.text_item()?.put_str("Contents", value)
        }

        fn text_size(&self) -> ComResult<Option<f64>> {
            let ti = self.text_item()?;
            let v = ti.get("Size")?;
            Ok(unit_to_float(&v).filter(|s| *s > 0.0))
        }

        fn set_text_size(&self, size: f64) -> ComResult<()> {
            self.text_item()?.put_f64("Size", size)
        }

        fn bounds(&self) -> ComResult<Option<[f64; 4]>> {
            let v = self.l.get("Bounds")?;
            let nums = match unsafe { array_to_floats(&v) } {
                Some(n) => n,
                None => return Ok(None),
            };
            if nums.len() < 4 {
                return Ok(None);
            }
            match (nums[0], nums[1], nums[2], nums[3]) {
                (Some(left), Some(top), Some(right), Some(bottom)) => Ok(Some([left, top, right, bottom])),
                _ => Ok(None),
            }
        }

        fn is_paragraph(&self) -> ComResult<bool> {
            let k = self.text_item()?.get_i32("Kind")?;
            Ok(k == 2) // TextType.PARAGRAPHTEXT
        }

        fn sub_layers(&self) -> ComResult<Vec<Rc<dyn PsLayer>>> {
            let coll = self.l.get_dispatch("Layers")?;
            read_layers(&coll)
        }
    }

    /// 真正连接 Photoshop 的 PsHost 实现。
    pub struct PhotoshopHost {
        app: Dispatch,
        // 声明在最后：先释放 app 中的 IDispatch，再 CoUninitialize
        _com: ComScope,
    }

    impl PhotoshopHost {
        /// 优先连接到运行中的 Photoshop（结束后不关闭）；否则启动新实例。
        /// 返回 (host, started_new)。
        pub fn attach(visible: bool, log: &mut dyn FnMut(&str)) -> ComResult<(PhotoshopHost, bool)> {
            let scope = init_com();
            let w = wide("Photoshop.Application");
            let clsid = unsafe { CLSIDFromProgID(PCWSTR::from_raw(w.as_ptr())) }.map_err(|e| {
                ComError::new(
                    e.code().0,
                    format!("未找到 Photoshop COM 组件（Photoshop.Application）: {}", e.message()),
                )
            })?;

            // 1) 尝试连接已运行的 Photoshop（ROT）
            let mut active: Option<IUnknown> = None;
            let got_active = unsafe { GetActiveObject(&clsid, None, &mut active as *mut Option<IUnknown>) };
            if got_active.is_ok() {
                if let Some(unk) = active {
                    if let Ok(disp) = unk.cast::<IDispatch>() {
                        let app = Dispatch::new(disp);
                        let version = app.get_str("Version").unwrap_or_default();
                        log(&format!(
                            "已连接到运行中的 Photoshop {}（结束后不会关闭它）",
                            version
                        ));
                        return Ok((
                            PhotoshopHost {
                                app,
                                _com: scope,
                            },
                            false,
                        ));
                    }
                }
            }

            // 2) 启动新的 Photoshop 实例
            log("正在启动 Photoshop...");
            let disp: IDispatch =
                unsafe { CoCreateInstance::<Option<&IUnknown>, IDispatch>(&clsid, None, CLSCTX_SERVER) }
                    .map_err(com_error)?;
            let app = Dispatch::new(disp);
            let _ = app.put_bool("Visible", visible);
            let version = app.get_str("Version").unwrap_or_default();
            log(&format!("Photoshop {} 已启动", version));
            Ok((
                PhotoshopHost {
                    app,
                    _com: scope,
                },
                true,
            ))
        }
    }

    impl PsHost for PhotoshopHost {
        fn version(&self) -> ComResult<String> {
            self.app.get_str("Version")
        }

        fn set_visible(&self, visible: bool) -> ComResult<()> {
            self.app.put_bool("Visible", visible)
        }

        fn display_dialogs(&self) -> ComResult<i32> {
            self.app.get_i32("DisplayDialogs")
        }

        fn set_display_dialogs(&self, value: i32) -> ComResult<()> {
            self.app.put_i32("DisplayDialogs", value)
        }

        fn open(&self, path: &str) -> ComResult<Rc<dyn PsDoc>> {
            let v = self.app.call("Open", vec![VARIANT::from(path)])?;
            let d = dispatch_from_variant(&v)?;
            Ok(Rc::new(ComDoc::new(d)))
        }

        fn open_documents(&self) -> ComResult<Vec<Rc<dyn PsDoc>>> {
            let coll = self.app.get_dispatch("Documents")?;
            let items = collection_items(&coll)?;
            Ok(items
                .into_iter()
                .map(|d| Rc::new(ComDoc::new(d)) as Rc<dyn PsDoc>)
                .collect())
        }

        fn quit(&self) -> ComResult<()> {
            self.app.call("Quit", Vec::new()).map(|_| ())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct PhotoshopHost;

    impl PhotoshopHost {
        pub fn attach(_visible: bool, _log: &mut dyn FnMut(&str)) -> ComResult<(PhotoshopHost, bool)> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
    }

    impl PsHost for PhotoshopHost {
        fn version(&self) -> ComResult<String> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
        fn set_visible(&self, _visible: bool) -> ComResult<()> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
        fn display_dialogs(&self) -> ComResult<i32> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
        fn set_display_dialogs(&self, _value: i32) -> ComResult<()> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
        fn open(&self, _path: &str) -> ComResult<Rc<dyn PsDoc>> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
        fn open_documents(&self) -> ComResult<Vec<Rc<dyn PsDoc>>> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
        fn quit(&self) -> ComResult<()> {
            Err(ComError::msg("Photoshop COM 驱动仅支持 Windows"))
        }
    }
}

pub use imp::PhotoshopHost;
