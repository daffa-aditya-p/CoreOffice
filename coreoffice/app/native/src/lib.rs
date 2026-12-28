//! CoreOffice JNI bridge.
//!
//! Kotlin (UI thread) -> JNI exports here -> mpsc channel -> one dedicated
//! LOK thread that owns `coreoffice_lok::Office`/`Document` -> engine
//! `liblo-native-code.so` via its exported `libreofficekit_hook`.
//!
//! Why a separate crate from coreoffice-lok: the wrapper stays a pure,
//! host-testable LOK binding; everything Android/JNI/threading lives here.
//!
//! Engine entry point, verified 2026-12-28 with `nm -D` on the artifact
//! from Actions run 52084138622: `liblo-native-code.so` exports
//! `libreofficekit_hook` (and `libreofficekit_hook_2`), the single-.so
//! equivalent of `lok_init` from LibreOfficeKitInit.h. Kotlin loads the
//! engine with System.loadLibrary first; we dlopen it again (refcounted,
//! already resident) and dlsym the hook.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};

use coreoffice_lok::{CallbackState, Document, LokError, Office};

// ------------------------------------------------------------------ engine

/// What the LOK thread needs from an engine. Real impl wraps LOK;
/// tests substitute a fake, so dispatch/error logic runs on host.
trait Engine: Send {
    /// Returns the handle plus the callback state registered on the
    /// document, so callers can poll invalidations without going
    /// through the LOK thread.
    fn open(&mut self, url: &str) -> Result<(i64, CallbackState), String>;
    fn paint_tile(
        &mut self,
        doc: i64,
        w_px: i32,
        h_px: i32,
        x_tw: i32,
        y_tw: i32,
        w_tw: i32,
        h_tw: i32,
    ) -> Result<Vec<u8>, String>;
    fn doc_size(&mut self, doc: i64) -> Result<(i64, i64), String>;
    fn post_key(&mut self, doc: i64, kind: i32, char_code: i32, key_code: i32) -> Result<(), String>;
    fn post_mouse(
        &mut self,
        doc: i64,
        kind: i32,
        x_tw: i32,
        y_tw: i32,
        count: i32,
        buttons: i32,
        modifier: i32,
    ) -> Result<(), String>;
    fn post_uno(&mut self, doc: i64, command: &str, args: &str) -> Result<(), String>;
    fn save_as(&mut self, doc: i64, url: &str, format: &str) -> Result<(), String>;
    fn close(&mut self, doc: i64) -> Result<(), String>;
}

struct LokEngine {
    office: Office,
    docs: HashMap<i64, Document>,
    next_id: i64,
}

// SAFETY: LokEngine is moved exactly once, into the dedicated LOK
// thread at spawn, and every Office/Document call after that happens on
// that thread only (commands arrive over the channel). The raw pointers
// inside Office/Document are never touched from two threads.
unsafe impl Send for LokEngine {}

fn err(e: LokError) -> String {
    e.to_string()
}

impl LokEngine {
    fn doc(&self, id: i64) -> Result<&Document, String> {
        self.docs.get(&id).ok_or_else(|| format!("no document handle {id}"))
    }
}

