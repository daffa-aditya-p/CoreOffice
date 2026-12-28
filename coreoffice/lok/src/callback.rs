//! LibreOfficeKit document callbacks: tile invalidation and friends.
//!
//! Signatures and enum values are from the real headers at CoreOffice
//! commit 65046a9, read 2026-12-28:
//! - `LibreOfficeKitTypes.h`: `typedef void (*LibreOfficeKitCallback)
//!   (int nType, const char* pPayload, void* pData);`
//! - `LibreOfficeKit.h`: document `registerCallback(pThis, pCallback,
//!   pData)` (office has one too; not registered here — document
//!   callbacks are what repaint needs, office callbacks are mostly
//!   load-time status/password prompts).
//! - `LibreOfficeKitEnums.h`: the `LOK_CALLBACK_*` values below.
//!
//! Threading contract we design for: the engine may invoke the callback
//! from its own thread, at any time while registered, including while
//! another thread is inside a LOK call. So the trampoline does the
//! minimum that cannot block and cannot panic: bump atomic sequence
//! numbers, and copy the payload into a mutex only via `try_lock`
//! (a contended lock drops the payload copy, never the sequence bump,
//! so a repaint is never lost). Consumers poll the sequence numbers —
//! see `app/native` for why polling beats a JNI upcall here.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// `LOK_CALLBACK_INVALIDATE_TILES`: payload `"x, y, width, height"` in
/// twips, or `"EMPTY"` when all tiles must be dropped.
pub const LOK_CALLBACK_INVALIDATE_TILES: c_int = 0;
/// `LOK_CALLBACK_INVALIDATE_VISIBLE_CURSOR`: cursor rect moved/resized.
pub const LOK_CALLBACK_INVALIDATE_VISIBLE_CURSOR: c_int = 1;
/// `LOK_CALLBACK_CURSOR_VISIBLE`: payload `"true"` / `"false"`.
pub const LOK_CALLBACK_CURSOR_VISIBLE: c_int = 5;
/// `LOK_CALLBACK_STATE_CHANGED`: payload like `".uno:Bold=true"`.
pub const LOK_CALLBACK_STATE_CHANGED: c_int = 8;
/// `LOK_CALLBACK_DOCUMENT_SIZE_CHANGED`: payload `"width, height"` twips.
pub const LOK_CALLBACK_DOCUMENT_SIZE_CHANGED: c_int = 13;

/// The C callback type, exactly as in `LibreOfficeKitTypes.h`.
pub type LibreOfficeKitCallback =
    unsafe extern "C" fn(n_type: c_int, p_payload: *const c_char, p_data: *mut c_void);

/// What an `INVALIDATE_TILES` payload asked us to repaint. Anything we
/// cannot parse is `All`: repainting too much is safe, too little is a
/// stale screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalidation {
    All,
    Rect { x: i64, y: i64, w: i64, h: i64 },
}

impl Invalidation {
    fn parse(payload: Option<&str>) -> Invalidation {
        let Some(payload) = payload.map(str::trim).filter(|p| !p.is_empty()) else {
            return Invalidation::All;
        };
        if payload == "EMPTY" {
            return Invalidation::All;
        }
        let mut parts = payload.split(',').map(|p| p.trim().parse::<i64>());
        match (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(Ok(x)), Some(Ok(y)), Some(Ok(w)), Some(Ok(h)), None) if w > 0 && h > 0 => {
                Invalidation::Rect { x, y, w, h }
            }
            _ => Invalidation::All,
        }
    }
}

/// Point-in-time copy of everything the callback has recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackSnapshot {
    /// Bumped by `INVALIDATE_TILES` only.
    pub tiles_seq: u64,
    /// Bumped by `INVALIDATE_VISIBLE_CURSOR` only.
    pub cursor_seq: u64,
    /// Bumped by anything that needs a repaint in a client with no
    /// cursor overlay: tiles, visible-cursor, cursor visibility, and
    /// document size. Poll this one to decide whether to repaint.
    pub repaint_seq: u64,
    pub state_changed_seq: u64,
    pub size_changed_seq: u64,
    /// Every callback received, known kind or not.
    pub total: u64,
    pub last_kind: Option<c_int>,
    pub last_invalidation: Option<Invalidation>,
    /// Last `STATE_CHANGED` payload, e.g. `".uno:Bold=true"`.
    pub last_state_changed: Option<String>,
    /// Last `DOCUMENT_SIZE_CHANGED` payload, `"width, height"` twips.
    pub last_size_changed: Option<String>,
}

