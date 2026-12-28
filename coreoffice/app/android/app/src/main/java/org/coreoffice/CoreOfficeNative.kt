package org.coreoffice

/**
 * JNI surface of libcoreoffice_native.so (Rust, coreoffice/app/native).
 * Every call blocks until the dedicated LOK thread answers; call from a
 * background thread, never the UI thread, except post* which are fast
 * but still round-trip through the LOK thread for ordering.
 *
 * Return convention: 0 / handle >= 0 on success, -1 or null on error,
 * with the message in [nativeLastError].
 */
object CoreOfficeNative {
    init {
        // Engine first: the Rust bridge dlopens it for libreofficekit_hook.
        System.loadLibrary("lo-native-code")
        System.loadLibrary("coreoffice_native")
    }

    /** installPath = extracted engine assets dir (contains program/, share/). */
    external fun nativeInit(installPath: String): Int
    external fun nativeOpenDocument(path: String): Long
    external fun nativeDocWidth(doc: Long): Long
    external fun nativeDocHeight(doc: Long): Long

    /** BGRA tile, widthPx*heightPx*4 bytes, top-down. Null on error. */
    external fun nativePaintTile(
        doc: Long, widthPx: Int, heightPx: Int,
        tileXTwips: Int, tileYTwips: Int, tileWTwips: Int, tileHTwips: Int
    ): ByteArray?

    /** LOK key event: kind 0=press 1=release, charCode = unicode char. */
    external fun nativePostKeyEvent(doc: Long, kind: Int, charCode: Int, keyCode: Int): Int

    /** LOK mouse event in twips: kind 0=down 1=up 2=move. */
    external fun nativePostMouseEvent(
        doc: Long, kind: Int, xTwips: Int, yTwips: Int,
        count: Int, buttons: Int, modifier: Int
    ): Int

    external fun nativePostUnoCommand(doc: Long, command: String, args: String?): Int

    /**
     * Engine callback repaint sequence for [doc], -1 if unknown/closed.
     * Bumped by INVALIDATE_TILES / cursor / document-size callbacks.
     * Unlike the other calls this is one atomic read in native code —
     * it does not round-trip the LOK thread — so polling it from the
     * UI thread every ~100 ms is safe and cheap.
     */
    external fun nativeRepaintSeq(doc: Long): Long

    /** Last STATE_CHANGED payload, e.g. ".uno:Bold=true", or null. */
    external fun nativeLastStateChanged(doc: Long): String?
    external fun nativeSaveAs(doc: Long, path: String, format: String?): Int
    external fun nativeCloseDocument(doc: Long): Int
    external fun nativeDestroy()
    external fun nativeLastError(): String
}