impl Engine for LokEngine {
    fn open(&mut self, url: &str) -> Result<(i64, CallbackState), String> {
        let mut doc = self.office.load(url).map_err(err)?;
        // Register before initializeForRendering so its invalidations
        // are captured. A too-old engine without registerCallback
        // degrades to manual repaint (sequence never moves) instead
        // of failing the open; the log line makes that visible.
        let state = CallbackState::new();
        if let Err(e) = doc.register_callback(state.clone()) {
            eprintln!("coreoffice: registerCallback unavailable ({e}); manual repaint only");
        }
        doc.initialize_for_rendering("").map_err(err)?;
        self.next_id += 1;
        let id = self.next_id;
        self.docs.insert(id, doc);
        Ok((id, state))
    }
    fn paint_tile(&mut self, doc: i64, w: i32, h: i32, x: i32, y: i32, tw: i32, th: i32) -> Result<Vec<u8>, String> {
        self.doc(doc)?.paint_tile(w, h, x, y, tw, th).map_err(err)
    }
    fn doc_size(&mut self, doc: i64) -> Result<(i64, i64), String> {
        self.doc(doc)?.size_twips().map_err(err)
    }
    fn post_key(&mut self, doc: i64, kind: i32, ch: i32, key: i32) -> Result<(), String> {
        self.doc(doc)?.post_key_event(kind, ch, key).map_err(err)
    }
    fn post_mouse(&mut self, doc: i64, kind: i32, x: i32, y: i32, n: i32, b: i32, m: i32) -> Result<(), String> {
        self.doc(doc)?.post_mouse_event(kind, x, y, n, b, m).map_err(err)
    }
    fn post_uno(&mut self, doc: i64, command: &str, args: &str) -> Result<(), String> {
        self.doc(doc)?.post_uno_command(command, args).map_err(err)
    }
    fn save_as(&mut self, doc: i64, url: &str, format: &str) -> Result<(), String> {
        self.doc(doc)?.save_as(url, format, "").map_err(err)
    }
    fn close(&mut self, doc: i64) -> Result<(), String> {
        // Dropping the Document calls LOK destroy exactly once.
        self.docs.remove(&doc).map(|_| ()).ok_or_else(|| format!("no document handle {doc}"))
    }
}

// ------------------------------------------------------------- LOK thread

enum Command {
    Open { url: String, reply: SyncSender<Result<(i64, CallbackState), String>> },
    PaintTile { doc: i64, w: i32, h: i32, x: i32, y: i32, tw: i32, th: i32, reply: SyncSender<Result<Vec<u8>, String>> },
    DocSize { doc: i64, reply: SyncSender<Result<(i64, i64), String>> },
    PostKey { doc: i64, kind: i32, ch: i32, key: i32, reply: SyncSender<Result<(), String>> },
    PostMouse { doc: i64, kind: i32, x: i32, y: i32, n: i32, b: i32, m: i32, reply: SyncSender<Result<(), String>> },
    PostUno { doc: i64, command: String, args: String, reply: SyncSender<Result<(), String>> },
    SaveAs { doc: i64, url: String, format: String, reply: SyncSender<Result<(), String>> },
    Close { doc: i64, reply: SyncSender<Result<(), String>> },
    Shutdown { reply: SyncSender<()> },
}

/// Handle to the LOK thread. Cloneable sender; every call blocks the
/// calling (UI/JNI) thread until the LOK thread answers, which keeps
/// ordering trivially correct for this slice.
#[derive(Clone)]
struct LokThread {
    tx: Sender<Command>,
    /// Per-document callback states, shared with the JNI pollers.
    /// Polling reads atomics through this registry and never queues
    /// behind paintTile on the LOK thread — that is the whole point
    /// of the polling design (a JNI upcall from the engine thread
    /// would need JVM attach + a global ref + posting to the UI
    /// looper, for the same repaint a 100 ms poll already delivers).
    callbacks: Arc<Mutex<HashMap<i64, CallbackState>>>,
}

