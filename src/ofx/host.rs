use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub type Status = c_int;
pub const OK: Status = 0;
pub const FAILED: Status = 1;
pub const UNKNOWN: Status = 3;
pub const UNSUPPORTED: Status = 5;
pub const BAD_HANDLE: Status = 9;
pub const BAD_INDEX: Status = 10;
pub const REPLY_DEFAULT: Status = 14;

#[derive(Clone, Debug)]
pub enum Value {
    Ptr(usize),
    Str(CString),
    Double(f64),
    Int(c_int),
}

#[derive(Clone, Default, Debug)]
pub struct PropSet {
    pub props: HashMap<String, Vec<Value>>,
}

impl PropSet {
    pub fn strs(&mut self, name: &str, values: &[&str]) {
        self.props.insert(name.into(), values.iter().map(|v| Value::Str(CString::new(*v).unwrap_or_default())).collect());
    }

    pub fn ints(&mut self, name: &str, values: &[c_int]) {
        self.props.insert(name.into(), values.iter().map(|v| Value::Int(*v)).collect());
    }

    pub fn doubles(&mut self, name: &str, values: &[f64]) {
        self.props.insert(name.into(), values.iter().map(|v| Value::Double(*v)).collect());
    }

    pub fn ptr(&mut self, name: &str, value: *mut c_void) {
        self.props.insert(name.into(), vec![Value::Ptr(value as usize)]);
    }

    pub fn get_str(&self, name: &str, index: usize) -> Option<String> {
        match self.props.get(name)?.get(index)? {
            Value::Str(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        }
    }

    pub fn all_strs(&self, name: &str) -> Vec<String> {
        self.props
            .get(name)
            .map(|v| v.iter().filter_map(|x| if let Value::Str(s) = x { Some(s.to_string_lossy().into_owned()) } else { None }).collect())
            .unwrap_or_default()
    }

    pub fn get_double(&self, name: &str, index: usize) -> Option<f64> {
        match self.props.get(name)?.get(index)? {
            Value::Double(d) => Some(*d),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    pub fn get_int(&self, name: &str, index: usize) -> Option<c_int> {
        match self.props.get(name)?.get(index)? {
            Value::Int(i) => Some(*i),
            Value::Double(d) => Some(*d as c_int),
            _ => None,
        }
    }

    fn set_at(&mut self, name: &str, index: usize, value: Value) {
        let values = self.props.entry(name.into()).or_default();
        if values.len() <= index {
            values.resize(index + 1, value.clone());
        }
        values[index] = value;
    }
}

pub struct Clip {
    pub props: PropSet,
    pub name: String,
    pub data: *mut f32,
    pub width: i32,
    pub height: i32,
    pub premultiplication: &'static str,
    pub components: &'static str,
    pub temporal: bool,
    /// The bit depth the plugin works in; the host keeps float and converts at the image boundary.
    pub depth: &'static str,
}

pub const FLOAT: &str = "OfxBitDepthFloat";
pub const SHORT: &str = "OfxBitDepthShort";
pub const BYTE: &str = "OfxBitDepthByte";

/// The deepest of the bit depths a plugin says it supports (float when it doesn't say).
pub fn best_depth(supported: &[String]) -> &'static str {
    [FLOAT, SHORT, BYTE].into_iter().find(|d| supported.is_empty() || supported.iter().any(|s| s == d)).unwrap_or(FLOAT)
}

fn depth_bytes(depth: &str) -> usize {
    match depth {
        BYTE => 1,
        SHORT => 2,
        _ => 4,
    }
}

/// Float pixels (0 to 1) as 8- or 16-bit integers, native byte order.
fn to_depth(data: &[f32], depth: &str) -> Vec<u8> {
    match depth {
        BYTE => data.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect(),
        _ => data.iter().flat_map(|v| ((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_ne_bytes()).collect(),
    }
}

fn from_depth(bytes: &[u8], depth: &str, out: &mut [f32]) {
    match depth {
        BYTE => out.iter_mut().zip(bytes).for_each(|(o, b)| *o = *b as f32 / 255.0),
        _ => out.iter_mut().zip(bytes.chunks_exact(2)).for_each(|(o, b)| *o = u16::from_ne_bytes([b[0], b[1]]) as f32 / 65535.0),
    }
}

pub const REFERENCE_WIDTH: f64 = 1920.0;

pub fn scale_for(width: i32) -> f64 {
    (width as f64 / REFERENCE_WIDTH).max(1e-6)
}

pub fn canonical(width: i32, height: i32) -> (f64, f64) {
    let scale = scale_for(width);
    (width as f64 / scale, height as f64 / scale)
}

pub const RGBA: &str = "OfxImageComponentRGBA";
pub const RGB: &str = "OfxImageComponentRGB";
pub const ALPHA: &str = "OfxImageComponentAlpha";

pub fn channels(components: &str) -> usize {
    match components {
        ALPHA => 1,
        RGB => 3,
        _ => 4,
    }
}

pub fn known_components(components: &str) -> Option<&'static str> {
    [RGBA, RGB, ALPHA].into_iter().find(|c| *c == components)
}

pub fn pack(rgba: &[f32], channels: usize) -> Vec<f32> {
    match channels {
        1 => rgba.chunks_exact(4).map(|p| p[3]).collect(),
        3 => rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect(),
        _ => rgba.to_vec(),
    }
}

pub fn unpack(data: &[f32], channels: usize, rgba: &mut [f32]) {
    for (d, s) in rgba.chunks_exact_mut(4).zip(data.chunks_exact(channels.max(1))) {
        match channels {
            1 => d.copy_from_slice(&[s[0], s[0], s[0], s[0]]),
            3 => d.copy_from_slice(&[s[0], s[1], s[2], 1.0]),
            _ => d.copy_from_slice(s),
        }
    }
}

impl Clip {
    pub fn set_components(&mut self, components: &'static str) {
        self.components = components;
        self.props.strs("OfxImageEffectPropComponents", &[components]);
        self.props.strs("OfxImageClipPropUnmappedComponents", &[components]);
    }
}

pub struct Param {
    pub props: PropSet,
    pub name: String,
    pub kind: String,
    pub values: [f64; 4],
    pub text: CString,
    pub curves: Vec<Vec<(f64, f64)>>,
}

pub fn evaluate(points: &[(f64, f64)], x: f64) -> f64 {
    match points {
        [] => 0.0,
        [only] => only.1,
        _ if x <= points[0].0 => points[0].1,
        _ if x >= points[points.len() - 1].0 => points[points.len() - 1].1,
        _ => {
            let n = points.len();
            let slope = |i: usize| (points[i + 1].1 - points[i].1) / (points[i + 1].0 - points[i].0).max(1e-12);
            let tangent = |i: usize| {
                if i == 0 {
                    slope(0)
                } else if i == n - 1 {
                    slope(n - 2)
                } else {
                    let (a, b) = (slope(i - 1), slope(i));
                    if a * b <= 0.0 { 0.0 } else { 2.0 * a * b / (a + b) }
                }
            };
            let i = points.partition_point(|p| p.0 <= x).saturating_sub(1).min(n - 2);
            let (x0, y0, x1, y1) = (points[i].0, points[i].1, points[i + 1].0, points[i + 1].1);
            let h = (x1 - x0).max(1e-12);
            let t = (x - x0) / h;
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * h * tangent(i) + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * h * tangent(i + 1)
        }
    }
}

impl Param {
    pub fn integer(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "OfxParamTypeInteger" | "OfxParamTypeInteger2D" | "OfxParamTypeInteger3D" | "OfxParamTypeBoolean" | "OfxParamTypeChoice"
        )
    }

    pub fn textual(&self) -> bool {
        matches!(self.kind.as_str(), "OfxParamTypeString" | "OfxParamTypeCustom" | "OfxParamTypeStrChoice")
    }

    pub fn dimensions(&self) -> usize {
        match self.kind.as_str() {
            "OfxParamTypeInteger" | "OfxParamTypeDouble" | "OfxParamTypeBoolean" | "OfxParamTypeChoice" => 1,
            "OfxParamTypeDouble2D" | "OfxParamTypeInteger2D" => 2,
            "OfxParamTypeDouble3D" | "OfxParamTypeInteger3D" | "OfxParamTypeRGB" => 3,
            "OfxParamTypeRGBA" => 4,
            _ => 0,
        }
    }

    pub fn spatial(&self, d: usize, size: (f64, f64)) -> f64 {
        if self.props.get_str("OfxParamPropDefaultCoordinateSystem", 0).as_deref() != Some("OfxParamCoordinatesNormalised") {
            return 1.0;
        }
        match (self.props.get_str("OfxParamPropDoubleType", 0).as_deref().unwrap_or(""), d) {
            ("OfxParamDoubleTypeX" | "OfxParamDoubleTypeXAbsolute" | "OfxParamDoubleTypeXY" | "OfxParamDoubleTypeXYAbsolute", 0) => size.0,
            ("OfxParamDoubleTypeY" | "OfxParamDoubleTypeYAbsolute", 0) | ("OfxParamDoubleTypeXY" | "OfxParamDoubleTypeXYAbsolute", 1) => size.1,
            _ => 1.0,
        }
    }

    pub fn default_value(&self, d: usize, size: (f64, f64)) -> f64 {
        self.props.get_double("OfxParamPropDefault", d).unwrap_or(0.0) * self.spatial(d, size)
    }

    pub fn reset(&mut self, size: (f64, f64)) {
        for d in 0..4 {
            self.values[d] = self.default_value(d, size);
        }
        if self.textual() {
            let text = self.props.get_str("OfxParamPropDefault", 0).unwrap_or_default();
            self.text = CString::new(text).unwrap_or_default();
        }
    }
}

pub struct ParamSet {
    pub props: PropSet,
    #[allow(clippy::vec_box)]
    pub params: Vec<Box<Param>>,
}

pub struct Effect {
    pub props: PropSet,
    pub params: ParamSet,
    #[allow(clippy::vec_box)]
    pub clips: Vec<Box<Clip>>,
}

impl Effect {
    pub fn descriptor() -> Box<Self> {
        let mut props = PropSet::default();
        props.strs("OfxPropType", &["OfxTypeImageEffect"]);
        props.strs("OfxPropLabel", &[""]);
        props.strs("OfxImageEffectPluginPropGrouping", &[""]);
        props.strs("OfxImageEffectPropSupportedContexts", &[]);
        props.strs("OfxImageEffectPropSupportedPixelDepths", &[]);
        props.ints("OfxImageEffectPluginPropSingleInstance", &[0]);
        props.strs("OfxImageEffectPluginRenderThreadSafety", &["OfxImageEffectRenderInstanceSafe"]);
        props.ints("OfxImageEffectPluginPropHostFrameThreading", &[0]);
        props.ints("OfxImageEffectPropSupportsMultiResolution", &[1]);
        props.ints("OfxImageEffectPropSupportsTiles", &[1]);
        props.ints("OfxImageEffectPropTemporalClipAccess", &[0]);
        props.ints("OfxImageEffectPluginPropFieldRenderTwiceAlways", &[0]);
        props.ints("OfxImageEffectPropMultipleClipDepths", &[0]);
        props.ints("OfxImageEffectPropSupportsMultipleClipPARs", &[0]);
        props.strs("OfxImageEffectPropClipPreferencesSlaveParam", &[]);
        Box::new(Self {
            props,
            params: ParamSet { props: PropSet::default(), params: Vec::new() },
            clips: Vec::new(),
        })
    }

    pub fn instance(&self, context: &str, width: i32, height: i32, fps: f64) -> Box<Self> {
        let mut props = self.props.clone();
        props.strs("OfxPropType", &["OfxTypeImageEffectInstance"]);
        props.strs("OfxImageEffectPropContext", &[context]);
        props.ptr("OfxPropInstanceData", std::ptr::null_mut());
        props.ints("OfxPropIsInteractive", &[1]);
        let (cw, ch) = canonical(width, height);
        props.doubles("OfxImageEffectPropProjectSize", &[cw, ch]);
        props.doubles("OfxImageEffectPropProjectExtent", &[cw, ch]);
        props.doubles("OfxImageEffectPropProjectOffset", &[0.0, 0.0]);
        props.doubles("OfxImageEffectPropPixelAspectRatio", &[1.0]);
        props.doubles("OfxImageEffectInstancePropEffectDuration", &[1e6]);
        props.ints("OfxImageEffectInstancePropSequentialRender", &[0]);
        props.doubles("OfxImageEffectPropFrameRate", &[fps]);
        props.ints("OfxImageEffectPropInPlaceProcessing", &[0]);
        let params = self
            .params
            .params
            .iter()
            .map(|p| {
                let mut param = Box::new(Param { props: p.props.clone(), name: p.name.clone(), kind: p.kind.clone(), values: [0.0; 4], text: CString::default(), curves: p.curves.clone() });
                param.reset(canonical(width, height));
                param
            })
            .collect();
        let clips = self
            .clips
            .iter()
            .map(|c| {
                let mut props = c.props.clone();
                let supported = c.props.all_strs("OfxImageEffectPropSupportedComponents");
                let components = [RGBA, RGB, ALPHA].into_iter().find(|k| supported.is_empty() || supported.iter().any(|s| s == k)).unwrap_or(RGBA);
                let depth = best_depth(&self.props.all_strs("OfxImageEffectPropSupportedPixelDepths"));
                props.strs("OfxPropType", &["OfxTypeClip"]);
                props.ints("OfxImageClipPropConnected", &[matches!(c.name.as_str(), "Source" | "Output") as i32]);
                props.strs("OfxImageEffectPropComponents", &[components]);
                props.strs("OfxImageClipPropUnmappedComponents", &[components]);
                props.strs("OfxImageEffectPropPixelDepth", &[depth]);
                props.strs("OfxImageClipPropUnmappedPixelDepth", &[depth]);
                props.strs("OfxImageEffectPropPreMultiplication", &["OfxImageOpaque"]);
                props.doubles("OfxImagePropPixelAspectRatio", &[1.0]);
                props.doubles("OfxImageEffectPropFrameRate", &[fps]);
                props.doubles("OfxImageEffectPropUnmappedFrameRate", &[fps]);
                props.doubles("OfxImageEffectPropFrameRange", &[0.0, 1e6]);
                props.doubles("OfxImageEffectPropUnmappedFrameRange", &[0.0, 1e6]);
                props.strs("OfxImageClipPropFieldOrder", &["OfxFieldNone"]);
                props.ints("OfxImageClipPropContinuousSamples", &[0]);
                Box::new(Clip { props, name: c.name.clone(), data: std::ptr::null_mut(), width, height, premultiplication: "OfxImageOpaque", components, temporal: false, depth })
            })
            .collect();
        Box::new(Self { props, params: ParamSet { props: self.params.props.clone(), params }, clips })
    }

    pub fn clip(&mut self, name: &str) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|c| c.name == name).map(|c| &mut **c)
    }
}