struct Inner {
    tiles_seq: AtomicU64,
    cursor_seq: AtomicU64,
    repaint_seq: AtomicU64,
    state_changed_seq: AtomicU64,
    size_changed_seq: AtomicU64,
    total: AtomicU64,
    last_kind: AtomicI32,
    has_last_kind: std::sync::atomic::AtomicBool,
    // Payload copies only; sequence numbers above are the source of
    // truth, so a dropped copy (try_lock contention) loses detail,
    // never the fact that something changed.
    last_invalidation: Mutex<Option<Invalidation>>,
    last_state_changed: Mutex<Option<String>>,
    last_size_changed: Mutex<Option<String>>,
}

impl Inner {
    fn handle(&self, kind: c_int, payload: Option<&str>) {
        self.total.fetch_add(1, Ordering::SeqCst);
        self.last_kind.store(kind, Ordering::SeqCst);
        self.has_last_kind.store(true, Ordering::SeqCst);
        match kind {
            LOK_CALLBACK_INVALIDATE_TILES => {
                self.tiles_seq.fetch_add(1, Ordering::SeqCst);
                self.repaint_seq.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut slot) = self.last_invalidation.try_lock() {
                    *slot = Some(Invalidation::parse(payload));
                }
            }
            LOK_CALLBACK_INVALIDATE_VISIBLE_CURSOR => {
                self.cursor_seq.fetch_add(1, Ordering::SeqCst);
                self.repaint_seq.fetch_add(1, Ordering::SeqCst);
            }
            LOK_CALLBACK_CURSOR_VISIBLE | LOK_CALLBACK_DOCUMENT_SIZE_CHANGED => {
                self.repaint_seq.fetch_add(1, Ordering::SeqCst);
                if kind == LOK_CALLBACK_DOCUMENT_SIZE_CHANGED {
                    self.size_changed_seq.fetch_add(1, Ordering::SeqCst);
                    if let Ok(mut slot) = self.last_size_changed.try_lock() {
                        *slot = payload.map(str::to_string);
                    }
                }
            }
            LOK_CALLBACK_STATE_CHANGED => {
                self.state_changed_seq.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut slot) = self.last_state_changed.try_lock() {
                    *slot = payload.map(str::to_string);
                }
            }
            _ => {}
        }
    }
}

/// Shared callback state. Clone it to poll from another thread while
/// the `Document` owns the registered clone. Cheap: one `Arc`.
#[derive(Clone)]
pub struct CallbackState {
    inner: Arc<Inner>,
}

impl Default for CallbackState {
    fn default() -> Self {
        Self::new()
    }
}

impl CallbackState {
    pub fn new() -> CallbackState {
        CallbackState {
            inner: Arc::new(Inner {
                tiles_seq: AtomicU64::new(0),
                cursor_seq: AtomicU64::new(0),
                repaint_seq: AtomicU64::new(0),
                state_changed_seq: AtomicU64::new(0),
                size_changed_seq: AtomicU64::new(0),
                total: AtomicU64::new(0),
                last_kind: AtomicI32::new(0),
                has_last_kind: std::sync::atomic::AtomicBool::new(false),
                last_invalidation: Mutex::new(None),
                last_state_changed: Mutex::new(None),
                last_size_changed: Mutex::new(None),
            }),
        }
    }

    /// The `pData` pointer handed to `registerCallback`. Valid while
    /// any clone of this state is alive; `Document` keeps one clone
    /// for exactly as long as the callback is registered.
    pub(crate) fn data_ptr(&self) -> *mut c_void {
        Arc::as_ptr(&self.inner) as *mut c_void
    }

    /// Record one callback. Also the seam host tests and fake engines
    /// use to simulate the engine. Never blocks (payload stores are
    /// `try_lock`) and never panics on hostile input: unknown kinds
    /// are counted, null/unparseable payloads degrade to "repaint
    /// everything".
    pub fn handle(&self, kind: c_int, payload: Option<&str>) {
        self.inner.handle(kind, payload);
    }