impl LokThread {
    fn spawn<E: Engine + 'static>(mut engine: E) -> LokThread {
        let (tx, rx): (Sender<Command>, Receiver<Command>) = channel();
        std::thread::Builder::new()
            .name("coreoffice-lok".into())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        Command::Open { url, reply } => { let _ = reply.send(engine.open(&url)); }
                        Command::PaintTile { doc, w, h, x, y, tw, th, reply } => {
                            let _ = reply.send(engine.paint_tile(doc, w, h, x, y, tw, th));
                        }
                        Command::DocSize { doc, reply } => { let _ = reply.send(engine.doc_size(doc)); }
                        Command::PostKey { doc, kind, ch, key, reply } => {
                            let _ = reply.send(engine.post_key(doc, kind, ch, key));
                        }
                        Command::PostMouse { doc, kind, x, y, n, b, m, reply } => {
                            let _ = reply.send(engine.post_mouse(doc, kind, x, y, n, b, m));
                        }
                        Command::PostUno { doc, command, args, reply } => {
                            let _ = reply.send(engine.post_uno(doc, &command, &args));
                        }
                        Command::SaveAs { doc, url, format, reply } => {
                            let _ = reply.send(engine.save_as(doc, &url, &format));
                        }
                        Command::Close { doc, reply } => { let _ = reply.send(engine.close(doc)); }
                        Command::Shutdown { reply } => {
                            drop(engine); // documents, then office, destroyed here
                            let _ = reply.send(());
                            return;
                        }
                    }
                }
            })
            .expect("spawn LOK thread");
        LokThread { tx, callbacks: Arc::new(Mutex::new(HashMap::new())) }
    }

    fn call<T>(&self, make: impl FnOnce(SyncSender<Result<T, String>>) -> Command) -> Result<T, String> {
        let (reply_tx, reply_rx) = sync_channel(1);
        self.tx.send(make(reply_tx)).map_err(|_| "LOK thread is gone".to_string())?;
        reply_rx.recv().map_err(|_| "LOK thread dropped the reply".to_string())?
    }

    fn open(&self, url: String) -> Result<i64, String> {
        let (id, state) = self.call(|reply| Command::Open { url, reply })?;
        if let Ok(mut map) = self.callbacks.lock() {
            map.insert(id, state);
        }
        Ok(id)
    }
    /// Current repaint sequence for `doc`, or None if unknown/closed.
    /// Atomic read; does not touch the LOK thread.
    fn repaint_seq(&self, doc: i64) -> Option<u64> {
        self.callbacks.lock().ok()?.get(&doc).map(|s| s.repaint_seq())
    }
    fn last_state_changed(&self, doc: i64) -> Option<String> {
        self.callbacks
            .lock()
            .ok()?
            .get(&doc)
            .and_then(|s| s.snapshot().last_state_changed)
    }
    fn paint_tile(&self, doc: i64, w: i32, h: i32, x: i32, y: i32, tw: i32, th: i32) -> Result<Vec<u8>, String> {
        self.call(|reply| Command::PaintTile { doc, w, h, x, y, tw, th, reply })
    }
    fn doc_size(&self, doc: i64) -> Result<(i64, i64), String> {
        self.call(|reply| Command::DocSize { doc, reply })
    }
    fn post_key(&self, doc: i64, kind: i32, ch: i32, key: i32) -> Result<(), String> {
        self.call(|reply| Command::PostKey { doc, kind, ch, key, reply })
    }
    fn post_mouse(&self, doc: i64, kind: i32, x: i32, y: i32, n: i32, b: i32, m: i32) -> Result<(), String> {
        self.call(|reply| Command::PostMouse { doc, kind, x, y, n, b, m, reply })
    }
    fn post_uno(&self, doc: i64, command: String, args: String) -> Result<(), String> {
        self.call(|reply| Command::PostUno { doc, command, args, reply })
    }
    fn save_as(&self, doc: i64, url: String, format: String) -> Result<(), String> {
        self.call(|reply| Command::SaveAs { doc, url, format, reply })
    }
    fn close(&self, doc: i64) -> Result<(), String> {
        self.call(|reply| Command::Close { doc, reply })?;
        if let Ok(mut map) = self.callbacks.lock() {
            map.remove(&doc);
        }
        Ok(())
    }
    fn shutdown(&self) {
        let (reply_tx, reply_rx) = sync_channel(1);
        if self.tx.send(Command::Shutdown { reply: reply_tx }).is_ok() {
            let _ = reply_rx.recv();
        }
        if let Ok(mut map) = self.callbacks.lock() {
            map.clear();
        }
    }
}

// ------------------------------------------------------------------- init

static LOK: OnceLock<Mutex<Option<LokThread>>> = OnceLock::new();
static LAST_ERROR: OnceLock<Mutex<String>> = OnceLock::new();

fn set_error(msg: String) {
    let cell = LAST_ERROR.get_or_init(|| Mutex::new(String::new()));
    if let Ok(mut slot) = cell.lock() {
        *slot = msg;
    }
}