unsafe fn text<'a>(p: *const c_char) -> &'a str {
    if p.is_null() { "" } else { unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("") }
}

fn debug(what: &str) {
    if std::env::var_os("MMS_OFX_DEBUG").is_some() {
        eprintln!("ofx: {what}");
    }
}

unsafe fn props<'a>(h: *mut c_void) -> Option<&'a mut PropSet> {
    unsafe { (h as *mut PropSet).as_mut() }
}

unsafe extern "C" fn prop_set_pointer(h: *mut c_void, name: *const c_char, index: c_int, value: *mut c_void) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    p.set_at(unsafe { text(name) }, index.max(0) as usize, Value::Ptr(value as usize));
    OK
}

unsafe extern "C" fn prop_set_string(h: *mut c_void, name: *const c_char, index: c_int, value: *const c_char) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    let v = if value.is_null() { CString::default() } else { unsafe { CStr::from_ptr(value) }.to_owned() };
    p.set_at(unsafe { text(name) }, index.max(0) as usize, Value::Str(v));
    OK
}

unsafe extern "C" fn prop_set_double(h: *mut c_void, name: *const c_char, index: c_int, value: f64) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    p.set_at(unsafe { text(name) }, index.max(0) as usize, Value::Double(value));
    OK
}

unsafe extern "C" fn prop_set_int(h: *mut c_void, name: *const c_char, index: c_int, value: c_int) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    p.set_at(unsafe { text(name) }, index.max(0) as usize, Value::Int(value));
    OK
}

unsafe extern "C" fn prop_set_pointer_n(h: *mut c_void, name: *const c_char, count: c_int, values: *const *mut c_void) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    let v = (0..count.max(0) as usize).map(|i| Value::Ptr(unsafe { *values.add(i) } as usize)).collect();
    p.props.insert(unsafe { text(name) }.into(), v);
    OK
}

unsafe extern "C" fn prop_set_string_n(h: *mut c_void, name: *const c_char, count: c_int, values: *const *const c_char) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    let v = (0..count.max(0) as usize).map(|i| Value::Str(CString::new(unsafe { text(*values.add(i)) }).unwrap_or_default())).collect();
    p.props.insert(unsafe { text(name) }.into(), v);
    OK
}

