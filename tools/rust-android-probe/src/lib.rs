#![deny(unsafe_op_in_unsafe_fn)]

use core::panic::{AssertUnwindSafe, catch_unwind};
use core::slice;
use core::str;

pub const ABI_VERSION: u32 = 1;

pub const COREOFFICE_RUST_PROBE_OK: i32 = 0;
pub const COREOFFICE_RUST_PROBE_NULL_POINTER: i32 = 1;
pub const COREOFFICE_RUST_PROBE_INVALID_UTF8: i32 = 2;
pub const COREOFFICE_RUST_PROBE_INVALID_LENGTH: i32 = 3;
pub const COREOFFICE_RUST_PROBE_PANIC: i32 = 255;

fn ffi_guard(operation: impl FnOnce() -> i32) -> i32 {
    catch_unwind(AssertUnwindSafe(operation)).unwrap_or(COREOFFICE_RUST_PROBE_PANIC)
}

/// Returns the ABI version implemented by this shared library.
#[unsafe(no_mangle)]
pub extern "C" fn coreoffice_rust_probe_abi_version() -> u32 {
    ABI_VERSION
}

/// Checks whether a byte span contains valid UTF-8.
///
/// This function is a small ABI-contract probe, not a document parser.
///
/// # Safety
///
/// When len > 0, data must point to at least len readable bytes for the
/// duration of the call. A null pointer is accepted only when len == 0.
/// The caller retains ownership; this function never stores the pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn coreoffice_rust_probe_validate_utf8(
    data: *const u8,
    len: usize,
) -> i32 {
    ffi_guard(|| {
        if data.is_null() {
            return if len == 0 {
                COREOFFICE_RUST_PROBE_OK
            } else {
                COREOFFICE_RUST_PROBE_NULL_POINTER
            };
        }

        if len > isize::MAX as usize {
            return COREOFFICE_RUST_PROBE_INVALID_LENGTH;
        }

        // SAFETY: the C ABI caller guarantees that data covers len readable bytes.
        let bytes = unsafe { slice::from_raw_parts(data, len) };

        if str::from_utf8(bytes).is_ok() {
            COREOFFICE_RUST_PROBE_OK
        } else {
            COREOFFICE_RUST_PROBE_INVALID_UTF8
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_abi_version() {
        assert_eq!(coreoffice_rust_probe_abi_version(), ABI_VERSION);
    }

    #[test]
    fn accepts_valid_utf8() {
        let input = "CoreOffice — 日本語 — 📄".as_bytes();
        // SAFETY: input.as_ptr() refers to input.len() readable bytes.
        let status = unsafe {
            coreoffice_rust_probe_validate_utf8(input.as_ptr(), input.len())
        };
        assert_eq!(status, COREOFFICE_RUST_PROBE_OK);
    }

    #[test]
    fn rejects_invalid_utf8() {
        let input = [0xF0_u8, 0x28, 0x8C, 0x28];
        // SAFETY: input.as_ptr() refers to input.len() readable bytes.
        let status = unsafe {
            coreoffice_rust_probe_validate_utf8(input.as_ptr(), input.len())
        };
        assert_eq!(status, COREOFFICE_RUST_PROBE_INVALID_UTF8);
    }

    #[test]
    fn handles_null_pointer_contract() {
        // SAFETY: null is explicitly allowed for an empty span.
        let empty_status = unsafe {
            coreoffice_rust_probe_validate_utf8(core::ptr::null(), 0)
        };
        // SAFETY: null with a non-zero length is rejected before dereferencing.
        let invalid_status = unsafe {
            coreoffice_rust_probe_validate_utf8(core::ptr::null(), 1)
        };

        assert_eq!(empty_status, COREOFFICE_RUST_PROBE_OK);
        assert_eq!(invalid_status, COREOFFICE_RUST_PROBE_NULL_POINTER);
    }

    #[test]
    fn rejects_impossible_length_before_slice_creation() {
        let status = unsafe {
            coreoffice_rust_probe_validate_utf8(
                core::ptr::NonNull::<u8>::dangling().as_ptr(),
                usize::MAX,
            )
        };
        assert_eq!(status, COREOFFICE_RUST_PROBE_INVALID_LENGTH);
    }

    #[test]
    fn translates_panics_to_status_codes() {
        let status = ffi_guard(|| panic!("probe panic"));
        assert_eq!(status, COREOFFICE_RUST_PROBE_PANIC);
    }
}
