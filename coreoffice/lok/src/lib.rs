//! Safe Rust wrapper over the LibreOfficeKit (LOK) C ABI.
//!
//! Layout source: `include/LibreOfficeKit/LibreOfficeKit.h` at CoreOffice
//! commit 65046a9e87ae, read 2026-12-28. Only the *prefix* of each class
//! struct is declared, up to the last member this crate calls. That is
//! sound because LOK versions its structs with `nSize`: the header's own
//! `LIBREOFFICEKIT_HAS_MEMBER(strct, member, nSize)` macro is
//! `offsetof(strct, member) < nSize`, and every call below checks that
//! before touching a function pointer. Members past the prefix are never
//! read. Unused slots inside the prefix are opaque pointers (same size
//! and alignment as a function pointer) so offsets stay exact.
//!
//! Threading: LOK wants one dedicated thread. `Office`/`Document` are
//! therefore neither `Send` nor `Sync` (raw pointers); keep them on the
//! LOK thread and send commands to it.

use std::ffi::{c_char, c_int, c_long, c_uchar, c_void, CStr, CString};
use std::fmt;
use std::mem::offset_of;
use std::ptr::NonNull;

pub mod callback;
pub mod tile;

pub use callback::{
    CallbackSnapshot, CallbackState, Invalidation, LibreOfficeKitCallback,
    LOK_CALLBACK_CURSOR_VISIBLE, LOK_CALLBACK_DOCUMENT_SIZE_CHANGED,
    LOK_CALLBACK_INVALIDATE_TILES, LOK_CALLBACK_INVALIDATE_VISIBLE_CURSOR,
    LOK_CALLBACK_STATE_CHANGED,
};

// ---------------------------------------------------------------- FFI types

#[repr(C)]
pub struct LibreOfficeKit {
    pub p_class: *mut LibreOfficeKitClass,
}

type OfficeDestroy = unsafe extern "C" fn(*mut LibreOfficeKit);
type DocumentLoad =
    unsafe extern "C" fn(*mut LibreOfficeKit, *const c_char) -> *mut LibreOfficeKitDocument;
type GetError = unsafe extern "C" fn(*mut LibreOfficeKit) -> *mut c_char;
type FreeError = unsafe extern "C" fn(*mut c_char);
type GetVersionInfo = unsafe extern "C" fn(*mut LibreOfficeKit) -> *mut c_char;
/// `void (*registerCallback)(LibreOfficeKit*, LibreOfficeKitCallback,
/// void*)` — LibreOfficeKit.h at 65046a9. Declared for layout; the
/// office callback is not registered by this crate (see callback.rs).
type OfficeRegisterCallback = unsafe extern "C" fn(
    *mut LibreOfficeKit,
    Option<LibreOfficeKitCallback>,
    *mut c_void,
);

#[repr(C)]
pub struct LibreOfficeKitClass {
    pub n_size: usize,
    pub destroy: Option<OfficeDestroy>,
    pub document_load: Option<DocumentLoad>,
    pub get_error: Option<GetError>,
    pub document_load_with_options: *const c_void,
    pub free_error: Option<FreeError>,
    pub register_callback: Option<OfficeRegisterCallback>,
    pub get_filter_types: *const c_void,
    pub set_optional_features: *const c_void,
    pub set_document_password: *const c_void,
    pub get_version_info: Option<GetVersionInfo>,
    // Members after getVersionInfo exist upstream; never read here.
}

#[repr(C)]
pub struct LibreOfficeKitDocument {
    pub p_class: *mut LibreOfficeKitDocumentClass,
}

type DocDestroy = unsafe extern "C" fn(*mut LibreOfficeKitDocument);
type SaveAs = unsafe extern "C" fn(
    *mut LibreOfficeKitDocument,
    *const c_char,
    *const c_char,
    *const c_char,
) -> c_int;
type GetDocumentType = unsafe extern "C" fn(*mut LibreOfficeKitDocument) -> c_int;
type PaintTile = unsafe extern "C" fn(
    *mut LibreOfficeKitDocument,
    *mut c_uchar,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
);
type GetDocumentSize =
    unsafe extern "C" fn(*mut LibreOfficeKitDocument, *mut c_long, *mut c_long);
type InitializeForRendering =
    unsafe extern "C" fn(*mut LibreOfficeKitDocument, *const c_char);