unsafe extern "C" fn prop_set_double_n(h: *mut c_void, name: *const c_char, count: c_int, values: *const f64) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    let v = (0..count.max(0) as usize).map(|i| Value::Double(unsafe { *values.add(i) })).collect();
    p.props.insert(unsafe { text(name) }.into(), v);
    OK
}

unsafe extern "C" fn prop_set_int_n(h: *mut c_void, name: *const c_char, count: c_int, values: *const c_int) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    let v = (0..count.max(0) as usize).map(|i| Value::Int(unsafe { *values.add(i) })).collect();
    p.props.insert(unsafe { text(name) }.into(), v);
    OK
}

unsafe fn lookup<'a>(h: *mut c_void, name: *const c_char, index: c_int) -> Result<&'a Value, Status> {
    let p = unsafe { props(h) }.ok_or(BAD_HANDLE)?;
    let key = unsafe { text(name) };
    let Some(values) = p.props.get(key) else {
        debug(&format!("unknown property {key}"));
        return Err(UNKNOWN);
    };
    values.get(index.max(0) as usize).ok_or(BAD_INDEX)
}

unsafe extern "C" fn prop_get_pointer(h: *mut c_void, name: *const c_char, index: c_int, out: *mut *mut c_void) -> Status {
    match unsafe { lookup(h, name, index) } {
        Ok(Value::Ptr(v)) => {
            unsafe { *out = *v as *mut c_void };
            OK
        }
        Ok(_) => UNKNOWN,
        Err(e) => e,
    }
}

unsafe extern "C" fn prop_get_string(h: *mut c_void, name: *const c_char, index: c_int, out: *mut *const c_char) -> Status {
    match unsafe { lookup(h, name, index) } {
        Ok(Value::Str(v)) => {
            unsafe { *out = v.as_ptr() };
            OK
        }
        Ok(_) => UNKNOWN,
        Err(e) => e,
    }
}

unsafe extern "C" fn prop_get_double(h: *mut c_void, name: *const c_char, index: c_int, out: *mut f64) -> Status {
    match unsafe { lookup(h, name, index) } {
        Ok(Value::Double(v)) => {
            unsafe { *out = *v };
            OK
        }
        Ok(Value::Int(v)) => {
            unsafe { *out = *v as f64 };
            OK
        }
        Ok(_) => UNKNOWN,
        Err(e) => e,
    }
}

unsafe extern "C" fn prop_get_int(h: *mut c_void, name: *const c_char, index: c_int, out: *mut c_int) -> Status {
    match unsafe { lookup(h, name, index) } {
        Ok(Value::Int(v)) => {
            unsafe { *out = *v };
            OK
        }
        Ok(Value::Double(v)) => {
            unsafe { *out = *v as c_int };
            OK
        }
        Ok(_) => UNKNOWN,
        Err(e) => e,
    }
}

unsafe extern "C" fn prop_get_pointer_n(h: *mut c_void, name: *const c_char, count: c_int, out: *mut *mut c_void) -> Status {
    for i in 0..count.max(0) {
        let status = unsafe { prop_get_pointer(h, name, i, out.add(i as usize)) };
        if status != OK {
            return status;
        }
    }
    OK
}

unsafe extern "C" fn prop_get_string_n(h: *mut c_void, name: *const c_char, count: c_int, out: *mut *const c_char) -> Status {
    for i in 0..count.max(0) {
        let status = unsafe { prop_get_string(h, name, i, out.add(i as usize)) };
        if status != OK {
            return status;
        }
    }
    OK
}

unsafe extern "C" fn prop_get_double_n(h: *mut c_void, name: *const c_char, count: c_int, out: *mut f64) -> Status {
    for i in 0..count.max(0) {
        let status = unsafe { prop_get_double(h, name, i, out.add(i as usize)) };
        if status != OK {
            return status;
        }
    }
    OK
}

unsafe extern "C" fn prop_get_int_n(h: *mut c_void, name: *const c_char, count: c_int, out: *mut c_int) -> Status {
    for i in 0..count.max(0) {
        let status = unsafe { prop_get_int(h, name, i, out.add(i as usize)) };
        if status != OK {
            return status;
        }
    }
    OK
}

unsafe extern "C" fn prop_reset(h: *mut c_void, name: *const c_char) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    if let Some(values) = p.props.get_mut(unsafe { text(name) }) {
        for v in values.iter_mut() {
            *v = match v {
                Value::Ptr(_) => Value::Ptr(0),
                Value::Str(_) => Value::Str(CString::default()),
                Value::Double(_) => Value::Double(0.0),
                Value::Int(_) => Value::Int(0),
            };
        }
    }
    OK
}

unsafe extern "C" fn prop_get_dimension(h: *mut c_void, name: *const c_char, out: *mut c_int) -> Status {
    let Some(p) = (unsafe { props(h) }) else { return BAD_HANDLE };
    let key = unsafe { text(name) };
    match p.props.get(key) {
        Some(v) => {
            unsafe { *out = v.len() as c_int };
            OK
        }
        None => {
            debug(&format!("unknown property dimension {key}"));
            UNKNOWN
        }
    }
}

#[repr(C)]
pub struct PropertySuite {
    set_pointer: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> Status,
    set_string: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const c_char) -> Status,
    set_double: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, f64) -> Status,
    set_int: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> Status,
    set_pointer_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const *mut c_void) -> Status,
    set_string_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const *const c_char) -> Status,
    set_double_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const f64) -> Status,
    set_int_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const c_int) -> Status,
    get_pointer: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void) -> Status,
    get_string: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *const c_char) -> Status,
    get_double: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut f64) -> Status,
    get_int: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_int) -> Status,
    get_pointer_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void) -> Status,
    get_string_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *const c_char) -> Status,
    get_double_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut f64) -> Status,
    get_int_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_int) -> Status,
    reset: unsafe extern "C" fn(*mut c_void, *const c_char) -> Status,
    get_dimension: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_int) -> Status,
}

static PROPERTY_SUITE: PropertySuite = PropertySuite {
    set_pointer: prop_set_pointer,
    set_string: prop_set_string,
    set_double: prop_set_double,
    set_int: prop_set_int,
    set_pointer_n: prop_set_pointer_n,
    set_string_n: prop_set_string_n,
    set_double_n: prop_set_double_n,
    set_int_n: prop_set_int_n,
    get_pointer: prop_get_pointer,
    get_string: prop_get_string,
    get_double: prop_get_double,
    get_int: prop_get_int,
    get_pointer_n: prop_get_pointer_n,
    get_string_n: prop_get_string_n,
    get_double_n: prop_get_double_n,
    get_int_n: prop_get_int_n,
    reset: prop_reset,
    get_dimension: prop_get_dimension,
};

struct Image {
    props: PropSet,
    _buffer: Option<Vec<f32>>,
    converted: Option<Converted>,
}

