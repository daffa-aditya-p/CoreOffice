# CoreOffice architecture and integration notes

**Status:** proposed architecture; engine and UI integration are not yet implemented.  
**Source baseline:** CoreOffice master at 65046a9e87ae00dcb603f5cec3d496456166e172.

## Non-negotiable boundary

LibreOffice remains the document engine. Writer, Calc, Impress, Draw, Math, VCL, editeng, document layout, formula calculation, import/export filters, and UNO services stay in their original C++ implementation. Rust owns the new application/frontend layer and its state models. No document parser, renderer, spreadsheet formula engine, or compatibility engine is to be reimplemented in Rust.

## Proposed runtime layers

- Rust native frontend: application state, menus, toolbars, panels, and document workspaces.
- Rust application layer: command models, document state, undo/redo coordination, async tasks, and platform-neutral services.
- Rust FFI / C ABI bridge: typed owned values, opaque handles, stable status codes.
- C++ facade over LibreOfficeKit and selected UNO services.
- Original LibreOffice C++ engine.
- Android NDK, Bionic, and ARM64 platform layer.

### Why LibreOfficeKit first

The public LOK headers expose document loading, saving/export, tiled rendering, input events, UNO command dispatch, command-value queries, optional features, and callbacks. The LOK README recommends reusing postUnoCommand(), getCommandValues(), and LOK_CALLBACK_STATE_CHANGED for many interactions before adding narrowly scoped public API.

LOK is the preferred first boundary for document operations and tiled rendering. It is not, by itself, a complete desktop UI API: the new application still has to build command discovery, menus, dialogs, inspectors, selection overlays, text/input handling, and platform affordances. Specific complex operations may need a narrow UNO-facing C++ facade. Do not expose the entire UNO object graph to Rust.

Primary source files:
- include/LibreOfficeKit/LibreOfficeKit.h
- include/LibreOfficeKit/LibreOfficeKit.hxx
- include/LibreOfficeKit/LibreOfficeKitEnums.h
- libreofficekit/README.md
- android/Bootstrap/Makefile.shared
- android/Bootstrap/version.map

## Native library topology

Upstream Android currently combines LibreOffice static archives and its application-specific native code into a single liblo-native-code.so. Its link command uses --no-undefined, DISABLE_DYNLOADING, and a version script. The version script explicitly exports Java_*, JNI_OnLoad, C++ RTTI symbols, and libreofficekit_*; other symbols are local by default.

Consequences:

1. A new Rust cdylib cannot assume it can link directly to internal C++/LOK symbols in that existing object.
2. The first engine bridge should be a small C++ C-ABI facade compiled into the LO native link, with an explicit, reviewed export list (for example, coreoffice_lok_*).
3. The Rust frontend calls only that C ABI. It does not depend on C++ name mangling, STL types, exceptions, UNO interfaces, or LibreOffice object layouts.
4. A separate Rust static library linked into the existing .so is another option, but must be compared against the Android activity/framework integration and symbol/export rules before choosing it.

The Rust Android ABI probe in tools/rust-android-probe/ tests only a generic ABI shared-library build. It does not yet call LibreOffice or stand in for the engine.

## FFI safety contract

All subsequent bridge work must enforce these rules:

- **Opaque ownership:** C++ owns LOK/UNO objects. Rust receives opaque handles only; each handle has one documented owner and one explicit close operation.
- **Thread affinity:** calls that touch an LOK document are serialized on the engine's designated thread. No arbitrary UI callback may invoke LOK concurrently.
- **Callback lifetime:** callback payloads are copied into Rust-owned values before the C++ callback returns. No borrowed C string, tile buffer, or engine pointer is retained without an explicit lifetime/ownership contract.
- **No unwind across C ABI:** catch C++ exceptions inside C++ exports and map them to status/error payloads. Catch Rust panics inside exported Rust functions. Never let either unwind cross an extern C boundary.
- **Input validation:** validate nullability, length limits, UTF-8, enum values, and buffer dimensions at the boundary. A non-null raw pointer must still satisfy its documented readable/writable memory contract; null checks cannot make an arbitrary pointer safe.
- **Reentrancy:** callback events are queued rather than calling back into LOK recursively.
- **Shutdown:** close the document, detach callbacks, drain/join owned worker threads, then destroy the office instance. Activity recreation must not leave callbacks pointing at released Rust state.
- **Error reporting:** return stable numeric status codes and owned error messages. Never encode failure as an empty document or silently ignore save errors.