type PostKeyEvent = unsafe extern "C" fn(*mut LibreOfficeKitDocument, c_int, c_int, c_int);
type PostMouseEvent = unsafe extern "C" fn(
    *mut LibreOfficeKitDocument,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
);
type PostUnoCommand =
    unsafe extern "C" fn(*mut LibreOfficeKitDocument, *const c_char, *const c_char, bool);
/// `void (*registerCallback)(LibreOfficeKitDocument*,
/// LibreOfficeKitCallback, void*)` — LibreOfficeKit.h at 65046a9.
/// Registering a null callback unregisters.
type DocRegisterCallback = unsafe extern "C" fn(
    *mut LibreOfficeKitDocument,
    Option<LibreOfficeKitCallback>,
    *mut c_void,
);

#[repr(C)]
pub struct LibreOfficeKitDocumentClass {
    pub n_size: usize,
    pub destroy: Option<DocDestroy>,
    pub save_as: Option<SaveAs>,
    pub get_document_type: Option<GetDocumentType>,
    // LOK_USE_UNSTABLE_API section starts here upstream.
    pub get_parts: *const c_void,
    pub get_part_page_rectangles: *const c_void,
    pub get_part: *const c_void,
    pub set_part: *const c_void,
    pub get_part_name: *const c_void,
    pub set_part_mode: *const c_void,
    pub paint_tile: Option<PaintTile>,
    pub get_tile_mode: *const c_void,
    pub get_document_size: Option<GetDocumentSize>,
    pub initialize_for_rendering: Option<InitializeForRendering>,
    pub register_callback: Option<DocRegisterCallback>,
    pub post_key_event: Option<PostKeyEvent>,
    pub post_mouse_event: Option<PostMouseEvent>,
    pub post_uno_command: Option<PostUnoCommand>,
    // Members after postUnoCommand exist upstream; never read here.
}

// ------------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LokError {
    /// Class struct too small to contain the member (old engine), or the
    /// function pointer itself is null.
    MissingMember(&'static str),
    /// documentLoad returned null; payload is getError() text if any.
    LoadFailed(String),
    /// saveAs returned non-zero.
    SaveFailed(c_int),
    /// Interior NUL in a string handed to C.
    BadString,
    /// Tile geometry that cannot be painted (non-positive / overflow).
    BadTile,
}

impl fmt::Display for LokError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LokError::MissingMember(m) => write!(f, "LOK class has no member {m}"),
            LokError::LoadFailed(e) => write!(f, "documentLoad failed: {e}"),
            LokError::SaveFailed(rc) => write!(f, "saveAs failed with code {rc}"),
            LokError::BadString => write!(f, "string contains interior NUL"),
            LokError::BadTile => write!(f, "invalid tile geometry"),
        }
    }
}
impl std::error::Error for LokError {}

fn cstring(s: &str) -> Result<CString, LokError> {
    CString::new(s).map_err(|_| LokError::BadString)
}

/// `offsetof(member) < nSize`, exactly the header's HAS_MEMBER test.
fn has(n_size: usize, offset: usize) -> bool {
    offset < n_size
}

// ------------------------------------------------------------------- Office

pub struct Office {
    raw: NonNull<LibreOfficeKit>,
}

impl Office {
    /// Take ownership of a `LibreOfficeKit*` from `lok_init`/`lok_init_2`.
    ///
    /// # Safety
    /// `raw` must be a live LOK office pointer not owned by anyone else;
    /// this `Office` will call its `destroy` exactly once on drop.
    pub unsafe fn from_raw(raw: *mut LibreOfficeKit) -> Option<Office> {
        NonNull::new(raw).map(|raw| Office { raw })
    }

    fn class(&self) -> &LibreOfficeKitClass {
        // SAFETY: raw is live per from_raw contract; p_class is set by LOK.
        unsafe { &*(*self.raw.as_ptr()).p_class }
    }

    fn member<T>(&self, name: &'static str, offset: usize, f: Option<T>) -> Result<T, LokError> {
        if has(self.class().n_size, offset) {
            f.ok_or(LokError::MissingMember(name))
        } else {
            Err(LokError::MissingMember(name))
        }
    }