    /// Just the repaint sequence: one atomic load, safe to poll from
    /// any thread at any rate the UI likes.
    pub fn repaint_seq(&self) -> u64 {
        self.inner.repaint_seq.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> CallbackSnapshot {
        let inner = &self.inner;
        fn read<T: Clone>(slot: &Mutex<Option<T>>) -> Option<T> {
            match slot.lock() {
                Ok(guard) => guard.clone(),
                Err(poisoned) => poisoned.into_inner().clone(),
            }
        }
        CallbackSnapshot {
            tiles_seq: inner.tiles_seq.load(Ordering::SeqCst),
            cursor_seq: inner.cursor_seq.load(Ordering::SeqCst),
            repaint_seq: inner.repaint_seq.load(Ordering::SeqCst),
            state_changed_seq: inner.state_changed_seq.load(Ordering::SeqCst),
            size_changed_seq: inner.size_changed_seq.load(Ordering::SeqCst),
            total: inner.total.load(Ordering::SeqCst),
            last_kind: inner
                .has_last_kind
                .load(Ordering::SeqCst)
                .then(|| inner.last_kind.load(Ordering::SeqCst)),
            last_invalidation: read(&inner.last_invalidation),
            last_state_changed: read(&inner.last_state_changed),
            last_size_changed: read(&inner.last_size_changed),
        }
    }
}

/// Cap on payload bytes copied out of the engine. Invalidation and
/// state payloads are short; selection payloads can be long and we do
/// not store those. Truncation degrades parsing to `Invalidation::All`
/// or a shortened state string — never to unsoundness.
const MAX_PAYLOAD_BYTES: usize = 4096;

/// The function pointer registered with the engine.
///
/// # Safety
/// `p_data` must be null or the `data_ptr()` of a live `CallbackState`
/// (guaranteed by `Document`, which owns a clone while registered and
/// unregisters before destroying the document). `p_payload` must be
/// null or a NUL-terminated C string valid for the call.
pub(crate) unsafe extern "C" fn callback_trampoline(
    n_type: c_int,
    p_payload: *const c_char,
    p_data: *mut c_void,
) {
    // No panic may cross into C. The body is written not to panic;
    // catch_unwind is the belt to that suspenders (release builds use
    // panic=abort, where this is a no-op and the no-panic writing is
    // what actually protects us).
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if p_data.is_null() {
            return;
        }
        // SAFETY: per the contract above, p_data points at a live
        // Inner for the duration of the call.
        let inner = unsafe { &*(p_data as *const Inner) };
        let payload = if p_payload.is_null() {
            None
        } else {
            // SAFETY: non-null payload is a NUL-terminated C string.
            let bytes = unsafe { CStr::from_ptr(p_payload) }.to_bytes();
            let capped = &bytes[..bytes.len().min(MAX_PAYLOAD_BYTES)];
            Some(String::from_utf8_lossy(capped).into_owned())
        };
        inner.handle(n_type, payload.as_deref());
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidation_parsing_is_defensive() {
        assert_eq!(
            Invalidation::parse(Some("100, 200, 300, 400")),
            Invalidation::Rect { x: 100, y: 200, w: 300, h: 400 }
        );
        assert_eq!(Invalidation::parse(Some("EMPTY")), Invalidation::All);
        assert_eq!(Invalidation::parse(None), Invalidation::All);
        assert_eq!(Invalidation::parse(Some("")), Invalidation::All);
        assert_eq!(Invalidation::parse(Some("garbage")), Invalidation::All);
        assert_eq!(Invalidation::parse(Some("1,2,3")), Invalidation::All);
        assert_eq!(Invalidation::parse(Some("1,2,-3,4")), Invalidation::All);
        assert_eq!(Invalidation::parse(Some("1,2,3,4,5")), Invalidation::All);
    }

    #[test]
    fn handle_records_kinds_and_payloads() {
        let state = CallbackState::new();
        state.handle(LOK_CALLBACK_INVALIDATE_TILES, Some("0, 0, 1440, 1440"));
        state.handle(LOK_CALLBACK_INVALIDATE_VISIBLE_CURSOR, None);
        state.handle(LOK_CALLBACK_STATE_CHANGED, Some(".uno:Bold=true"));
        state.handle(LOK_CALLBACK_DOCUMENT_SIZE_CHANGED, Some("12240, 15840"));
        state.handle(9999, Some("unknown kind")); // counted, otherwise ignored
        let snap = state.snapshot();
        assert_eq!(snap.tiles_seq, 1);
        assert_eq!(snap.cursor_seq, 1);
        assert_eq!(snap.repaint_seq, 3); // tiles + cursor + size
        assert_eq!(snap.state_changed_seq, 1);
        assert_eq!(snap.size_changed_seq, 1);
        assert_eq!(snap.total, 5);
        assert_eq!(snap.last_kind, Some(9999));
        assert_eq!(
            snap.last_invalidation,
            Some(Invalidation::Rect { x: 0, y: 0, w: 1440, h: 1440 })
        );
        assert_eq!(snap.last_state_changed.as_deref(), Some(".uno:Bold=true"));
        assert_eq!(snap.last_size_changed.as_deref(), Some("12240, 15840"));
        assert_eq!(state.repaint_seq(), 3);
    }

    #[test]
    fn null_payload_invalidation_still_repaints() {
        let state = CallbackState::new();
        state.handle(LOK_CALLBACK_INVALIDATE_TILES, None);
        let snap = state.snapshot();
        assert_eq!(snap.repaint_seq, 1);
        assert_eq!(snap.last_invalidation, Some(Invalidation::All));
    }
}