fn last_error() -> String {
    LAST_ERROR
        .get()
        .and_then(|c| c.lock().ok().map(|s| s.clone()))
        .unwrap_or_default()
}

fn lok() -> Result<LokThread, String> {
    let cell = LOK.get_or_init(|| Mutex::new(None));
    let guard = cell.lock().map_err(|_| "LOK state poisoned".to_string())?;
    guard.clone().ok_or_else(|| "nativeInit not called".to_string())
}

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

const RTLD_NOW: c_int = 2;

/// `LibreOfficeKit* libreofficekit_hook(const char* install_path)`.
type LokHook = unsafe extern "C" fn(*const c_char) -> *mut coreoffice_lok::LibreOfficeKit;

fn init_engine(install_path: &str) -> Result<(), String> {
    let cell = LOK.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().map_err(|_| "LOK state poisoned".to_string())?;
    if guard.is_some() {
        return Ok(()); // idempotent: Activity recreation re-calls init
    }
    let lib = CString::new("liblo-native-code.so").map_err(|_| "bad lib name")?;
    // SAFETY: NUL-terminated name; engine already loaded by Kotlin, so
    // this just bumps the refcount and gives us a handle for dlsym.
    let handle = unsafe { dlopen(lib.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        // SAFETY: dlerror returns a static string or null.
        let msg = unsafe {
            let p = dlerror();
            if p.is_null() { "dlopen failed".into() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        return Err(format!("dlopen liblo-native-code.so: {msg}"));
    }
    let sym = CString::new("libreofficekit_hook").map_err(|_| "bad symbol")?;
    // SAFETY: handle is live; symbol verified exported from the artifact.
    let hook_ptr = unsafe { dlsym(handle, sym.as_ptr()) };
    if hook_ptr.is_null() {
        return Err("libreofficekit_hook not found in engine".into());
    }
    // SAFETY: hook_ptr has the documented LOK hook signature.
    let hook: LokHook = unsafe { std::mem::transmute(hook_ptr) };
    let path = CString::new(install_path).map_err(|_| "install path has interior NUL")?;
    // SAFETY: path NUL-terminated; hook returns owned office or null.
    let raw = unsafe { hook(path.as_ptr()) };
    // SAFETY: raw is null or a live office we now own.
    let office = unsafe { Office::from_raw(raw) }
        .ok_or_else(|| "libreofficekit_hook returned null".to_string())?;
    let version = office.version_info().ok().flatten().unwrap_or_default();
    eprintln!("coreoffice: engine init ok, version_info={version}");
    *guard = Some(LokThread::spawn(LokEngine { office, docs: HashMap::new(), next_id: 0 }));
    Ok(())
}

// -------------------------------------------------------------------- JNI
//
// Minimal raw JNI: JNIEnv is a pointer to a vtable of function pointers
// whose order is fixed by jni.h. Only the slots used here are named by
// index; indices counted from the jni.h field order (reserved0..3,
// GetVersion=4, ...). No jni crate: zero dependencies, and these indices
// are asserted in tests so a typo is visible, not silent.

mod jni {
    use std::ffi::{c_char, c_int, c_void};

    pub type JNIEnv = *mut *const usize; // *mut vtable
    pub type JObject = *mut c_void;
    pub type JString = JObject;
    pub type JByteArray = JObject;

    pub const GET_STRING_UTF_CHARS: usize = 169;
    pub const RELEASE_STRING_UTF_CHARS: usize = 170;
    pub const NEW_STRING_UTF: usize = 167;
    pub const NEW_BYTE_ARRAY: usize = 176;
    pub const SET_BYTE_ARRAY_REGION: usize = 208;

    type GetStringUtfChars = unsafe extern "C" fn(JNIEnv, JString, *mut u8) -> *const c_char;
    type ReleaseStringUtfChars = unsafe extern "C" fn(JNIEnv, JString, *const c_char);
    type NewStringUtf = unsafe extern "C" fn(JNIEnv, *const c_char) -> JString;
    type NewByteArray = unsafe extern "C" fn(JNIEnv, c_int) -> JByteArray;
    type SetByteArrayRegion = unsafe extern "C" fn(JNIEnv, JByteArray, c_int, c_int, *const i8);

    unsafe fn slot<T>(env: JNIEnv, index: usize) -> T {
        // SAFETY: env is the JNIEnv handed to a native method; its vtable
        // has >230 slots, all function pointers.
        let f = unsafe { *(*env).add(index) };
        // SAFETY: caller names the exact jni.h signature for this index.
        unsafe { std::mem::transmute_copy(&f) }
    }

    /// Copy a Java string out. Null in, None out; never panics.
    pub unsafe fn string(env: JNIEnv, s: JString) -> Option<String> {
        if env.is_null() || s.is_null() {
            return None;
        }
        // SAFETY: indices/signatures per jni.h; chars released below.
        unsafe {
            let get: GetStringUtfChars = slot(env, GET_STRING_UTF_CHARS);
            let chars = get(env, s, std::ptr::null_mut());
            if chars.is_null() {
                return None;
            }
            let out = std::ffi::CStr::from_ptr(chars).to_string_lossy().into_owned();
            let release: ReleaseStringUtfChars = slot(env, RELEASE_STRING_UTF_CHARS);
            release(env, s, chars);
            Some(out)
        }
    }

    pub unsafe fn new_string(env: JNIEnv, s: &str) -> JString {
        if env.is_null() {
            return std::ptr::null_mut();
        }
        match std::ffi::CString::new(s) {
            Ok(c) => {
                // SAFETY: index/signature per jni.h; c NUL-terminated.
                let f: NewStringUtf = unsafe { slot(env, NEW_STRING_UTF) };
                unsafe { f(env, c.as_ptr()) }
            }
            Err(_) => std::ptr::null_mut(),
        }
    }

    pub unsafe fn byte_array(env: JNIEnv, bytes: &[u8]) -> JByteArray {
        if env.is_null() || bytes.len() > c_int::MAX as usize {
            return std::ptr::null_mut();
        }
        // SAFETY: indices/signatures per jni.h; region within the array
        // just allocated with exactly bytes.len() elements.
        unsafe {
            let new: NewByteArray = slot(env, NEW_BYTE_ARRAY);
            let array = new(env, bytes.len() as c_int);
            if array.is_null() {
                return array;
            }
            let set: SetByteArrayRegion = slot(env, SET_BYTE_ARRAY_REGION);
            set(env, array, 0, bytes.len() as c_int, bytes.as_ptr() as *const i8);
            array
        }
    }
}

use jni::{JByteArray, JNIEnv, JObject, JString};

/// Run `f`, mapping Err to last_error + a fallback value. No panic may
/// cross into the JVM; release profile is panic=abort, and this keeps
/// ordinary errors as values Kotlin can read via nativeLastError.
fn guard<T>(fallback: T, f: impl FnOnce() -> Result<T, String>) -> T {
    match f() {
        Ok(v) => v,
        Err(e) => {
            set_error(e);
            fallback
        }
    }
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeInit(
    env: JNIEnv,
    _this: JObject,
    install_path: JString,
) -> i32 {
    guard(-1, || {
        // SAFETY: env/string from the JVM native call.
        let path = unsafe { jni::string(env, install_path) }
            .ok_or_else(|| "installPath is null".to_string())?;
        init_engine(&path)?;
        Ok(0)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeOpenDocument(
    env: JNIEnv,
    _this: JObject,
    path: JString,
) -> i64 {
    guard(-1, || {
        // SAFETY: env/string from the JVM native call.
        let path = unsafe { jni::string(env, path) }
            .ok_or_else(|| "path is null".to_string())?;
        let url = if path.starts_with("file://") { path } else { format!("file://{path}") };
        lok()?.open(url)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeDocWidth(
    _env: JNIEnv,
    _this: JObject,
    doc: i64,
) -> i64 {
    guard(-1, || Ok(lok()?.doc_size(doc)?.0))
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeDocHeight(
    _env: JNIEnv,
    _this: JObject,
    doc: i64,
) -> i64 {
    guard(-1, || Ok(lok()?.doc_size(doc)?.1))
}

/// BGRA tile bytes, or null on error (see nativeLastError).
#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativePaintTile(
    env: JNIEnv,
    _this: JObject,
    doc: i64,
    width_px: i32,
    height_px: i32,
    tile_x_twips: i32,
    tile_y_twips: i32,
    tile_w_twips: i32,
    tile_h_twips: i32,
) -> JByteArray {
    guard(std::ptr::null_mut(), || {
        let bytes = lok()?.paint_tile(doc, width_px, height_px, tile_x_twips, tile_y_twips, tile_w_twips, tile_h_twips)?;
        // SAFETY: env from the JVM native call.
        Ok(unsafe { jni::byte_array(env, &bytes) })
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativePostKeyEvent(
    _env: JNIEnv,
    _this: JObject,
    doc: i64,
    kind: i32,
    char_code: i32,
    key_code: i32,
) -> i32 {
    guard(-1, || {
        lok()?.post_key(doc, kind, char_code, key_code)?;
        Ok(0)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativePostMouseEvent(
    _env: JNIEnv,
    _this: JObject,
    doc: i64,
    kind: i32,
    x_twips: i32,
    y_twips: i32,
    count: i32,
    buttons: i32,
    modifier: i32,
) -> i32 {
    guard(-1, || {
        lok()?.post_mouse(doc, kind, x_twips, y_twips, count, buttons, modifier)?;
        Ok(0)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativePostUnoCommand(
    env: JNIEnv,
    _this: JObject,
    doc: i64,
    command: JString,
    args: JString,
) -> i32 {
    guard(-1, || {
        // SAFETY: env/strings from the JVM native call.
        let command = unsafe { jni::string(env, command) }
            .ok_or_else(|| "command is null".to_string())?;
        // SAFETY: as above; null args means no arguments.
        let args = unsafe { jni::string(env, args) }.unwrap_or_default();
        lok()?.post_uno(doc, command, args)?;
        Ok(0)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeSaveAs(
    env: JNIEnv,
    _this: JObject,
    doc: i64,
    path: JString,
    format: JString,
) -> i32 {
    guard(-1, || {
        // SAFETY: env/strings from the JVM native call.
        let path = unsafe { jni::string(env, path) }
            .ok_or_else(|| "path is null".to_string())?;
        // SAFETY: as above; null format keeps the document's own.
        let format = unsafe { jni::string(env, format) }.unwrap_or_default();
        let url = if path.starts_with("file://") { path } else { format!("file://{path}") };
        lok()?.save_as(doc, url, format)?;
        Ok(0)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeCloseDocument(
    _env: JNIEnv,
    _this: JObject,
    doc: i64,
) -> i32 {
    guard(-1, || {
        lok()?.close(doc)?;
        Ok(0)
    })
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeDestroy(
    _env: JNIEnv,
    _this: JObject,
) {
    if let Ok(thread) = lok() {
        thread.shutdown();
    }
    if let Some(cell) = LOK.get() {
        if let Ok(mut guard) = cell.lock() {
            *guard = None;
        }
    }
}

/// Repaint sequence for `doc` (-1 if unknown/closed). Kotlin polls
/// this and repaints when it changes. Unlike every other export this
/// does NOT round-trip the LOK thread — it is one atomic load — so
/// calling it from the UI thread is safe and cheap.
#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeRepaintSeq(
    _env: JNIEnv,
    _this: JObject,
    doc: i64,
) -> i64 {
    match lok() {
        Ok(thread) => thread.repaint_seq(doc).map(|s| s as i64).unwrap_or(-1),
        Err(_) => -1,
    }
}

/// Last STATE_CHANGED payload for `doc` (e.g. ".uno:Bold=true"), or
/// null if none yet / unknown document.
#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeLastStateChanged(
    env: JNIEnv,
    _this: JObject,
    doc: i64,
) -> JString {
    let payload = lok().ok().and_then(|t| t.last_state_changed(doc));
    match payload {
        // SAFETY: env from the JVM native call.
        Some(p) => unsafe { jni::new_string(env, &p) },
        None => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn Java_org_coreoffice_CoreOfficeNative_nativeLastError(
    env: JNIEnv,
    _this: JObject,
) -> JString {
    // SAFETY: env from the JVM native call.
    unsafe { jni::new_string(env, &last_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coreoffice_lok::{LOK_CALLBACK_INVALIDATE_TILES, LOK_CALLBACK_STATE_CHANGED};

    #[derive(Default)]
    struct FakeEngine {
        docs: HashMap<i64, String>,
        states: HashMap<i64, CallbackState>,
        next: i64,
        keys: usize,
        uno: Vec<String>,
        saved: Vec<String>,
    }

    impl Engine for FakeEngine {
        fn open(&mut self, url: &str) -> Result<(i64, CallbackState), String> {
            if url.contains("missing") {
                return Err("fake load error".into());
            }
            self.next += 1;
            self.docs.insert(self.next, url.to_string());
            let state = CallbackState::new();
            self.states.insert(self.next, state.clone());
            Ok((self.next, state))
        }
        fn paint_tile(&mut self, doc: i64, w: i32, h: i32, _: i32, _: i32, _: i32, _: i32) -> Result<Vec<u8>, String> {
            if !self.docs.contains_key(&doc) {
                return Err(format!("no document handle {doc}"));
            }
            Ok(vec![0xAB; (w * h * 4) as usize])
        }
        fn doc_size(&mut self, doc: i64) -> Result<(i64, i64), String> {
            if self.docs.contains_key(&doc) { Ok((12240, 15840)) } else { Err("no doc".into()) }
        }
        fn post_key(&mut self, doc: i64, _: i32, _: i32, _: i32) -> Result<(), String> {
            if !self.docs.contains_key(&doc) { return Err("no doc".into()); }
            self.keys += 1;
            // Engine invalidates tiles after a keystroke.
            if let Some(state) = self.states.get(&doc) {
                state.handle(LOK_CALLBACK_INVALIDATE_TILES, Some("EMPTY"));
            }
            Ok(())
        }
        fn post_mouse(&mut self, doc: i64, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) -> Result<(), String> {
            if self.docs.contains_key(&doc) { Ok(()) } else { Err("no doc".into()) }
        }
        fn post_uno(&mut self, doc: i64, command: &str, _: &str) -> Result<(), String> {
            if !self.docs.contains_key(&doc) { return Err("no doc".into()); }
            self.uno.push(command.to_string());
            if let Some(state) = self.states.get(&doc) {
                state.handle(
                    LOK_CALLBACK_STATE_CHANGED,
                    Some(&format!("{command}=true")),
                );
            }
            Ok(())
        }
        fn save_as(&mut self, doc: i64, url: &str, _: &str) -> Result<(), String> {
            if !self.docs.contains_key(&doc) { return Err("no doc".into()); }
            self.saved.push(url.to_string());
            Ok(())
        }
        fn close(&mut self, doc: i64) -> Result<(), String> {
            self.states.remove(&doc);
            self.docs.remove(&doc).map(|_| ()).ok_or_else(|| "no doc".into())
        }
    }

    #[test]
    fn dispatch_round_trip_on_lok_thread() {
        let thread = LokThread::spawn(FakeEngine::default());
        let doc = thread.open("file:///tmp/a.odt".into()).unwrap();
        assert_eq!(thread.doc_size(doc).unwrap(), (12240, 15840));
        assert_eq!(thread.paint_tile(doc, 4, 2, 0, 0, 2880, 1440).unwrap().len(), 32);
        thread.post_mouse(doc, 0, 100, 100, 1, 1, 0).unwrap();
        thread.post_key(doc, 0, 'x' as i32, 0).unwrap();
        thread.post_uno(doc, ".uno:Bold".into(), "".into()).unwrap();
        thread.save_as(doc, "file:///tmp/a-out.odt".into(), "odt".into()).unwrap();
        thread.close(doc).unwrap();
        // Closed handle is an error value, not a panic.
        assert!(thread.paint_tile(doc, 4, 2, 0, 0, 10, 10).is_err());
        thread.shutdown();
    }

    #[test]
    fn engine_errors_propagate_as_values() {
        let thread = LokThread::spawn(FakeEngine::default());
        assert_eq!(
            thread.open("file:///tmp/missing.odt".into()),
            Err("fake load error".to_string())
        );
        thread.shutdown();
    }

    #[test]
    fn commands_run_on_one_thread() {
        struct ThreadCheck(Arc<Mutex<Vec<std::thread::ThreadId>>>);
        use std::sync::Arc;
        impl Engine for ThreadCheck {
            fn open(&mut self, _: &str) -> Result<(i64, CallbackState), String> {
                self.0.lock().unwrap().push(std::thread::current().id());
                Ok((1, CallbackState::new()))
            }
            fn paint_tile(&mut self, _: i64, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) -> Result<Vec<u8>, String> {
                self.0.lock().unwrap().push(std::thread::current().id());
                Ok(vec![])
            }
            fn doc_size(&mut self, _: i64) -> Result<(i64, i64), String> { Ok((0, 0)) }
            fn post_key(&mut self, _: i64, _: i32, _: i32, _: i32) -> Result<(), String> { Ok(()) }
            fn post_mouse(&mut self, _: i64, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) -> Result<(), String> { Ok(()) }
            fn post_uno(&mut self, _: i64, _: &str, _: &str) -> Result<(), String> { Ok(()) }
            fn save_as(&mut self, _: i64, _: &str, _: &str) -> Result<(), String> { Ok(()) }
            fn close(&mut self, _: i64) -> Result<(), String> { Ok(()) }
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let thread = LokThread::spawn(ThreadCheck(seen.clone()));
        let doc = thread.open("file:///tmp/a.odt".into()).unwrap();
        thread.paint_tile(doc, 1, 1, 0, 0, 10, 10).unwrap();
        thread.shutdown();
        let ids = seen.lock().unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ids[1], "all LOK calls on the same thread");
        assert_ne!(ids[0], std::thread::current().id(), "not the caller thread");
    }

    #[test]
    fn invalidation_polling_sees_engine_callbacks() {
        let thread = LokThread::spawn(FakeEngine::default());
        assert_eq!(thread.repaint_seq(42), None, "unknown doc");
        let doc = thread.open("file:///tmp/a.odt".into()).unwrap();
        assert_eq!(thread.repaint_seq(doc), Some(0));
        assert_eq!(thread.last_state_changed(doc), None);
        // Keystroke -> engine INVALIDATE_TILES -> poll sees it move.
        thread.post_key(doc, 0, 'x' as i32, 0).unwrap();
        assert_eq!(thread.repaint_seq(doc), Some(1));
        // Bold -> STATE_CHANGED payload is pollable too.
        thread.post_uno(doc, ".uno:Bold".into(), "".into()).unwrap();
        assert_eq!(
            thread.last_state_changed(doc).as_deref(),
            Some(".uno:Bold=true")
        );
        assert_eq!(thread.repaint_seq(doc), Some(1), "state change alone does not repaint");
        thread.close(doc).unwrap();
        assert_eq!(thread.repaint_seq(doc), None, "closed doc unregistered");
        thread.shutdown();
    }

    #[test]
    fn guard_maps_error_to_fallback_and_last_error() {
        let v: i32 = guard(-1, || Err("boom".to_string()));
        assert_eq!(v, -1);
        assert_eq!(last_error(), "boom");
        let v: i32 = guard(-1, || Ok(7));
        assert_eq!(v, 7);
    }

    #[test]
    fn jni_vtable_indices_match_jni_h() {
        // Counted from jni.h field order; see module comment.
        assert_eq!(jni::NEW_STRING_UTF, 167);
        assert_eq!(jni::GET_STRING_UTF_CHARS, 169);
        assert_eq!(jni::RELEASE_STRING_UTF_CHARS, 170);
        assert_eq!(jni::NEW_BYTE_ARRAY, 176);
        assert_eq!(jni::SET_BYTE_ARRAY_REGION, 208);
    }

}