    /// Copy a LOK-allocated string out and free it with `freeError`
    /// (the header's generic deallocator), never with libc free.
    fn take_string(&self, p: *mut c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: p is a NUL-terminated LOK string; copied before freeing.
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        if let Ok(free) = self.member(
            "freeError",
            offset_of!(LibreOfficeKitClass, free_error),
            self.class().free_error,
        ) {
            // SAFETY: freeError is LOK's deallocator for its own strings.
            unsafe { free(p) };
        }
        Some(s)
    }

    pub fn version_info(&self) -> Result<Option<String>, LokError> {
        let f = self.member(
            "getVersionInfo",
            offset_of!(LibreOfficeKitClass, get_version_info),
            self.class().get_version_info,
        )?;
        // SAFETY: member present per nSize check; raw live.
        Ok(self.take_string(unsafe { f(self.raw.as_ptr()) }))
    }

    pub fn last_error(&self) -> Option<String> {
        let f = self
            .member(
                "getError",
                offset_of!(LibreOfficeKitClass, get_error),
                self.class().get_error,
            )
            .ok()?;
        // SAFETY: member present per nSize check; raw live.
        self.take_string(unsafe { f(self.raw.as_ptr()) })
    }

    pub fn load(&self, url: &str) -> Result<Document, LokError> {
        let f = self.member(
            "documentLoad",
            offset_of!(LibreOfficeKitClass, document_load),
            self.class().document_load,
        )?;
        let url = cstring(url)?;
        // SAFETY: member present; url is NUL-terminated for the call.
        let doc = unsafe { f(self.raw.as_ptr(), url.as_ptr()) };
        match NonNull::new(doc) {
            Some(raw) => Ok(Document { raw, callback: None }),
            None => Err(LokError::LoadFailed(
                self.last_error().unwrap_or_else(|| "no error text".into()),
            )),
        }
    }
}

impl Drop for Office {
    fn drop(&mut self) {
        if let Ok(f) = self.member(
            "destroy",
            offset_of!(LibreOfficeKitClass, destroy),
            self.class().destroy,
        ) {
            // SAFETY: owned pointer, destroyed exactly once here.
            unsafe { f(self.raw.as_ptr()) };
        }
    }
}

// ----------------------------------------------------------------- Document

pub struct Document {
    raw: NonNull<LibreOfficeKitDocument>,
    /// Clone of the registered callback state, kept alive for exactly
    /// as long as the engine holds its `pData` pointer. Dropped only
    /// after unregistering (explicitly, or in `Drop` before destroy).
    callback: Option<CallbackState>,
}

impl Document {
    fn class(&self) -> &LibreOfficeKitDocumentClass {
        // SAFETY: raw came from documentLoad and is owned by self.
        unsafe { &*(*self.raw.as_ptr()).p_class }
    }

    fn member<T>(&self, name: &'static str, offset: usize, f: Option<T>) -> Result<T, LokError> {
        if has(self.class().n_size, offset) {
            f.ok_or(LokError::MissingMember(name))
        } else {
            Err(LokError::MissingMember(name))
        }
    }

    pub fn document_type(&self) -> Result<c_int, LokError> {
        let f = self.member(
            "getDocumentType",
            offset_of!(LibreOfficeKitDocumentClass, get_document_type),
            self.class().get_document_type,
        )?;
        // SAFETY: member present per nSize check; raw live.
        Ok(unsafe { f(self.raw.as_ptr()) })
    }

    pub fn initialize_for_rendering(&self, args: &str) -> Result<(), LokError> {
        let f = self.member(
            "initializeForRendering",
            offset_of!(LibreOfficeKitDocumentClass, initialize_for_rendering),
            self.class().initialize_for_rendering,
        )?;
        let args = cstring(args)?;
        // SAFETY: member present; args NUL-terminated for the call.
        unsafe { f(self.raw.as_ptr(), args.as_ptr()) };
        Ok(())
    }

    /// Register `state` for document callbacks (tile invalidation,
    /// cursor, state changes). The engine may call back from its own
    /// thread at any time until unregistered; the trampoline only
    /// bumps atomics and `try_lock`-copies payloads, so it never
    /// blocks the engine. Poll `state.repaint_seq()` / `snapshot()`
    /// from any thread. Re-registering replaces the previous state
    /// (engine is pointed at the new one before the old clone drops).
    /// Register before `initialize_for_rendering` to not miss the
    /// invalidations initialization emits.
    pub fn register_callback(&mut self, state: CallbackState) -> Result<(), LokError> {
        let f = self.member(
            "registerCallback",
            offset_of!(LibreOfficeKitDocumentClass, register_callback),
            self.class().register_callback,
        )?;
        // SAFETY: member present per nSize check; trampoline + data
        // pointer pair per callback.rs contract, and self keeps a
        // clone of state alive while registered.
        unsafe {
            f(
                self.raw.as_ptr(),
                Some(callback::callback_trampoline),
                state.data_ptr(),
            )
        };
        self.callback = Some(state);
        Ok(())
    }

