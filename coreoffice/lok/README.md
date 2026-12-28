# CoreOffice M2 — langkah pertama: crate `coreoffice-lok`

Disiapkan 2026-12-28 pagi, belum di-commit/push ke repo mana pun.

## Isi
- `lok/Cargo.toml`, `lok/src/lib.rs`, `lok/src/tile.rs` — siap commit ke
  `coreoffice/lok/` di branch baru (mis. `coreoffice/m2-lok`).

## Apa yang sudah terbukti (host, bukan device)
- Layout FFI diambil dari `include/LibreOfficeKit/LibreOfficeKit.h` di
  commit `65046a9e87ae` (dibaca ulang 2026-12-28), hanya prefix struct
  sampai member terakhir yang dipanggil; setiap panggilan dicek
  `offsetof(member) < nSize`, persis makro `LIBREOFFICEKIT_HAS_MEMBER`.
- Urutan member Rust dicocokkan dengan urutan di header (script parse):
  office `destroy…getVersionInfo`, dokumen `destroy…postUnoCommand`.
- `cargo test` (rustc 1.101.0): **8 passed, 0 failed**. Termasuk vertical
  slice melawan fake engine (load → initializeForRendering → size →
  paintTile BGRA → mouse/key → `.uno:Bold` → saveAs → destroy dokumen →
  destroy office), load gagal membawa teks `getError`, `nSize` kecil
  menolak `postUnoCommand` tapi member awal tetap jalan, geometri tile
  buruk ditolak sebelum panggilan, dan tile grid/invalidation.
- Clippy tidak terpasang di toolchain VM ini, jadi belum dijalankan.

## Yang belum terbukti
- Belum cross-compile ke `aarch64-linux-android` (butuh NDK di Actions),
  belum menyentuh `liblo-native-code.so` asli, belum ada Activity/JNI,
  belum ada callback (`registerCallback` masih slot opaque — signature
  callback harus diverifikasi dari `LibreOfficeKitTypes.h` sebelum dipakai).

## Langkah berikutnya setelah commit
1. Workflow Actions kecil: cross-compile crate ini + `cargo test` host,
   pakai pola `rust-android-spike.yml` yang sudah hijau (NDK r27d terpin).
   File workflow tetap harus ditambahkan user (403 permission workflows).
2. JNI/glue Kotlin minimal: `lok_init` di thread khusus, buka ODT bawaan,
   paint satu tile ke Surface, lalu edit + saveAs + reopen-verify (M2 §9).
