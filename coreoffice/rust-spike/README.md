# CoreOffice Rust -> Android spike

Minimal cdylib proving Rust cross-compiles for `aarch64-linux-android`
(ARM64, Bionic) with a C ABI export (`coreoffice_spike_add`).
Built and ELF-inspected by `.github/workflows/rust-android-spike.yml`
(pinned Rust 1.101.0, NDK r27d, API 21). Not product code.
