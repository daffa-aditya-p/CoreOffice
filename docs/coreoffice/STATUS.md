# CoreOffice engineering status

**Snapshot:** 2026-12-27  
**Work branch:** coreoffice/phase-1-rust-android-proof  
**Base:** 65046a9e87ae00dcb603f5cec3d496456166e172  
**Upstream comparison:** LibreOffice/core master at cc957e7c78a1099fb194ec3b5b47f95b854fbe14

## What this milestone is

This is the first auditable engineering checkpoint: source-tree audit, architecture decisions, a small Rust Android ABI probe, and a pinned ARM64 cross-compilation workflow. It is not a CoreOffice APK, a LibreOffice engine build, or a desktop-feature-parity claim.

The remote feature branch is isolated from master. No file on the default branch was changed. The ChatGPT execution host did not contain the developer's local clone, so no local file, index, or uncommitted change was read or modified.

## Repository state

- daffa-aditya-p/CoreOffice contains the full LibreOffice core source tree and Android application/build sources.
- At this snapshot, CoreOffice master was five commits behind upstream and had no commits ahead of upstream.
- The repository had only the existing .github/workflows/lockdown.yml workflow. It closes newly opened issues and pull requests because the original LibreOffice mirror workflow treats GitHub as read-only.
- The baseline Android application is under android/; it is not a new CoreOffice Rust frontend.

## Execution environment audit

The active shell was an isolated Linux x86_64 container, not the developer's workstation:

| Check | Observed |
|---|---|
| Working directory | / |
| OS / architecture | Linux x86_64 |
| Available disk | 32 GiB overlay; approximately 30 GiB free |
| RAM | 5.8 GiB total; approximately 4.7 GiB available |
| clang | 17 |
| CMake | 3.31.6 |
| Java | OpenJDK 21 |
| Rust / Cargo / rustup | Not installed |
| Android SDK / NDK / Gradle / ADB | Not installed |
| GitHub CLI (gh) | Not installed |
| Local CoreOffice checkout | Not mounted |
| Shell network access | DNS resolution to external hosts failed |

The GitHub integration could read and write the remote repository. It was used to create this feature branch. The shell could not run repository-local git status, gh auth status, Cargo, Gradle, ADB, or a local Android build. A failed git status from / is not evidence that the developer's clone is clean.

## Mandatory skill audit

The source files below were read. Their applicable engineering rules were applied to this audit and implementation. The skills' own installers and hooks were not installed or executed: this is a ChatGPT tool harness, not one of the agent hosts supported by these repositories, and it has no generic third-party skill/plugin loader.

| Skill | Source inspected | Result in this session |
|---|---|---|
| Rust Anything | erkamyaman/rust-anything v6.4.1; skills/rust-anything/SKILL.md blob 3714369a761e204d14858de182523d06786a5016; install docs | Read. CLI/setup/doctor not run because Rust/Cargo are absent and its setup does not target this harness. Use only for small, behavior-recordable Rust application units—not for translating LibreOffice's C++ engine. |
| Ponytail | DietrichGebert/ponytail; skills/ponytail/SKILL.md blob d64edd32265ba21cbf5270158f04e97d96925f27; skills/ponytail-review/SKILL.md | Full-mode principles and review checklist applied manually: smallest complete diff, reuse, no speculative layers, tests for non-trivial logic, and code review against callers and failure modes. Plugin/hooks not installed. |
| Caveman | JuliusBrussee/caveman; plugins/caveman/skills/caveman/SKILL.md blob 9a94044529e5ee1576361c891b4a271504518e6f; installer and security policy | Read. Normal Caveman voice preserves technical facts; ultracave and megacave are more compressed alternatives. No Caveman runtime, telemetry, proxy, or hook was installed or enabled. |
| Karpathy Skills | Original forrestchang/andrej-karpathy-skills repository now redirects to multica-ai/andrej-karpathy-skills; CLAUDE.md blob daced9bd64f25908ebedeb4701fb406985dc8366 | Read and applied: think before coding, simplicity first, surgical edits, measurable acceptance criteria. No Claude Code/Cursor rules can be activated in this ChatGPT host. |

No credentials were passed to any of these repositories or installers.

## Source audit findings

1. The Android app links LibreOffice's static archives and application-specific code into a single liblo-native-code.so. See android/Bootstrap/Makefile.shared.
2. Android's generated component registry is produced with -g core -g writer -g calc -g draw -g edit. The draw group contains Impress document and animation registrations. The separate math group is not selected, although some Math document and XML registrations occur in core and edit; Math availability therefore needs runtime service/round-trip tests, not a blanket enabled/disabled claim.
3. android/mobile-config.py strips multiple desktop UI registry sections (including generic commands, Draw/Impress command configuration, and Sidebar configuration) from the mobile configuration. It also changes the Microsoft import configuration property. This is application configuration/UI filtering, not proof that all corresponding C++ engine code is absent.
4. android/app/build.gradle.kts still defines a stripped-UI variant and an editing variant. The current frontend is Java/Android UI code, not a desktop-class ribbon/menu/property-inspector experience.
5. LibreOfficeMainActivity extends AppCompatActivity. The current LOKitInputConnectionHandler.onCreateInputConnection() returns null; full native IME composition must be tested and improved explicitly.
6. The current Android distro configuration includes --disable-largefile and --disable-poppler. These choices need revisiting against large-document and PDF requirements.
7. android/Bootstrap/version.map exports Java_*, JNI_OnLoad, C++ RTTI symbols, and libreofficekit_*, then localizes other symbols. A separate Rust shared object must not assume every LOK/C++ symbol is already link-visible.

## Current verification

| Check | Status |
|---|---|
| Source-tree and Android integration audit | Done by GitHub source inspection; AArch64 `CrashZone` macro regression fixed, compile gate pending CI |
| Rust Anything/Ponytail/Caveman/Karpathy source review | Done; not installed into ChatGPT host |
| Rust host unit tests | Passed: 6/6 in CI run 52078905260 |
| Rust aarch64-linux-android shared-library build | Pending CI |
| ELF architecture and glibc dependency inspection | Pending CI |
| LibreOffice Android baseline build | Not run |
| APK package/install test | Not run |
| Emulator or physical-device test | Not run |
| Writer/Calc/Impress/Draw/Math regression suite | Not run |
| DOCX/XLSX/PPTX round-trip comparison | Not run |
| Performance, memory, ANR, crash, and accessibility tests | Not run |

No APK, engine build, emulator test, physical-device test, or feature-parity pass is claimed at this milestone.

## Blockers and next gate

- The developer's local checkout must be connected to a real development shell before local uncommitted changes can be inspected or preserved across local edits.
- The Rust Android ABI workflow must pass before selecting Rust FFI integration details.
- A separate upstream Android baseline build must establish current ARM64 build feasibility and resource use. The 14 GiB disk / 16 GiB RAM standard public runner is appropriate for the small Rust proof, but is not assumed sufficient for a full LibreOffice build.
- Framework selection remains open until an Android UI spike proves IME composition, accessibility/TalkBack, GPU fallback, lifecycle recreation, keyboard/mouse, and tablet/windowed layouts.
- The C++ bridge must be designed around the LOK thread/callback contract and symbol visibility before any UI feature is wired to the engine.
