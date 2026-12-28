# CoreOffice M2 — Android vertical slice

One Activity, original LibreOffice engine, Rust bridge. This proves the
path end to end; it is not the desktop-class UI yet.

## Architecture

```
MainActivity (Kotlin, UI thread)
  PageView: draws tile bitmap, pan, tap=Cursor, soft keyboard
  Bold / Save buttons
        |  JNI (blocking calls, background executor)
CoreOfficeNative (Kotlin object, System.loadLibrary engine + bridge)
        |
libcoreoffice_native.so (Rust cdylib, app/native)
  JNI exports -> mpsc channel -> ONE dedicated LOK thread
        |
coreoffice-lok (Rust, ../../lok)  safe LOK C ABI wrapper, nSize-checked
        |
liblo-native-code.so (engine build run 52084138622)
  libreofficekit_hook(installPath) -> documentLoad -> paintTile ...
```

Design decisions:

- **Separate native crate** instead of extending coreoffice-lok: the
  wrapper stays a pure host-testable binding; JNI/threading/Android
  concerns live in `app/native`, depending on the wrapper by path.
- **Zero external crates.** JNI is a stable C ABI; the five vtable slots
  used are named by index counted from jni.h and asserted in tests.
  dlopen/dlsym come from libdl. `panic=abort` in release so no unwind
  crosses into the JVM; ordinary errors return -1/null plus
  `nativeLastError()`.
- **Engine entry** is `libreofficekit_hook`, verified exported from the
  artifact `.so` with `nm -D` (2026-12-28). Kotlin loads the engine
  first; Rust dlopens it again for the symbol.
- **Engine libs + install assets** are taken from the upstream viewer
  APK inside the verified engine artifact (all NSS/sqlite `.so`s and
  `assets/program` + `assets/share`), engine stripped in CI. Assets are
  extracted to filesDir on first launch; that dir is the LOK install
  path.
- **Tiles**: whole viewport painted as one BGRA tile, R/B swapped for
  Android ARGB_8888. Pan repaints; no tile cache yet.

## What works (host-verified)

- `cargo test` app/native: 5 passed — dispatch round-trip against a fake
  engine (open/size/paint/mouse/key/uno/save/close), error propagation
  as values, all commands on one non-caller thread, error guard,
  JNI vtable indices.
- `cargo test` lok: 8 passed (unchanged).
- Workflow YAML parses; Gradle files are syntax-checked by eye only —
  no JDK in this VM, so `assembleDebug` first runs in CI.

## Honest limits

- **No device test yet.** First real run is the CI-built APK on a
  physical arm64 device. Engine init (hook + extracted assets) is the
  most likely first failure point; logcat tag `CoreOffice` + status
  line carry the error.
- IME is minimal: commitText + backspace only. No composing region,
  no selection handles, no cursor overlay (cursor drawn by engine tile
  only if it invalidates), no `registerCallback` yet, so tile refresh
  after typing is a manual repaint, not invalidation-driven.
- Single page-width zoom, pan only, no pinch zoom, no tile grid.
- Backspace key code 1283 is from LibreOfficeKitEnums memory; verify
  against the header before trusting it.
- Debug APK, unsigned for release, arm64-v8a only, minSdk 24,
  compileSdk/targetSdk 36, AGP 9.5.0 (upstream), Gradle 9.1.0 pinned,
  Kotlin 2.2.0. No Gradle wrapper jar committed yet; CI downloads the
  pinned distribution.
- Sample document is a generated minimal ODT, not yet validated by
  opening it in desktop LibreOffice.

## Acceptance checklist vs ARCHITECTURE_NOTES §9

1. lok_init on bundled install dir from dedicated thread — code done
   (hook variant), device proof pending.
2. Open bundled ODT via documentLoad + initializeForRendering +
   getDocumentSize — code done; DOCX second run pending.
3. Tile render/pan — code done (single viewport tile); pinch zoom and
   INVALIDATE_TILES pending callbacks.
4. Tap cursor + keyboard + .uno:Bold — code done; STATE_CHANGED
   readback pending callbacks.
5. saveAs to app-private storage — code done; reopen-verify pending.
6. Lifecycle: Activity recreation keeps engine initialized, document
   closed on destroy — code done; device proof pending.
