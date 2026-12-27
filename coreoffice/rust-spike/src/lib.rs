//! Minimal CoreOffice Rust -> Android cdylib spike.
//! Proves: rustc can emit an aarch64-linux-android cdylib exporting a C symbol.

/// Trivial exported symbol to verify linking + symbol visibility.
#[no_mangle]
pub extern "C" fn coreoffice_spike_add(a: i32, b: i32) -> i32 {
    a.wrapping_add(b)
}

#[cfg(test)]
mod tests {
    use super::coreoffice_spike_add;

    #[test]
    fn adds() {
        assert_eq!(coreoffice_spike_add(2, 3), 5);
        assert_eq!(coreoffice_spike_add(-1, 1), 0);
    }
}