/// An image's pixels in the plugin's bit depth, and for the output, the float pixels to write them back to.
type Converted = (Vec<u8>, &'static str, Option<(*mut f32, usize)>);

impl Image {
    fn write_back(&self) {
        if let Some((bytes, depth, Some((target, len)))) = &self.converted {
            from_depth(bytes, depth, unsafe { std::slice::from_raw_parts_mut(*target, *len) });
        }
    }
}

/// Copies what plugins wrote into 8- or 16-bit output images back to the host's float pixels, for
/// images still held when the render returns.
pub fn write_back_outstanding() {
    for image in IMAGES.lock().unwrap().iter() {
        unsafe { (*(*image as *const Image)).write_back() };
    }
}

pub type Fetch = fn(f64, usize, usize, usize) -> Option<Vec<f32>>;

pub static FETCH: std::sync::OnceLock<Fetch> = std::sync::OnceLock::new();

static IMAGES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

unsafe extern "C" fn effect_get_property_set(e: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(effect) = (unsafe { (e as *mut Effect).as_mut() }) else { return BAD_HANDLE };
    unsafe { *out = &mut effect.props as *mut PropSet as *mut c_void };
    OK
}

unsafe extern "C" fn effect_get_param_set(e: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(effect) = (unsafe { (e as *mut Effect).as_mut() }) else { return BAD_HANDLE };
    unsafe { *out = &mut effect.params as *mut ParamSet as *mut c_void };
    OK
}

unsafe extern "C" fn clip_define(e: *mut c_void, name: *const c_char, out: *mut *mut c_void) -> Status {
    let Some(effect) = (unsafe { (e as *mut Effect).as_mut() }) else { return BAD_HANDLE };
    let name = unsafe { text(name) }.to_string();
    let mut props = PropSet::default();
    props.strs("OfxPropType", &["OfxTypeClip"]);
    props.strs("OfxPropName", &[&name]);
    props.strs("OfxPropLabel", &[&name]);
    props.strs("OfxImageEffectPropSupportedComponents", &[]);
    props.ints("OfxImageEffectPropTemporalClipAccess", &[0]);
    props.ints("OfxImageClipPropOptional", &[0]);
    props.ints("OfxImageClipPropIsMask", &[0]);
    props.strs("OfxImageClipPropFieldExtraction", &["OfxFieldDoubled"]);
    props.ints("OfxImageEffectPropSupportsTiles", &[1]);
    effect.clips.retain(|c| c.name != name);
    effect.clips.push(Box::new(Clip { props, name, data: std::ptr::null_mut(), width: 0, height: 0, premultiplication: "OfxImageOpaque", components: RGBA, temporal: false, depth: FLOAT }));
    if !out.is_null() {
        unsafe { *out = &mut effect.clips.last_mut().unwrap().props as *mut PropSet as *mut c_void };
    }
    OK
}

unsafe extern "C" fn clip_get_handle(e: *mut c_void, name: *const c_char, clip: *mut *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(effect) = (unsafe { (e as *mut Effect).as_mut() }) else { return BAD_HANDLE };
    let name = unsafe { text(name) };
    let Some(c) = effect.clip(name) else {
        debug(&format!("unknown clip {name}"));
        return UNKNOWN;
    };
    if !clip.is_null() {
        unsafe { *clip = c as *mut Clip as *mut c_void };
    }
    if !out.is_null() {
        unsafe { *out = &mut c.props as *mut PropSet as *mut c_void };
    }
    OK
}

unsafe extern "C" fn clip_get_property_set(c: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(clip) = (unsafe { (c as *mut Clip).as_mut() }) else { return BAD_HANDLE };
    unsafe { *out = &mut clip.props as *mut PropSet as *mut c_void };
    OK
}

unsafe extern "C" fn clip_get_image(c: *mut c_void, time: f64, _region: *const c_void, out: *mut *mut c_void) -> Status {
    let Some(clip) = (unsafe { (c as *mut Clip).as_mut() }) else { return BAD_HANDLE };
    debug(&format!("image {} {} {}x{} at {time}", clip.name, clip.components, clip.width, clip.height));
    if clip.data.is_null() {
        debug(&format!("image requested from empty clip {}", clip.name));
        return FAILED;
    }
    let now = *TIME.lock().unwrap();
    let mut buffer = None;
    if clip.temporal
        && (time - now).abs() > 1e-6
        && let Some(fetch) = FETCH.get()
    {
        buffer = fetch(time, channels(clip.components), clip.width as usize, clip.height as usize);
    }
    let data = buffer.as_mut().map_or(clip.data, |b: &mut Vec<f32>| b.as_mut_ptr());
    let len = clip.width.max(0) as usize * clip.height.max(0) as usize * channels(clip.components);
    let mut converted = (clip.depth != FLOAT).then(|| {
        let floats = unsafe { std::slice::from_raw_parts(data, len) };
        let back = (clip.name == "Output").then_some((data, len));
        (to_depth(floats, clip.depth), clip.depth, back)
    });
    let pointer = converted.as_mut().map_or(data as *mut c_void, |c| c.0.as_mut_ptr() as *mut c_void);
    let mut props = PropSet::default();
    props.strs("OfxPropType", &["OfxTypeImage"]);
    props.ptr("OfxImagePropData", pointer);
    props.ints("OfxImagePropBounds", &[0, 0, clip.width, clip.height]);
    props.ints("OfxImagePropRegionOfDefinition", &[0, 0, clip.width, clip.height]);
    props.ints("OfxImagePropRowBytes", &[clip.width * (depth_bytes(clip.depth) * channels(clip.components)) as i32]);
    props.strs("OfxImageEffectPropPixelDepth", &[clip.depth]);
    props.strs("OfxImageEffectPropComponents", &[clip.components]);
    props.strs("OfxImageEffectPropPreMultiplication", &[clip.premultiplication]);
    let scale = scale_for(clip.width);
    props.doubles("OfxImageEffectPropRenderScale", &[scale, scale]);
    props.doubles("OfxImagePropPixelAspectRatio", &[1.0]);
    props.strs("OfxImagePropField", &["OfxFieldNone"]);
    props.strs("OfxImagePropUniqueIdentifier", &[&format!("{}:{time}", clip.name)]);
    props.doubles("OfxPropTime", &[time]);
    let image = Box::into_raw(Box::new(Image { props, _buffer: buffer, converted }));
    IMAGES.lock().unwrap().push(image as usize);
    unsafe { *out = &mut (*image).props as *mut PropSet as *mut c_void };
    OK
}

unsafe extern "C" fn clip_release_image(h: *mut c_void) -> Status {
    let mut images = IMAGES.lock().unwrap();
    let Some(i) = images.iter().position(|p| *p == h as usize) else { return BAD_HANDLE };
    images.swap_remove(i);
    let image = unsafe { Box::from_raw(h as *mut Image) };
    image.write_back();
    OK
}

unsafe extern "C" fn clip_get_rod(c: *mut c_void, _time: f64, bounds: *mut [f64; 4]) -> Status {
    let Some(clip) = (unsafe { (c as *mut Clip).as_mut() }) else { return BAD_HANDLE };
    let (w, h) = canonical(clip.width, clip.height);
    unsafe { *bounds = [0.0, 0.0, w, h] };
    OK
}

unsafe extern "C" fn effect_abort(_e: *mut c_void) -> c_int {
    0
}

unsafe extern "C" fn image_memory_alloc(_e: *mut c_void, bytes: usize, out: *mut *mut c_void) -> Status {
    let block = Box::new(vec![0u8; bytes].into_boxed_slice());
    unsafe { *out = Box::into_raw(block) as *mut c_void };
    OK
}

unsafe extern "C" fn image_memory_free(h: *mut c_void) -> Status {
    if !h.is_null() {
        drop(unsafe { Box::from_raw(h as *mut Box<[u8]>) });
    }
    OK
}

unsafe extern "C" fn image_memory_lock(h: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(block) = (unsafe { (h as *mut Box<[u8]>).as_mut() }) else { return BAD_HANDLE };
    unsafe { *out = block.as_mut_ptr() as *mut c_void };
    OK
}

unsafe extern "C" fn image_memory_unlock(_h: *mut c_void) -> Status {
    OK
}

#[repr(C)]
pub struct ImageEffectSuite {
    get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    get_param_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    clip_define: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void) -> Status,
    clip_get_handle: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void, *mut *mut c_void) -> Status,
    clip_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    clip_get_image: unsafe extern "C" fn(*mut c_void, f64, *const c_void, *mut *mut c_void) -> Status,
    clip_release_image: unsafe extern "C" fn(*mut c_void) -> Status,
    clip_get_region_of_definition: unsafe extern "C" fn(*mut c_void, f64, *mut [f64; 4]) -> Status,
    abort: unsafe extern "C" fn(*mut c_void) -> c_int,
    image_memory_alloc: unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> Status,
    image_memory_free: unsafe extern "C" fn(*mut c_void) -> Status,
    image_memory_lock: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    image_memory_unlock: unsafe extern "C" fn(*mut c_void) -> Status,
}

static IMAGE_EFFECT_SUITE: ImageEffectSuite = ImageEffectSuite {
    get_property_set: effect_get_property_set,
    get_param_set: effect_get_param_set,
    clip_define,
    clip_get_handle,
    clip_get_property_set,
    clip_get_image,
    clip_release_image,
    clip_get_region_of_definition: clip_get_rod,
    abort: effect_abort,
    image_memory_alloc,
    image_memory_free,
    image_memory_lock,
    image_memory_unlock,
};

