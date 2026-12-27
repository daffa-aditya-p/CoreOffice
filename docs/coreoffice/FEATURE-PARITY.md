# CoreOffice feature-parity matrix

**Comparison baseline:** LibreOffice source commit 65046a9e87ae00dcb603f5cec3d496456166e172.  
**Status date:** 2026-12-27.

This matrix deliberately separates engine source, Android component registration, public application API, frontend UI, and tests. A source directory is not proof that a feature is linked, registered, visible in the UI, or correct at runtime.

## Status legend

- **Source:** relevant engine source is present in this repository.
- **Android registration:** the current Android component-registration inputs include relevant constructors/services. It is not a runtime test.
- **LOK/API:** a public LOK operation/callback can support some interaction; it is not proof every option/dialog is exposed.
- **Current Android UI:** capabilities of the existing upstream mobile frontend, not the planned CoreOffice frontend.
- **Test:** evidence from a completed runtime/regression test. Not run means no result exists.

## Application modules

| Area | Engine source | Android registration evidence | LOK/API exposure | Current Android UI | Test |
|---|---|---|---|---|---|
| Writer | sw/, editeng/, oox/, filter/ present | writer, core, and edit groups selected; Writer document and RTF/DOCX-related constructors appear in the generated map inputs | Document load/save, tiles, input events, UNO dispatch/state callbacks; no dedicated API for every Writer dialog | Mobile document view and limited formatting/search controls; no full desktop ribbon, styles panel, ruler, bibliography, mail-merge, review, or page-layout workspace established | Not run |
| Calc | sc/, oox/, formula and filter source present | calc, core, and edit groups selected; Calc document, Excel format detector, formula parser, and Calc-related constructors are listed | Cell cursor/formula/selection/header callbacks, command values, UNO dispatch, document save/render | Spreadsheet view and Calc header controller exist; no complete desktop formula bar, function wizard, pivot/chart/data-validation/conditional-formatting/property UI established | Not run |
| Impress | sd/, animation source and PowerPoint filters present | draw group is selected and includes sd_PresentationDocument, slide/layout controllers, animation classes, and PowerPoint-related constructors | Generic document/part/render/input and UNO command mechanisms; no proof all Impress editor interactions are surfaced | Presentation activity/slideshow path exists; full slide editor, masters, animation/timing inspector, speaker notes, and slide sorter parity not established | Not run |
| Draw | sd/, svx/, drawing-layer and graphic-filter source present | draw group selected; drawing document and graphic-filter-related registrations appear | Generic LOK document commands, rendering and callbacks | No desktop-class object inspector, layers panel, shape toolbar, or diagram editor parity established | Not run |
| Math | starmath/ present | The separate math group is not selected by Android's generator command. Some formula-document and Math XML constructors are in core/edit; exact service completeness is unknown | Generic load/save/render and UNO command paths; direct Math editor controls not demonstrated | No Math formula editor UI established | Not run |

## File formats and interoperability

| Format family | Source / registration evidence | Android configuration/UI caveat | Round-trip test |
|---|---|---|---|
| ODT / OTT / flat ODF | Writer and XML filter sources present; Writer constructors selected | MIME types appear in the Android manifest; this only advertises intents | Not run |
| DOC / DOCX / RTF | Writer filters and RTF/DOCX-related constructors appear in Android's selected groups | mobile-config.py changes the Microsoft import configuration property; inspect runtime filter availability rather than trusting MIME declarations | Not run |
| ODS / XLS / XLSX / CSV | Calc source, Excel format detector, and formula parser are present in selected groups | Android manifest advertises these formats; complete Calc import/export configuration remains unverified | Not run |
| ODP / PPT / PPTX | Impress source and PowerPoint-related constructors appear in the selected draw group | Current PresentationActivity is not a desktop slide editor; filter import/export still requires runtime verification | Not run |
| Draw / SVG / WMF / EMF / SVM | Drawing and graphic-filter code is present; selected draw registrations include SVG import/export and related services | Individual graphic filters may have build-time feature guards | Not run |
| PDF import/export | PDF-related source and registrations exist, some guarded by build features | LibreOfficeAndroid.conf includes --disable-poppler; distinguish this from PDF export and other PDF pathways | Not run |

## Cross-cutting capabilities

| Capability | Engine/API evidence | Frontend requirement | Test |
|---|---|---|---|
| Document layout and pagination | Writer/Draw/VCL sources; tiled rendering and invalidation callbacks | Page setup, rulers, margins, header/footer, sections, print preview and navigation UI | Not run |
| Spreadsheet calculation | Calc source and formula/cell callbacks | Formula bar, function wizard, selection/range model, sheet controls, error presentation | Not run |
| Charts and pivot tables | Chart/Calc source and registry configuration exist in the tree | Chart editor, pivot wizard, data-range/property inspector and accessible controls | Not run |
| Track changes and comments | Writer sources and LOK redline/comment callbacks | Review pane, accept/reject controls, author/date display and comment editor | Not run |
| Animation and transitions | Animation constructors in the selected draw group | Timeline, effect/transition controls, preview and presentation mode | Not run |
| UNO services | UNO runtime, service registries and LOK command channel present | Command discovery, state sync, typed argument models, safe dialogs and permissions | Not run |
| PDF export / printing | Export and Android print integration code paths exist | Destination picker, print/export options and result validation | Not run |
| Unicode / complex scripts / IME | VCL/text sources and Android keyboard adapter present | Correct Android InputConnection, preedit/composition, selection, clipboard, RTL/CJK/font fallback | Not run |
| Accessibility | Android UI widgets and native platform accessibility APIs available | TalkBack semantics, focus order, accessible names/actions and keyboard navigation | Not run |
| Storage and recovery | Existing Android file handling and document save paths exist | SAF permissions, atomic/staged saves, autosave, crash recovery and conflict detection | Not run |
| Offline operation | Engine and platform sources are local | Ensure document operations do not silently require network services or downloads | Not run |

## Required parity acceptance

A feature is marked **passed** only after all five questions have evidence:

1. Is its original C++ engine implementation built into the Android native library?
2. Are the required services/filters registered in the Android runtime?
3. Is there a stable LOK/UNO/C ABI path for the needed actions and state?
4. Can a user reach and operate it through the CoreOffice frontend with touch, keyboard, mouse, and accessibility support?
5. Does a regression test pass against LibreOffice Desktop built from the same upstream commit, including document round-trip and data-integrity checks?

Current result: the source-tree audit shows a substantial original engine foundation, but there is no verified CoreOffice frontend feature parity yet.