## Android application and framework evaluation

The existing app is built around LibreOfficeMainActivity extends AppCompatActivity, a Java lifecycle layer, a LOK worker thread, a Gecko-derived tile viewport, and Java overlays/controllers. Replacing that with a NativeActivity-based Rust GUI is a real platform integration change, not a drop-in widget swap.

**Slint is the first framework candidate for a technical spike, not an adopted dependency.** Its Android backend uses Android activity glue and has native text-input integration. It must be tested against the existing application lifecycle, hardware keyboard, Gboard composition, CJK input, clipboard, selection handles, TalkBack, and the required renderers. The current LO Activity is AppCompat-based, so the integration path needs to be demonstrated before making it the product shell.

**egui is not selected yet.** Its Rust integration is attractive, but Android IME and platform accessibility behavior need direct verification for a dense, document-editor UI. A custom on-screen keyboard is not a substitute for Android's native IME contract.

No framework is considered accepted until a spike proves all of the following on an emulator and then a physical Android device:
- native text composition, selection/replacement, CJK/emoji input, autocorrect, and hardware keyboard;
- TalkBack labels, focus order, selection actions, and accessible contextual controls;
- OpenGL ES compatibility and software fallback on unsupported/unstable GPUs;
- Activity pause/resume/recreation, rotation, process death/recovery;
- touch, stylus, mouse, keyboard shortcuts, landscape tablet and multi-window layout;
- no UI-thread blocking, ANR, leaked Activity references, or native crashes.

## AArch64 platform correctness

The upstream `solenv/gbuild/platform/ANDROID_AARCH64_GCC.mk` had the same `-DARM32` define as the 32-bit ARM profile. `include/comphelper/crashzone.hxx` uses `ARM32` to select a `volatile` fallback when `__ARM_PCS_VFP` is absent. On AArch64 this bypasses its lock-free `std::atomic` implementation. The CoreOffice feature branch removes the incorrect `ARM32` define and adds a compile-only test that checks the actual header selects the atomic counter type under the NDK AArch64 compiler. This is a narrow platform-configuration correction, not a change to the document engine's algorithms.

## Engine feature registration

The current Android app generates native-code.cxx with these groups:

    native-code.py -j -g core -g writer -g calc -g draw -g edit

The draw group contains Impress document, slide-controller, animation, and PowerPoint-related registrations. The separate math group is not selected by that command, but some Math formula-document and XML filter constructors are present in core and edit. Therefore Math support must be verified by service discovery and round-trip tests; group names alone do not establish full Math availability.

The Android mobile config also removes many desktop UI registry sections. Do not equate a removed toolbar/menu registration with removal of the corresponding C++ engine module, and do not equate a present module with a usable frontend feature.

## Save and document integrity policy

The app must keep the original file intact until a complete save has succeeded. For file-backed documents, write to an app-private temporary file, flush and validate the result, then replace the destination where the provider supports atomic rename. With Android Storage Access Framework content:// providers, atomic rename is not guaranteed; use a staged write/copy strategy, check the provider result, and retain a recovery copy until the destination is confirmed. Autosave and crash recovery must be tested against interruption at every write stage.

Macros in untrusted documents must never execute automatically. Offline operation is a requirement; network access must not be needed to open, edit, save, recalculate, or export a local document.