fn param_defaults(kind: &str, name: &str) -> PropSet {
    let mut p = PropSet::default();
    p.strs("OfxPropType", &["OfxTypeParameter"]);
    p.strs("OfxParamPropType", &[kind]);
    p.strs("OfxPropName", &[name]);
    p.strs("OfxPropLabel", &[name]);
    p.strs("OfxPropShortLabel", &[name]);
    p.strs("OfxPropLongLabel", &[name]);
    p.strs("OfxParamPropHint", &[""]);
    p.strs("OfxParamPropScriptName", &[name]);
    p.strs("OfxParamPropParent", &[""]);
    p.ints("OfxParamPropSecret", &[0]);
    p.ints("OfxParamPropEnabled", &[1]);
    p.ints("OfxParamPropCanUndo", &[1]);
    p.ints("OfxParamPropPersistant", &[1]);
    p.ints("OfxParamPropEvaluateOnChange", &[1]);
    p.ints("OfxParamPropAnimates", &[1]);
    p.ints("OfxParamPropIsAnimating", &[0]);
    p.ints("OfxParamPropIsAutoKeying", &[0]);
    p.strs("OfxParamPropCacheInvalidation", &["OfxParamInvalidateValueChange"]);
    p.ptr("OfxParamPropDataPtr", std::ptr::null_mut());
    p.ints("OfxParamPropPluginMayWrite", &[0]);
    let dims = Param { props: PropSet::default(), name: String::new(), kind: kind.into(), values: [0.0; 4], text: CString::default(), curves: Vec::new() };
    let n = dims.dimensions();
    if dims.textual() {
        p.strs("OfxParamPropDefault", &[""]);
        p.strs("OfxParamPropStringMode", &["OfxParamStringIsSingleLine"]);
        p.ints("OfxParamPropStringFilePathExists", &[1]);
    } else if n > 0 {
        let labels = ["X", "Y", "Z", "W"];
        let rgba = ["r", "g", "b", "a"];
        let names: Vec<&str> = (0..n).map(|i| if kind.contains("RGB") { rgba[i] } else { labels[i] }).collect();
        p.strs("OfxParamPropDimensionLabel", &names);
        if dims.integer() {
            p.ints("OfxParamPropDefault", &vec![0; n]);
            p.ints("OfxParamPropMin", &vec![c_int::MIN; n]);
            p.ints("OfxParamPropMax", &vec![c_int::MAX; n]);
            p.ints("OfxParamPropDisplayMin", &vec![c_int::MIN; n]);
            p.ints("OfxParamPropDisplayMax", &vec![c_int::MAX; n]);
        } else {
            p.doubles("OfxParamPropDefault", &vec![0.0; n]);
            p.doubles("OfxParamPropMin", &vec![-f64::MAX; n]);
            p.doubles("OfxParamPropMax", &vec![f64::MAX; n]);
            p.doubles("OfxParamPropDisplayMin", &vec![-f64::MAX; n]);
            p.doubles("OfxParamPropDisplayMax", &vec![f64::MAX; n]);
            p.doubles("OfxParamPropIncrement", &[1.0]);
            p.ints("OfxParamPropDigits", &[2]);
            p.strs("OfxParamPropDoubleType", &["OfxParamDoubleTypePlain"]);
            p.strs("OfxParamPropDefaultCoordinateSystem", &["OfxParamCoordinatesCanonical"]);
        }
    }
    if kind == "OfxParamTypeChoice" || kind == "OfxParamTypeStrChoice" {
        p.strs("OfxParamPropChoiceOption", &[]);
        p.strs("OfxParamPropChoiceLabelOption", &[]);
        p.strs("OfxParamPropChoiceEnum", &[]);
        p.ints("OfxParamPropChoiceOrder", &[]);
    }
    if kind == "OfxParamTypeGroup" {
        p.ints("OfxParamPropGroupOpen", &[1]);
    }
    if kind == "OfxParamTypePage" {
        p.strs("OfxParamPropPageChild", &[]);
    }
    p
}

unsafe extern "C" fn param_define(set: *mut c_void, kind: *const c_char, name: *const c_char, out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { (set as *mut ParamSet).as_mut() }) else { return BAD_HANDLE };
    let (kind, name) = (unsafe { text(kind) }.to_string(), unsafe { text(name) }.to_string());
    let props = param_defaults(&kind, &name);
    set.params.retain(|p| p.name != name);
    set.params.push(Box::new(Param { props, name, kind, values: [0.0; 4], text: CString::default(), curves: Vec::new() }));
    if !out.is_null() {
        unsafe { *out = &mut set.params.last_mut().unwrap().props as *mut PropSet as *mut c_void };
    }
    OK
}

unsafe extern "C" fn param_get_handle(set: *mut c_void, name: *const c_char, param: *mut *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { (set as *mut ParamSet).as_mut() }) else { return BAD_HANDLE };
    let name = unsafe { text(name) };
    let Some(p) = set.params.iter_mut().find(|p| p.name == name) else {
        debug(&format!("unknown param {name}"));
        return UNKNOWN;
    };
    if !param.is_null() {
        unsafe { *param = &mut **p as *mut Param as *mut c_void };
    }
    if !out.is_null() {
        unsafe { *out = &mut p.props as *mut PropSet as *mut c_void };
    }
    OK
}

unsafe extern "C" fn param_set_get_property_set(set: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { (set as *mut ParamSet).as_mut() }) else { return BAD_HANDLE };
    unsafe { *out = &mut set.props as *mut PropSet as *mut c_void };
    OK
}

unsafe extern "C" fn param_get_property_set(p: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(param) = (unsafe { (p as *mut Param).as_mut() }) else { return BAD_HANDLE };
    unsafe { *out = &mut param.props as *mut PropSet as *mut c_void };
    OK
}