    /// Unregister the callback (null function + null data), if any.
    /// No-op when nothing is registered or the engine is too old to
    /// have the member. After this returns the engine must not call
    /// back; the stored state clone is then dropped.
    pub fn unregister_callback(&mut self) {
        if self.callback.is_none() {
            return;
        }
        if let Ok(f) = self.member(
            "registerCallback",
            offset_of!(LibreOfficeKitDocumentClass, register_callback),
            self.class().register_callback,
        ) {
            // SAFETY: member present; null callback unregisters.
            unsafe { f(self.raw.as_ptr(), None, std::ptr::null_mut()) };
        }
        self.callback = None;
    }

    /// Document size in twips (1440 per inch), per LOK convention.
    pub fn size_twips(&self) -> Result<(i64, i64), LokError> {
        let f = self.member(
            "getDocumentSize",
            offset_of!(LibreOfficeKitDocumentClass, get_document_size),
            self.class().get_document_size,
        )?;
        let (mut w, mut h): (c_long, c_long) = (0, 0);
        // SAFETY: member present; out-pointers valid for the call.
        unsafe { f(self.raw.as_ptr(), &mut w, &mut h) };
        Ok((w as i64, h as i64))
    }

    /// Paint one tile into a fresh BGRA buffer (`width_px * height_px * 4`
    /// bytes, top-down scanlines). Tile position/size are in twips.
    pub fn paint_tile(
        &self,
        width_px: i32,
        height_px: i32,
        tile_x_twips: i32,
        tile_y_twips: i32,
        tile_w_twips: i32,
        tile_h_twips: i32,
    ) -> Result<Vec<u8>, LokError> {
        if width_px <= 0 || height_px <= 0 || width_px > 8192 || height_px > 8192 || tile_w_twips <= 0 || tile_h_twips <= 0 {
            return Err(LokError::BadTile);
        }
        let len = (width_px as usize)
            .checked_mul(height_px as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(LokError::BadTile)?;
        let f = self.member(
            "paintTile",
            offset_of!(LibreOfficeKitDocumentClass, paint_tile),
            self.class().paint_tile,
        )?;
        let mut buf = vec![0u8; len];
        // SAFETY: member present; buf is exactly width*height*4 bytes,
        // which is what paintTile writes for a BGRA canvas of that size.
        unsafe {
            f(
                self.raw.as_ptr(),
                buf.as_mut_ptr(),
                width_px,
                height_px,
                tile_x_twips,
                tile_y_twips,
                tile_w_twips,
                tile_h_twips,
            )
        };
        Ok(buf)
    }

    pub fn post_key_event(&self, kind: i32, char_code: i32, key_code: i32) -> Result<(), LokError> {
        let f = self.member(
            "postKeyEvent",
            offset_of!(LibreOfficeKitDocumentClass, post_key_event),
            self.class().post_key_event,
        )?;
        // SAFETY: member present; plain integer event.
        unsafe { f(self.raw.as_ptr(), kind, char_code, key_code) };
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn post_mouse_event(
        &self,
        kind: i32,
        x_twips: i32,
        y_twips: i32,
        count: i32,
        buttons: i32,
        modifier: i32,
    ) -> Result<(), LokError> {
        let f = self.member(
            "postMouseEvent",
            offset_of!(LibreOfficeKitDocumentClass, post_mouse_event),
            self.class().post_mouse_event,
        )?;
        // SAFETY: member present; plain integer event.
        unsafe { f(self.raw.as_ptr(), kind, x_twips, y_twips, count, buttons, modifier) };
        Ok(())
    }

    /// Dispatch a `.uno:` command, e.g. `.uno:Bold`. `args` is LOK's
    /// JSON-ish argument string; pass "" for none.
    pub fn post_uno_command(&self, command: &str, args: &str) -> Result<(), LokError> {
        let f = self.member(
            "postUnoCommand",
            offset_of!(LibreOfficeKitDocumentClass, post_uno_command),
            self.class().post_uno_command,
        )?;
        let command = cstring(command)?;
        let args = cstring(args)?;
        // SAFETY: member present; both strings NUL-terminated for the call.
        unsafe { f(self.raw.as_ptr(), command.as_ptr(), args.as_ptr(), false) };
        Ok(())
    }

    /// Save to `url` in `format` (e.g. "odt", "docx", "pdf"); empty format
    /// keeps the document's own. Non-zero LOK return is an error.
    pub fn save_as(&self, url: &str, format: &str, filter_options: &str) -> Result<(), LokError> {
        let f = self.member(
            "saveAs",
            offset_of!(LibreOfficeKitDocumentClass, save_as),
            self.class().save_as,
        )?;
        let url = cstring(url)?;
        let format = cstring(format)?;
        let opts = cstring(filter_options)?;
        // SAFETY: member present; strings NUL-terminated for the call.
        let rc = unsafe { f(self.raw.as_ptr(), url.as_ptr(), format.as_ptr(), opts.as_ptr()) };
        if rc == 0 {
            Ok(())
        } else {
            Err(LokError::SaveFailed(rc))
        }
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        // Unregister first, while the state clone is still alive, so
        // the engine never holds a pData pointer to freed state.
        self.unregister_callback();
        if let Ok(f) = self.member(
            "destroy",
            offset_of!(LibreOfficeKitDocumentClass, destroy),
            self.class().destroy,
        ) {
            // SAFETY: owned pointer, destroyed exactly once here.
            unsafe { f(self.raw.as_ptr()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    static EVENTS: AtomicUsize = AtomicUsize::new(0);
    static LAST_UNO: AtomicI32 = AtomicI32::new(0);
    // Last registerCallback the fake engine received, as raw addresses
    // (0 = null). Callback tests serialize on CALLBACK_TEST_LOCK
    // because the fake engine's registration slot is process-global,
    // like the real engine's per-document slot would not be.
    static REGISTERED_FN: AtomicUsize = AtomicUsize::new(0);
    static REGISTERED_DATA: AtomicUsize = AtomicUsize::new(0);
    static REGISTER_CALLS: AtomicUsize = AtomicUsize::new(0);
    static CALLBACK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn note(bit: usize) {
        EVENTS.fetch_or(bit, Ordering::SeqCst);
    }

    unsafe extern "C" fn fake_doc_destroy(_: *mut LibreOfficeKitDocument) {
        note(1 << 0);
    }
    unsafe extern "C" fn fake_save_as(
        _: *mut LibreOfficeKitDocument,
        url: *const c_char,
        _: *const c_char,
        _: *const c_char,
    ) -> c_int {
        note(1 << 1);
        // SAFETY: test passes a valid C string.
        assert!(unsafe { CStr::from_ptr(url) }.to_str().unwrap().ends_with(".odt"));
        0
    }
    unsafe extern "C" fn fake_doc_type(_: *mut LibreOfficeKitDocument) -> c_int {
        0 // text document
    }
    unsafe extern "C" fn fake_paint(
        _: *mut LibreOfficeKitDocument,
        buf: *mut c_uchar,
        w: c_int,
        h: c_int,
        _: c_int,
        _: c_int,
        _: c_int,
        _: c_int,
    ) {
        note(1 << 2);
        // SAFETY: wrapper sized buf as w*h*4.
        unsafe { std::ptr::write_bytes(buf, 0xAB, (w * h * 4) as usize) };
    }
    unsafe extern "C" fn fake_size(
        _: *mut LibreOfficeKitDocument,
        w: *mut c_long,
        h: *mut c_long,
    ) {
        // SAFETY: out-pointers from wrapper.
        unsafe {
            *w = 12240; // 8.5in in twips
            *h = 15840; // 11in
        }
    }
    unsafe extern "C" fn fake_init(_: *mut LibreOfficeKitDocument, _: *const c_char) {
        note(1 << 3);
    }
    unsafe extern "C" fn fake_key(_: *mut LibreOfficeKitDocument, _: c_int, ch: c_int, _: c_int) {
        if ch == 'x' as c_int {
            note(1 << 4);
        }
    }
    unsafe extern "C" fn fake_mouse(
        _: *mut LibreOfficeKitDocument,
        _: c_int,
        _: c_int,
        _: c_int,
        _: c_int,
        _: c_int,
        _: c_int,
    ) {
        note(1 << 5);
    }
    unsafe extern "C" fn fake_uno(
        _: *mut LibreOfficeKitDocument,
        cmd: *const c_char,
        _: *const c_char,
        _: bool,
    ) {
        // SAFETY: test passes a valid C string.
        if unsafe { CStr::from_ptr(cmd) }.to_str().unwrap() == ".uno:Bold" {
            LAST_UNO.store(1, Ordering::SeqCst);
        }
        note(1 << 6);
    }

    unsafe extern "C" fn fake_register_callback(
        _: *mut LibreOfficeKitDocument,
        callback: Option<LibreOfficeKitCallback>,
        data: *mut c_void,
    ) {
        REGISTER_CALLS.fetch_add(1, Ordering::SeqCst);
        REGISTERED_FN.store(
            callback.map(|f| f as usize).unwrap_or(0),
            Ordering::SeqCst,
        );
        REGISTERED_DATA.store(data as usize, Ordering::SeqCst);
    }

    /// Invoke the registered callback the way the engine would.
    fn engine_callback(kind: c_int, payload: Option<&str>) {
        let f = REGISTERED_FN.load(Ordering::SeqCst);
        assert_ne!(f, 0, "engine callback with nothing registered");
        // SAFETY: f is the trampoline the wrapper registered; data is
        // the pData it registered alongside, still live in the test.
        let callback: LibreOfficeKitCallback = unsafe { std::mem::transmute(f) };
        let data = REGISTERED_DATA.load(Ordering::SeqCst) as *mut c_void;
        match payload {
            Some(p) => {
                let c = CString::new(p).unwrap();
                // SAFETY: c is NUL-terminated for the call.
                unsafe { callback(kind, c.as_ptr(), data) };
            }
            None => {
                // SAFETY: null payload is part of the contract.
                unsafe { callback(kind, std::ptr::null(), data) };
            }
        }
    }

    fn fake_doc_class(n_size: usize) -> Box<LibreOfficeKitDocumentClass> {
        Box::new(LibreOfficeKitDocumentClass {
            n_size,
            destroy: Some(fake_doc_destroy),
            save_as: Some(fake_save_as),
            get_document_type: Some(fake_doc_type),
            get_parts: std::ptr::null(),
            get_part_page_rectangles: std::ptr::null(),
            get_part: std::ptr::null(),
            set_part: std::ptr::null(),
            get_part_name: std::ptr::null(),
            set_part_mode: std::ptr::null(),
            paint_tile: Some(fake_paint),
            get_tile_mode: std::ptr::null(),
            get_document_size: Some(fake_size),
            initialize_for_rendering: Some(fake_init),
            register_callback: Some(fake_register_callback),
            post_key_event: Some(fake_key),
            post_mouse_event: Some(fake_mouse),
            post_uno_command: Some(fake_uno),
        })
    }

    unsafe extern "C" fn fake_office_destroy(_: *mut LibreOfficeKit) {
        note(1 << 7);
    }
    unsafe extern "C" fn fake_load(
        _: *mut LibreOfficeKit,
        url: *const c_char,
    ) -> *mut LibreOfficeKitDocument {
        // SAFETY: test passes a valid C string.
        let url = unsafe { CStr::from_ptr(url) }.to_str().unwrap();
        if url.contains("missing") {
            return std::ptr::null_mut();
        }
        // Leak the class box: the fake engine owns it for process life,
        // like the real static class struct.
        let class = Box::leak(fake_doc_class(std::mem::size_of::<LibreOfficeKitDocumentClass>()));
        Box::into_raw(Box::new(LibreOfficeKitDocument { p_class: class }))
    }
    unsafe extern "C" fn fake_error(_: *mut LibreOfficeKit) -> *mut c_char {
        CString::new("fake load error").unwrap().into_raw()
    }
    unsafe extern "C" fn fake_free(p: *mut c_char) {
        // SAFETY: pairs with CString::into_raw above.
        drop(unsafe { CString::from_raw(p) });
    }
    unsafe extern "C" fn fake_version(_: *mut LibreOfficeKit) -> *mut c_char {
        CString::new("{\"ProductName\":\"fake\"}").unwrap().into_raw()
    }

    fn fake_office() -> Office {
        let class = Box::leak(Box::new(LibreOfficeKitClass {
            n_size: std::mem::size_of::<LibreOfficeKitClass>(),
            destroy: Some(fake_office_destroy),
            document_load: Some(fake_load),
            get_error: Some(fake_error),
            document_load_with_options: std::ptr::null(),
            free_error: Some(fake_free),
            register_callback: None,
            get_filter_types: std::ptr::null(),
            set_optional_features: std::ptr::null(),
            set_document_password: std::ptr::null(),
            get_version_info: Some(fake_version),
        }));
        let raw = Box::into_raw(Box::new(LibreOfficeKit { p_class: class }));
        // SAFETY: fake office pointer, owned by the returned Office.
        unsafe { Office::from_raw(raw) }.unwrap()
    }

    #[test]
    fn vertical_slice_against_fake_engine() {
        EVENTS.store(0, Ordering::SeqCst);
        let office = fake_office();
        assert!(office.version_info().unwrap().unwrap().contains("fake"));

        let doc = office.load("file:///tmp/a.odt").unwrap();
        doc.initialize_for_rendering("").unwrap();
        assert_eq!(doc.size_twips().unwrap(), (12240, 15840));
        let tile = doc.paint_tile(4, 2, 0, 0, 2880, 1440).unwrap();
        assert_eq!(tile.len(), 4 * 2 * 4);
        assert!(tile.iter().all(|&b| b == 0xAB));
        doc.post_mouse_event(0, 100, 100, 1, 1, 0).unwrap();
        doc.post_key_event(0, 'x' as i32, 0).unwrap();
        doc.post_uno_command(".uno:Bold", "").unwrap();
        assert_eq!(LAST_UNO.load(Ordering::SeqCst), 1);
        doc.save_as("file:///tmp/a-out.odt", "odt", "").unwrap();
        drop(doc);
        drop(office);
        // init, paint, key, mouse, uno, save, doc destroy, office destroy
        assert_eq!(EVENTS.load(Ordering::SeqCst), 0b1111_1111);
    }

    #[test]
    fn load_failure_carries_engine_error() {
        let office = fake_office();
        match office.load("file:///tmp/missing.odt") {
            Err(LokError::LoadFailed(e)) => assert_eq!(e, "fake load error"),
            other => panic!("expected LoadFailed, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn small_n_size_rejects_members() {
        // Engine old enough that postUnoCommand is past its nSize.
        let class = Box::leak(fake_doc_class(
            offset_of!(LibreOfficeKitDocumentClass, post_uno_command),
        ));
        let raw = Box::into_raw(Box::new(LibreOfficeKitDocument { p_class: class }));
        let doc = Document { raw: NonNull::new(raw).unwrap(), callback: None };
        assert_eq!(
            doc.post_uno_command(".uno:Bold", ""),
            Err(LokError::MissingMember("postUnoCommand"))
        );
        // Earlier members still work.
        assert_eq!(doc.document_type().unwrap(), 0);
    }

    #[test]
    fn bad_tile_geometry_rejected_before_call() {
        let office = fake_office();
        let doc = office.load("file:///tmp/a.odt").unwrap();
        assert_eq!(doc.paint_tile(0, 2, 0, 0, 10, 10), Err(LokError::BadTile));
        assert_eq!(
            doc.paint_tile(i32::MAX, i32::MAX, 0, 0, 10, 10),
            Err(LokError::BadTile)
        );
    }

    #[test]
    fn callback_registration_invalidation_and_unregister_on_drop() {
        let _serial = CALLBACK_TEST_LOCK.lock().unwrap();
        REGISTER_CALLS.store(0, Ordering::SeqCst);
        let office = fake_office();
        let mut doc = office.load("file:///tmp/a.odt").unwrap();
        let state = CallbackState::new();
        doc.register_callback(state.clone()).unwrap();

        // Engine received a non-null function and non-null data.
        assert_eq!(REGISTER_CALLS.load(Ordering::SeqCst), 1);
        assert_ne!(REGISTERED_FN.load(Ordering::SeqCst), 0);
        assert_ne!(REGISTERED_DATA.load(Ordering::SeqCst), 0);
        assert_eq!(state.repaint_seq(), 0);

        // Engine invalidates a rectangle, then everything, then
        // reports cursor + state; polling state sees all of it.
        engine_callback(LOK_CALLBACK_INVALIDATE_TILES, Some("100, 200, 300, 400"));
        let snap = state.snapshot();
        assert_eq!(snap.tiles_seq, 1);
        assert_eq!(snap.repaint_seq, 1);
        assert_eq!(
            snap.last_invalidation,
            Some(Invalidation::Rect { x: 100, y: 200, w: 300, h: 400 })
        );
        engine_callback(LOK_CALLBACK_INVALIDATE_TILES, Some("EMPTY"));
        engine_callback(LOK_CALLBACK_INVALIDATE_VISIBLE_CURSOR, None);
        engine_callback(LOK_CALLBACK_STATE_CHANGED, Some(".uno:Bold=true"));
        let snap = state.snapshot();
        assert_eq!(snap.tiles_seq, 2);
        assert_eq!(snap.cursor_seq, 1);
        assert_eq!(snap.repaint_seq, 3);
        assert_eq!(snap.last_invalidation, Some(Invalidation::All));
        assert_eq!(snap.last_state_changed.as_deref(), Some(".uno:Bold=true"));

        // Drop unregisters (null fn + null data) before destroy.
        drop(doc);
        assert_eq!(REGISTER_CALLS.load(Ordering::SeqCst), 2);
        assert_eq!(REGISTERED_FN.load(Ordering::SeqCst), 0);
        assert_eq!(REGISTERED_DATA.load(Ordering::SeqCst), 0);
        // The poller's clone stays readable after the document is gone.
        assert_eq!(state.repaint_seq(), 3);
    }

    #[test]
    fn callback_null_and_garbage_payloads_repaint_all() {
        let _serial = CALLBACK_TEST_LOCK.lock().unwrap();
        let office = fake_office();
        let mut doc = office.load("file:///tmp/a.odt").unwrap();
        let state = CallbackState::new();
        doc.register_callback(state.clone()).unwrap();
        engine_callback(LOK_CALLBACK_INVALIDATE_TILES, None);
        engine_callback(LOK_CALLBACK_INVALIDATE_TILES, Some("not a rect"));
        engine_callback(9999, None); // unknown kind: counted, no repaint
        let snap = state.snapshot();
        assert_eq!(snap.tiles_seq, 2);
        assert_eq!(snap.repaint_seq, 2);
        assert_eq!(snap.total, 3);
        assert_eq!(snap.last_invalidation, Some(Invalidation::All));

        // Explicit unregister, then drop must not unregister twice.
        let calls = REGISTER_CALLS.load(Ordering::SeqCst);
        doc.unregister_callback();
        assert_eq!(REGISTERED_FN.load(Ordering::SeqCst), 0);
        drop(doc);
        assert_eq!(REGISTER_CALLS.load(Ordering::SeqCst), calls + 1);
    }

    #[test]
    fn small_n_size_rejects_register_callback() {
        // Engine old enough that registerCallback is past its nSize:
        // registration is an error value, not a wild call, and
        // unregister/drop stay no-ops.
        let class = Box::leak(fake_doc_class(
            offset_of!(LibreOfficeKitDocumentClass, register_callback),
        ));
        let raw = Box::into_raw(Box::new(LibreOfficeKitDocument { p_class: class }));
        let mut doc = Document { raw: NonNull::new(raw).unwrap(), callback: None };
        assert_eq!(
            doc.register_callback(CallbackState::new()),
            Err(LokError::MissingMember("registerCallback"))
        );
        doc.unregister_callback();
    }

    #[test]
    fn offsets_match_header_order() {
        // Pointer-sized slots after n_size, in header order.
        let p = std::mem::size_of::<usize>();
        assert_eq!(offset_of!(LibreOfficeKitClass, destroy), p);
        assert_eq!(offset_of!(LibreOfficeKitClass, document_load), 2 * p);
        assert_eq!(offset_of!(LibreOfficeKitClass, register_callback), 6 * p);
        assert_eq!(offset_of!(LibreOfficeKitClass, get_version_info), 10 * p);
        assert_eq!(offset_of!(LibreOfficeKitDocumentClass, save_as), 2 * p);
        assert_eq!(offset_of!(LibreOfficeKitDocumentClass, paint_tile), 10 * p);
        assert_eq!(
            offset_of!(LibreOfficeKitDocumentClass, register_callback),
            14 * p
        );
        assert_eq!(offset_of!(LibreOfficeKitDocumentClass, post_uno_command), 17 * p);
    }
}
