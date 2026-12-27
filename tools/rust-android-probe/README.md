# Rust Android ABI probe

This is a small, dependency-free build and ABI test. It verifies that the pinned Rust toolchain can produce an ARM64 Android ELF shared library with a C-callable surface.

It is **not** a document engine, parser, renderer, LibreOffice substitute, application frontend, or APK. No LibreOffice source is linked into this probe.

## Pinned build inputs

- Rust: 1.101.0
- Target: aarch64-linux-android
- Android NDK: 30.0.16248370 (r30, current LTS at the time of this snapshot)
- Linker API floor for this probe: Android API 21
- Dependencies: Rust standard library only

## What the ABI checks

- Stable extern "C" function names and fixed-width status codes.
- Null-pointer/length contract checks.
- UTF-8 validation without taking ownership of the caller's memory.
- catch_unwind containment so a Rust panic becomes an error status rather than crossing the C ABI.
- Unit tests for valid/invalid UTF-8, null spans, impossible lengths, and panic translation.

Raw pointers still require the caller to satisfy the documented readable-memory contract. A null check cannot make an arbitrary pointer safe.

## Local build

Install Rust 1.101.0 and the Android NDK r30 first, then:

~~~sh
cd tools/rust-android-probe
cargo +1.101.0 fmt --check
cargo +1.101.0 clippy --all-targets -- -D warnings
cargo +1.101.0 test --locked

export ANDROID_NDK_HOME="$ANDROID_SDK_ROOT/ndk/30.0.16248370"
export PATH="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin:$PATH"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android21-clang"

cargo +1.101.0 build --locked --release --target aarch64-linux-android
~~~

The GitHub Actions workflow performs the same checks and inspects the ELF machine type, dynamic dependencies, and exported ABI symbols.

## Scope boundary

Passing this probe proves only Rust-to-Android-ARM64 toolchain and generic ABI viability. It does not prove LOK integration, the C++ bridge, UI framework suitability, Android runtime loading, or a LibreOffice APK build. Those are separate acceptance gates.