// The suite's value functions are C-variadic; varargs.c receives the calls, asks for the parameter's shape to read
// the right arguments, and passes them here as plain arrays.
unsafe extern "C" {
    fn mms_ofx_param_get_value(p: *mut c_void, ...) -> Status;
    fn mms_ofx_param_get_value_at_time(p: *mut c_void, time: f64, ...) -> Status;
    fn mms_ofx_param_get_derivative(p: *mut c_void, time: f64, ...) -> Status;
    fn mms_ofx_param_get_integral(p: *mut c_void, t1: f64, t2: f64, ...) -> Status;
    fn mms_ofx_param_set_value(p: *mut c_void, ...) -> Status;
    fn mms_ofx_param_set_value_at_time(p: *mut c_void, time: f64, ...) -> Status;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mms_ofx_param_shape(p: *mut c_void, kind: *mut c_int, count: *mut c_int) -> Status {
    let Some(param) = (unsafe { (p as *mut Param).as_ref() }) else { return BAD_HANDLE };
    let (k, n) = if param.textual() { (2, 1) } else if param.integer() { (1, param.dimensions()) } else { (0, param.dimensions()) };
    unsafe {
        *kind = k;
        *count = n as c_int;
    }
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mms_ofx_param_get(p: *mut c_void, outs: *const *mut c_void) -> Status {
    let Some(param) = (unsafe { (p as *mut Param).as_ref() }) else { return BAD_HANDLE };
    let outs = unsafe { std::slice::from_raw_parts(outs, 4) };
    if param.textual() {
        if !outs[0].is_null() {
            unsafe { *(outs[0] as *mut *const c_char) = param.text.as_ptr() };
        }
        return OK;
    }
    for (d, out) in outs.iter().enumerate().take(param.dimensions()) {
        if out.is_null() {
            continue;
        }
        if param.integer() {
            unsafe { *(*out as *mut c_int) = param.values[d].round() as c_int };
        } else {
            unsafe { *(*out as *mut f64) = param.values[d] };
        }
    }
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mms_ofx_param_derivative(p: *mut c_void, outs: *const *mut c_void) -> Status {
    let Some(param) = (unsafe { (p as *mut Param).as_ref() }) else { return BAD_HANDLE };
    for out in unsafe { std::slice::from_raw_parts(outs, 4) }.iter().take(param.dimensions()) {
        if !out.is_null() {
            unsafe { *(*out as *mut f64) = 0.0 };
        }
    }
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mms_ofx_param_integral(p: *mut c_void, t1: f64, t2: f64, outs: *const *mut c_void) -> Status {
    let Some(param) = (unsafe { (p as *mut Param).as_ref() }) else { return BAD_HANDLE };
    for (i, out) in unsafe { std::slice::from_raw_parts(outs, 4) }.iter().enumerate().take(param.dimensions()) {
        if !out.is_null() {
            unsafe { *(*out as *mut f64) = param.values[i] * (t2 - t1) };
        }
    }
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mms_ofx_param_set(p: *mut c_void, ints: *const c_int, doubles: *const f64, value: *const c_char) -> Status {
    let Some(param) = (unsafe { (p as *mut Param).as_mut() }) else { return BAD_HANDLE };
    if param.textual() {
        param.text = CString::new(unsafe { text(value) }).unwrap_or_default();
        return OK;
    }
    let (ints, doubles) = unsafe { (std::slice::from_raw_parts(ints, 4), std::slice::from_raw_parts(doubles, 4)) };
    for d in 0..param.dimensions() {
        param.values[d] = if param.integer() { ints[d] as f64 } else { doubles[d] };
    }
    OK
}

unsafe extern "C" fn param_get_num_keys(_p: *mut c_void, out: *mut c_uint) -> Status {
    unsafe { *out = 0 };
    OK
}

unsafe extern "C" fn param_get_key_time(_p: *mut c_void, _n: c_uint, _out: *mut f64) -> Status {
    BAD_INDEX
}

unsafe extern "C" fn param_get_key_index(_p: *mut c_void, _t: f64, _dir: c_int, _out: *mut c_int) -> Status {
    FAILED
}

unsafe extern "C" fn param_delete_key(_p: *mut c_void, _t: f64) -> Status {
    OK
}

unsafe extern "C" fn param_delete_all_keys(_p: *mut c_void) -> Status {
    OK
}

unsafe extern "C" fn param_copy(_to: *mut c_void, _from: *mut c_void, _offset: f64, _range: *const c_void) -> Status {
    UNSUPPORTED
}

unsafe extern "C" fn param_edit_begin(_set: *mut c_void, _name: *const c_char) -> Status {
    OK
}

unsafe extern "C" fn param_edit_end(_set: *mut c_void) -> Status {
    OK
}

#[repr(C)]
pub struct ParameterSuite {
    define: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_void) -> Status,
    get_handle: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void, *mut *mut c_void) -> Status,
    set_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    get_value: unsafe extern "C" fn(*mut c_void, ...) -> Status,
    get_value_at_time: unsafe extern "C" fn(*mut c_void, f64, ...) -> Status,
    get_derivative: unsafe extern "C" fn(*mut c_void, f64, ...) -> Status,
    get_integral: unsafe extern "C" fn(*mut c_void, f64, f64, ...) -> Status,
    set_value: unsafe extern "C" fn(*mut c_void, ...) -> Status,
    set_value_at_time: unsafe extern "C" fn(*mut c_void, f64, ...) -> Status,
    get_num_keys: unsafe extern "C" fn(*mut c_void, *mut c_uint) -> Status,
    get_key_time: unsafe extern "C" fn(*mut c_void, c_uint, *mut f64) -> Status,
    get_key_index: unsafe extern "C" fn(*mut c_void, f64, c_int, *mut c_int) -> Status,
    delete_key: unsafe extern "C" fn(*mut c_void, f64) -> Status,
    delete_all_keys: unsafe extern "C" fn(*mut c_void) -> Status,
    copy: unsafe extern "C" fn(*mut c_void, *mut c_void, f64, *const c_void) -> Status,
    edit_begin: unsafe extern "C" fn(*mut c_void, *const c_char) -> Status,
    edit_end: unsafe extern "C" fn(*mut c_void) -> Status,
}

static PARAMETER_SUITE: ParameterSuite = ParameterSuite {
    define: param_define,
    get_handle: param_get_handle,
    set_get_property_set: param_set_get_property_set,
    get_property_set: param_get_property_set,
    get_value: mms_ofx_param_get_value,
    get_value_at_time: mms_ofx_param_get_value_at_time,
    get_derivative: mms_ofx_param_get_derivative,
    get_integral: mms_ofx_param_get_integral,
    set_value: mms_ofx_param_set_value,
    set_value_at_time: mms_ofx_param_set_value_at_time,
    get_num_keys: param_get_num_keys,
    get_key_time: param_get_key_time,
    get_key_index: param_get_key_index,
    delete_key: param_delete_key,
    delete_all_keys: param_delete_all_keys,
    copy: param_copy,
    edit_begin: param_edit_begin,
    edit_end: param_edit_end,
};

unsafe extern "C" fn memory_alloc(_h: *mut c_void, bytes: usize, out: *mut *mut c_void) -> Status {
    let ptr = unsafe { libc::malloc(bytes.max(1)) };
    if ptr.is_null() {
        return 8;
    }
    unsafe { *out = ptr };
    OK
}

unsafe extern "C" fn memory_free(ptr: *mut c_void) -> Status {
    unsafe { libc::free(ptr) };
    OK
}

#[repr(C)]
pub struct MemorySuite {
    alloc: unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> Status,
    free: unsafe extern "C" fn(*mut c_void) -> Status,
}

static MEMORY_SUITE: MemorySuite = MemorySuite { alloc: memory_alloc, free: memory_free };

type ThreadFunction = unsafe extern "C" fn(c_uint, c_uint, *mut c_void);

thread_local! {
    static THREAD_INDEX: std::cell::Cell<(c_uint, bool)> = const { std::cell::Cell::new((0, false)) };
}

struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

impl SendPtr {
    fn get(&self) -> *mut c_void {
        self.0
    }
}

pub fn cpus() -> c_uint {
    std::thread::available_parallelism().map_or(1, |n| n.get()).saturating_sub(2).clamp(1, 16) as c_uint
}

pub const STACK: usize = 64 << 20;

pub fn background() {
    crate::platform::lower_thread_priority();
}

unsafe extern "C" fn multi_thread(func: ThreadFunction, count: c_uint, arg: *mut c_void) -> Status {
    let count = count.max(1);
    let workers = count.min(cpus()).max(1);
    let shared = SendPtr(arg);
    let run = |i: c_uint, spawned: bool| {
        let before = THREAD_INDEX.with(|t| t.replace((i, spawned)));
        unsafe { func(i, count, shared.get()) };
        THREAD_INDEX.with(|t| t.set(before));
    };
    std::thread::scope(|s| {
        for w in 1..workers {
            let run = &run;
            let work = move || {
                for i in (w..count).step_by(workers as usize) {
                    run(i, true);
                }
            };
            if std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, work).is_err() {
                work();
            }
        }
        for i in (0..count).step_by(workers as usize) {
            run(i, i != 0);
        }
    });
    OK
}

unsafe extern "C" fn multi_thread_num_cpus(out: *mut c_uint) -> Status {
    unsafe { *out = cpus() };
    OK
}

unsafe extern "C" fn multi_thread_index(out: *mut c_uint) -> Status {
    unsafe { *out = THREAD_INDEX.with(|t| t.get().0) };
    OK
}

unsafe extern "C" fn multi_thread_is_spawned() -> c_int {
    THREAD_INDEX.with(|t| t.get().1) as c_int
}

struct Lock {
    held: AtomicBool,
    owner: std::sync::atomic::AtomicU64,
    depth: std::sync::atomic::AtomicU32,
}

fn thread_id() -> u64 {
    thread_local! { static ID: u64 = { static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1); NEXT.fetch_add(1, Ordering::Relaxed) } }
    ID.with(|id| *id)
}

unsafe extern "C" fn mutex_create(out: *mut *mut c_void, _count: c_int) -> Status {
    let lock = Box::new(Lock { held: AtomicBool::new(false), owner: 0.into(), depth: 0.into() });
    unsafe { *out = Box::into_raw(lock) as *mut c_void };
    OK
}

unsafe extern "C" fn mutex_destroy(m: *mut c_void) -> Status {
    if !m.is_null() {
        drop(unsafe { Box::from_raw(m as *mut Lock) });
    }
    OK
}

unsafe fn try_lock(m: *mut c_void) -> bool {
    let Some(lock) = (unsafe { (m as *mut Lock).as_ref() }) else { return false };
    let me = thread_id();
    if lock.held.load(Ordering::Acquire) && lock.owner.load(Ordering::Relaxed) == me {
        lock.depth.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    if lock.held.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
        lock.owner.store(me, Ordering::Relaxed);
        lock.depth.store(1, Ordering::Relaxed);
        return true;
    }
    false
}

unsafe extern "C" fn mutex_lock(m: *mut c_void) -> Status {
    while !unsafe { try_lock(m) } {
        std::thread::yield_now();
    }
    OK
}

unsafe extern "C" fn mutex_unlock(m: *mut c_void) -> Status {
    let Some(lock) = (unsafe { (m as *mut Lock).as_ref() }) else { return BAD_HANDLE };
    if lock.depth.fetch_sub(1, Ordering::Relaxed) == 1 {
        lock.owner.store(0, Ordering::Relaxed);
        lock.held.store(false, Ordering::Release);
    }
    OK
}

unsafe extern "C" fn mutex_try_lock(m: *mut c_void) -> Status {
    if unsafe { try_lock(m) } { OK } else { FAILED }
}

#[repr(C)]
pub struct MultiThreadSuite {
    multi_thread: unsafe extern "C" fn(ThreadFunction, c_uint, *mut c_void) -> Status,
    num_cpus: unsafe extern "C" fn(*mut c_uint) -> Status,
    index: unsafe extern "C" fn(*mut c_uint) -> Status,
    is_spawned: unsafe extern "C" fn() -> c_int,
    mutex_create: unsafe extern "C" fn(*mut *mut c_void, c_int) -> Status,
    mutex_destroy: unsafe extern "C" fn(*mut c_void) -> Status,
    mutex_lock: unsafe extern "C" fn(*mut c_void) -> Status,
    mutex_unlock: unsafe extern "C" fn(*mut c_void) -> Status,
    mutex_try_lock: unsafe extern "C" fn(*mut c_void) -> Status,
}

static MULTI_THREAD_SUITE: MultiThreadSuite = MultiThreadSuite {
    multi_thread,
    num_cpus: multi_thread_num_cpus,
    index: multi_thread_index,
    is_spawned: multi_thread_is_spawned,
    mutex_create,
    mutex_destroy,
    mutex_lock,
    mutex_unlock,
    mutex_try_lock,
};

pub static MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn record(kind: &str, format: *const c_char) {
    let text = unsafe { text(format) }.trim().to_string();
    debug(&format!("message {kind}: {text}"));
    if kind.contains("Error") || kind.contains("Fatal") || kind.contains("Warning") {
        let mut messages = MESSAGES.lock().unwrap();
        messages.push(text);
        if messages.len() > 32 {
            messages.remove(0);
        }
    }
}

unsafe extern "C" fn message(_h: *mut c_void, kind: *const c_char, _id: *const c_char, format: *const c_char) -> Status {
    record(unsafe { text(kind) }, format);
    REPLY_DEFAULT
}

unsafe extern "C" fn set_persistent_message(_h: *mut c_void, kind: *const c_char, _id: *const c_char, format: *const c_char) -> Status {
    record(unsafe { text(kind) }, format);
    OK
}

unsafe extern "C" fn clear_persistent_message(_h: *mut c_void) -> Status {
    OK
}

#[repr(C)]
pub struct MessageSuite {
    message: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char) -> Status,
    set_persistent: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char) -> Status,
    clear_persistent: unsafe extern "C" fn(*mut c_void) -> Status,
}

static MESSAGE_SUITE: MessageSuite = MessageSuite { message, set_persistent: set_persistent_message, clear_persistent: clear_persistent_message };

unsafe extern "C" fn progress_start(_h: *mut c_void, _label: *const c_char) -> Status {
    OK
}

unsafe extern "C" fn progress_update(_h: *mut c_void, _progress: f64) -> Status {
    OK
}

unsafe extern "C" fn progress_end(_h: *mut c_void) -> Status {
    OK
}

unsafe extern "C" fn progress_start_v2(_h: *mut c_void, _label: *const c_char, _id: *const c_char) -> Status {
    OK
}

#[repr(C)]
pub struct ProgressSuite {
    start: unsafe extern "C" fn(*mut c_void, *const c_char) -> Status,
    update: unsafe extern "C" fn(*mut c_void, f64) -> Status,
    end: unsafe extern "C" fn(*mut c_void) -> Status,
}

#[repr(C)]
pub struct ProgressSuiteV2 {
    start: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> Status,
    update: unsafe extern "C" fn(*mut c_void, f64) -> Status,
    end: unsafe extern "C" fn(*mut c_void) -> Status,
}

static PROGRESS_SUITE: ProgressSuite = ProgressSuite { start: progress_start, update: progress_update, end: progress_end };
static PROGRESS_SUITE_V2: ProgressSuiteV2 = ProgressSuiteV2 { start: progress_start_v2, update: progress_update, end: progress_end };

pub static TIME: Mutex<f64> = Mutex::new(0.0);

unsafe extern "C" fn timeline_get_time(_h: *mut c_void, out: *mut f64) -> Status {
    unsafe { *out = *TIME.lock().unwrap() };
    OK
}

unsafe extern "C" fn timeline_goto_time(_h: *mut c_void, _t: f64) -> Status {
    OK
}

unsafe extern "C" fn timeline_get_bounds(_h: *mut c_void, first: *mut f64, last: *mut f64) -> Status {
    unsafe {
        *first = 0.0;
        *last = 1e6;
    }
    OK
}

#[repr(C)]
pub struct TimeLineSuite {
    get_time: unsafe extern "C" fn(*mut c_void, *mut f64) -> Status,
    goto_time: unsafe extern "C" fn(*mut c_void, f64) -> Status,
    get_bounds: unsafe extern "C" fn(*mut c_void, *mut f64, *mut f64) -> Status,
}

static TIMELINE_SUITE: TimeLineSuite = TimeLineSuite { get_time: timeline_get_time, goto_time: timeline_goto_time, get_bounds: timeline_get_bounds };

fn curve(p: *mut c_void, index: c_int) -> Option<&'static mut Vec<(f64, f64)>> {
    let param = unsafe { (p as *mut Param).as_mut() }?;
    let index = usize::try_from(index).ok()?;
    if param.curves.len() <= index {
        let dims = param.props.get_int("OfxParamPropParametricDimension", 0).unwrap_or(1).max(1) as usize;
        if index >= dims.max(param.curves.len()) {
            return None;
        }
        param.curves.resize(index + 1, Vec::new());
    }
    param.curves.get_mut(index)
}

unsafe extern "C" fn parametric_value(p: *mut c_void, index: c_int, _time: f64, x: f64, out: *mut f64) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    unsafe { *out = evaluate(points, x) };
    OK
}

unsafe extern "C" fn parametric_count(p: *mut c_void, index: c_int, _time: f64, out: *mut c_int) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    unsafe { *out = points.len() as c_int };
    OK
}

unsafe extern "C" fn parametric_nth(p: *mut c_void, index: c_int, _time: f64, nth: c_int, key: *mut f64, value: *mut f64) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    let Some(&(x, y)) = usize::try_from(nth).ok().and_then(|n| points.get(n)) else { return BAD_INDEX };
    unsafe {
        *key = x;
        *value = y;
    }
    OK
}

fn sort_points(points: &mut [(f64, f64)]) {
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
}

unsafe extern "C" fn parametric_set_nth(p: *mut c_void, index: c_int, _time: f64, nth: c_int, key: f64, value: f64, _animate: bool) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    let Some(point) = usize::try_from(nth).ok().and_then(|n| points.get_mut(n)) else { return BAD_INDEX };
    *point = (key, value);
    sort_points(points);
    OK
}

unsafe extern "C" fn parametric_add(p: *mut c_void, index: c_int, _time: f64, key: f64, value: f64, _animate: bool) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    match points.iter_mut().find(|q| (q.0 - key).abs() < 1e-9) {
        Some(q) => q.1 = value,
        None => points.push((key, value)),
    }
    sort_points(points);
    OK
}

unsafe extern "C" fn parametric_delete(p: *mut c_void, index: c_int, nth: c_int) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    match usize::try_from(nth).ok().filter(|n| *n < points.len()) {
        Some(n) => {
            points.remove(n);
            OK
        }
        None => BAD_INDEX,
    }
}

unsafe extern "C" fn parametric_clear(p: *mut c_void, index: c_int) -> Status {
    let Some(points) = curve(p, index) else { return BAD_INDEX };
    points.clear();
    OK
}

#[repr(C)]
pub struct ParametricSuite {
    value: unsafe extern "C" fn(*mut c_void, c_int, f64, f64, *mut f64) -> Status,
    count: unsafe extern "C" fn(*mut c_void, c_int, f64, *mut c_int) -> Status,
    nth: unsafe extern "C" fn(*mut c_void, c_int, f64, c_int, *mut f64, *mut f64) -> Status,
    set_nth: unsafe extern "C" fn(*mut c_void, c_int, f64, c_int, f64, f64, bool) -> Status,
    add: unsafe extern "C" fn(*mut c_void, c_int, f64, f64, f64, bool) -> Status,
    delete: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> Status,
    clear: unsafe extern "C" fn(*mut c_void, c_int) -> Status,
}

static PARAMETRIC_SUITE: ParametricSuite = ParametricSuite {
    value: parametric_value,
    count: parametric_count,
    nth: parametric_nth,
    set_nth: parametric_set_nth,
    add: parametric_add,
    delete: parametric_delete,
    clear: parametric_clear,
};

unsafe extern "C" fn fetch_suite(_host: *mut c_void, name: *const c_char, version: c_int) -> *const c_void {
    let name = unsafe { text(name) };
    let suite: *const c_void = match (name, version) {
        ("OfxPropertySuite", 1) => &PROPERTY_SUITE as *const _ as *const c_void,
        ("OfxImageEffectSuite", 1) => &IMAGE_EFFECT_SUITE as *const _ as *const c_void,
        ("OfxParameterSuite", 1) => &PARAMETER_SUITE as *const _ as *const c_void,
        ("OfxMemorySuite", 1) => &MEMORY_SUITE as *const _ as *const c_void,
        ("OfxMultiThreadSuite", 1) => &MULTI_THREAD_SUITE as *const _ as *const c_void,
        ("OfxMessageSuite", 1 | 2) => &MESSAGE_SUITE as *const _ as *const c_void,
        ("OfxProgressSuite", 1) => &PROGRESS_SUITE as *const _ as *const c_void,
        ("OfxProgressSuite", 2) => &PROGRESS_SUITE_V2 as *const _ as *const c_void,
        ("OfxTimeLineSuite", 1) => &TIMELINE_SUITE as *const _ as *const c_void,
        ("OfxParametricParameterSuite", 1) => &PARAMETRIC_SUITE as *const _ as *const c_void,
        _ => std::ptr::null(),
    };
    if suite.is_null() {
        debug(&format!("missing suite {name} v{version}"));
    }
    suite
}

#[repr(C)]
pub struct OfxHost {
    pub host: *mut c_void,
    pub fetch_suite: unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> *const c_void,
}

#[repr(C)]
pub struct OfxPlugin {
    pub api: *const c_char,
    pub api_version: c_int,
    pub identifier: *const c_char,
    pub version_major: c_uint,
    pub version_minor: c_uint,
    pub set_host: Option<unsafe extern "C" fn(*const OfxHost)>,
    pub main_entry: Option<unsafe extern "C" fn(*const c_char, *const c_void, *mut c_void, *mut c_void) -> Status>,
}

pub fn host() -> *const OfxHost {
    static HOST: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
    let (host, _) = *HOST.get_or_init(|| {
        let mut props = PropSet::default();
        props.strs("OfxPropType", &["OfxTypeImageEffectHost"]);
        props.strs("OfxPropName", &["org.mms.host"]);
        props.strs("OfxImageEffectHostPropNativeOrigin", &["kOfxImageEffectHostPropNativeOriginBottomLeft"]);
        props.strs("OfxPropLabel", &["mms"]);
        props.ints("OfxPropAPIVersion", &[1, 4]);
        props.ints("OfxPropVersion", &[0, 1, 0]);
        props.strs("OfxPropVersionLabel", &[env!("CARGO_PKG_VERSION")]);
        props.ints("OfxImageEffectHostPropIsBackground", &[0]);
        props.ints("OfxImageEffectPropSupportsOverlays", &[0]);
        props.ints("OfxImageEffectPropSupportsMultiResolution", &[0]);
        props.ints("OfxImageEffectPropSupportsTiles", &[0]);
        props.ints("OfxImageEffectPropTemporalClipAccess", &[1]);
        props.strs("OfxImageEffectPropSupportedComponents", &["OfxImageComponentRGBA"]);
        props.strs("OfxImageEffectPropSupportedContexts", &["OfxImageEffectContextFilter", "OfxImageEffectContextGeneral"]);
        props.strs("OfxImageEffectPropSupportedPixelDepths", &[FLOAT, SHORT, BYTE]);
        props.ints("OfxImageEffectPropMultipleClipDepths", &[0]);
        props.ints("OfxImageEffectPropSupportsMultipleClipPARs", &[0]);
        props.ints("OfxImageEffectPropSetableFrameRate", &[0]);
        props.ints("OfxImageEffectPropSetableFielding", &[0]);
        props.ints("OfxImageEffectInstancePropSequentialRender", &[0]);
        props.ints("OfxParamHostPropSupportsCustomInteract", &[0]);
        props.ints("OfxParamHostPropSupportsStringAnimation", &[0]);
        props.ints("OfxParamHostPropSupportsChoiceAnimation", &[0]);
        props.ints("OfxParamHostPropSupportsBooleanAnimation", &[0]);
        props.ints("OfxParamHostPropSupportsCustomAnimation", &[0]);
        props.ints("OfxParamHostPropSupportsStrChoice", &[1]);
        props.ints("OfxParamHostPropSupportsStrChoiceAnimation", &[0]);
        props.ints("OfxParamHostPropSupportsParametricAnimation", &[0]);
        props.ints("OfxParamHostPropMaxParameters", &[-1]);
        props.ints("OfxParamHostPropMaxPages", &[0]);
        props.ints("OfxParamHostPropPageRowColumnCount", &[0, 0]);
        props.ptr("OfxPropHostOSHandle", std::ptr::null_mut());
        props.strs("OfxImageEffectPropOpenGLRenderSupported", &["false"]);
        props.strs("OfxImageEffectPropCudaRenderSupported", &["false"]);
        props.strs("OfxImageEffectPropCudaStreamSupported", &["false"]);
        props.strs("OfxImageEffectPropMetalRenderSupported", &["false"]);
        props.strs("OfxImageEffectPropOpenCLRenderSupported", &["false"]);
        props.strs("OfxImageEffectPropOpenCLSupported", &["false"]);
        props.strs("OfxImageEffectPropColourManagementStyle", &["OfxImageEffectColourManagementNone"]);
        props.ints("OfxImageEffectPropRenderQualityDraft", &[0]);
        props.ints("OfxImageEffectPropNoSpatialAwareness", &[0]);
        let props = Box::into_raw(Box::new(props));
        let host = Box::into_raw(Box::new(OfxHost { host: props as *mut c_void, fetch_suite }));
        (host as usize, props as usize)
    });
    host as *const OfxHost
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(kind: &str) -> Param {
        Param { props: PropSet::default(), name: kind.into(), kind: kind.into(), values: [0.0; 4], text: CString::default(), curves: Vec::new() }
    }

    #[test]
    fn variadic_value_calls_reach_the_parameter() {
        let suite = &PARAMETER_SUITE;
        let mut double = param("OfxParamTypeDouble2D");
        let p = &mut double as *mut Param as *mut c_void;
        let (mut x, mut y) = (0.0f64, 0.0f64);
        unsafe {
            assert_eq!((suite.set_value)(p, 0.25f64, -3.5f64), OK);
            assert_eq!((suite.get_value)(p, &mut x as *mut f64, &mut y as *mut f64), OK);
        }
        assert_eq!((x, y), (0.25, -3.5));
        unsafe { (suite.set_value_at_time)(p, 2.0f64, 1.5f64, 4.0f64) };
        unsafe { (suite.get_integral)(p, 1.0f64, 3.0f64, &mut x as *mut f64, &mut y as *mut f64) };
        assert_eq!((x, y), (3.0, 8.0));

        let mut choice = param("OfxParamTypeChoice");
        let p = &mut choice as *mut Param as *mut c_void;
        let mut picked: c_int = 0;
        unsafe {
            (suite.set_value)(p, 7 as c_int);
            (suite.get_value_at_time)(p, 0.0f64, &mut picked as *mut c_int);
        }
        assert_eq!(picked, 7);

        let mut label = param("OfxParamTypeString");
        let p = &mut label as *mut Param as *mut c_void;
        let mut out: *const c_char = std::ptr::null();
        unsafe {
            (suite.set_value)(p, c"hello".as_ptr());
            (suite.get_value)(p, &mut out as *mut *const c_char);
            assert_eq!(CStr::from_ptr(out).to_str(), Ok("hello"));
        }
    }
}

#[cfg(test)]
mod depth_tests {
    use super::*;

    #[test]
    fn plugins_get_their_deepest_supported_depth() {
        assert_eq!(best_depth(&[]), FLOAT);
        assert_eq!(best_depth(&[BYTE.to_string()]), BYTE);
        assert_eq!(best_depth(&[BYTE.to_string(), SHORT.to_string()]), SHORT);
        assert_eq!(best_depth(&[BYTE.to_string(), FLOAT.to_string()]), FLOAT);
    }

    #[test]
    fn integer_depths_round_trip_within_a_step() {
        let pixels = [0.0, 0.25, 0.5, 1.0, 1.5, -0.2];
        for (depth, step) in [(BYTE, 1.0 / 255.0), (SHORT, 1.0 / 65535.0)] {
            let bytes = to_depth(&pixels, depth);
            assert_eq!(bytes.len(), pixels.len() * depth_bytes(depth));
            let mut back = [0f32; 6];
            from_depth(&bytes, depth, &mut back);
            for (a, b) in pixels.iter().zip(back) {
                assert!((a.clamp(0.0, 1.0) - b).abs() <= step, "{depth}: {a} came back as {b}");
            }
        }
    }
}
