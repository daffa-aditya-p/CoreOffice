package org.coreoffice

import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Bundle
import android.util.Log
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import java.io.File
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min

/**
 * CoreOffice M2 vertical slice: one Activity, tile-rendered document,
 * tap = cursor, soft keyboard = postKeyEvent, Bold + Save buttons.
 * Deliberately no ribbon/sidebar yet; this proves the engine path.
 */
class MainActivity : Activity() {

    private val worker = Executors.newSingleThreadExecutor()
    @Volatile private var doc: Long = -1
    @Volatile private var docWTwips: Long = 0
    @Volatile private var docHTwips: Long = 0

    private lateinit var status: TextView
    private lateinit var page: PageView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        status = TextView(this).apply { text = "CoreOffice: starting engine…" }
        page = PageView(this)
        val bold = Button(this).apply {
            text = "Bold"
            setOnClickListener {
                worker.execute {
                    if (doc >= 0) CoreOfficeNative.nativePostUnoCommand(doc, ".uno:Bold", null)
                    page.requestTile()
                }
            }
        }
        val save = Button(this).apply {
            text = "Save"
            setOnClickListener {
                worker.execute {
                    if (doc >= 0) {
                        val out = File(filesDir, "coreoffice-saved.odt")
                        val rc = CoreOfficeNative.nativeSaveAs(doc, out.absolutePath, "odt")
                        runOnUiThread {
                            status.text = if (rc == 0) "Saved ${out.absolutePath}"
                            else "Save failed: ${CoreOfficeNative.nativeLastError()}"
                        }
                    }
                }
            }
        }
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(bold); addView(save); addView(status)
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(bar)
            addView(page, LinearLayout.LayoutParams(-1, 0, 1f))
        })

        worker.execute { initEngineAndOpenSample() }
    }

    private fun initEngineAndOpenSample() {
        try {
            val install = extractAssets("engine", File(filesDir, "engine"))
            check(CoreOfficeNative.nativeInit(install.absolutePath) == 0) {
                CoreOfficeNative.nativeLastError()
            }
            val sample = File(filesDir, "sample.odt")
            assets.open("sample.odt").use { input ->
                sample.outputStream().use { input.copyTo(it) }
            }
            doc = CoreOfficeNative.nativeOpenDocument(sample.absolutePath)
            check(doc >= 0) { CoreOfficeNative.nativeLastError() }
            docWTwips = CoreOfficeNative.nativeDocWidth(doc)
            docHTwips = CoreOfficeNative.nativeDocHeight(doc)
            Log.i(TAG, "opened doc=$doc size=${docWTwips}x$docHTwips twips")
            runOnUiThread {
                status.text = "sample.odt ${docWTwips}x$docHTwips twips — tap to edit"
                page.requestTile()
            }
        } catch (e: Exception) {
            Log.e(TAG, "init failed", e)
            runOnUiThread { status.text = "Engine failed: ${e.message}" }
        }
    }

    /** Copy an assets subtree to filesDir once (engine install dir). */
    private fun extractAssets(assetDir: String, dest: File): File {
        if (File(dest, ".extracted").exists()) return dest
        dest.mkdirs()
        val children = assets.list(assetDir) ?: emptyArray()
        if (children.isEmpty()) {
            assets.open(assetDir).use { input ->
                dest.outputStream().use { input.copyTo(it) }
            }
        } else {
            for (child in children) extractAssets("$assetDir/$child", File(dest, child))
        }
        File(dest, ".extracted").writeText("ok")
        return dest
    }

    override fun onDestroy() {
        worker.execute {
            if (doc >= 0) CoreOfficeNative.nativeCloseDocument(doc)
            doc = -1
            // Engine stays initialized across Activity recreation;
            // nativeDestroy is for process teardown only.
        }
        super.onDestroy()
    }

    inner class PageView(context: Context) : View(context) {
        @Volatile private var bitmap: Bitmap? = null
        private var scrollXTwips = 0
        private var scrollYTwips = 0
        private var lastTouchX = 0f
        private var lastTouchY = 0f
        private var downX = 0f
        private var downY = 0f

        init {
            isFocusable = true
            isFocusableInTouchMode = true
        }

        /** Twips per pixel at current zoom: fit page width to view width. */
        private fun twipsPerPx(): Double =
            if (width > 0 && docWTwips > 0) docWTwips.toDouble() / width else 15.0

        fun requestTile() {
            val w = width; val h = height
            if (w <= 0 || h <= 0 || doc < 0) return
            val tpp = twipsPerPx()
            worker.execute {
                val bytes = CoreOfficeNative.nativePaintTile(
                    doc, w, h, scrollXTwips, scrollYTwips,
                    (w * tpp).toInt(), (h * tpp).toInt()
                ) ?: run {
                    Log.e(TAG, "paintTile: ${CoreOfficeNative.nativeLastError()}")
                    return@execute
                }
                // LOK paints BGRA; Android ARGB_8888 buffer is RGBA in
                // memory on little-endian, so swap R and B per pixel.
                val rgba = ByteArray(bytes.size)
                var i = 0
                while (i < bytes.size) {
                    rgba[i] = bytes[i + 2]; rgba[i + 1] = bytes[i + 1]
                    rgba[i + 2] = bytes[i]; rgba[i + 3] = bytes[i + 3]
                    i += 4
                }
                val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                bmp.copyPixelsFromBuffer(ByteBuffer.wrap(rgba))
                bitmap = bmp
                postInvalidate()
            }
        }

        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            super.onSizeChanged(w, h, oldw, oldh)
            requestTile()
        }

        override fun onDraw(canvas: Canvas) {
            canvas.drawColor(0xFF808080.toInt())
            bitmap?.let { canvas.drawBitmap(it, 0f, 0f, null) }
        }

        override fun onTouchEvent(event: MotionEvent): Boolean {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = event.x; downY = event.y
                    lastTouchX = event.x; lastTouchY = event.y
                }
                MotionEvent.ACTION_MOVE -> {
                    val tpp = twipsPerPx()
                    scrollXTwips = max(0, scrollXTwips - ((event.x - lastTouchX) * tpp).toInt())
                    scrollYTwips = max(0, scrollYTwips - ((event.y - lastTouchY) * tpp).toInt())
                    lastTouchX = event.x; lastTouchY = event.y
                }
                MotionEvent.ACTION_UP -> {
                    val moved = kotlin.math.abs(event.x - downX) + kotlin.math.abs(event.y - downY)
                    if (moved < 24f) {
                        // Tap: place cursor, show soft keyboard.
                        val tpp = twipsPerPx()
                        val xTw = scrollXTwips + (event.x * tpp).toInt()
                        val yTw = scrollYTwips + (event.y * tpp).toInt()
                        worker.execute {
                            if (doc >= 0) {
                                CoreOfficeNative.nativePostMouseEvent(doc, 0, xTw, yTw, 1, 1, 0)
                                CoreOfficeNative.nativePostMouseEvent(doc, 1, xTw, yTw, 1, 0, 0)
                            }
                        }
                        requestFocus()
                        (getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager)
                            .showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
                    }
                    requestTile()
                }
            }
            return true
        }

        override fun onCheckIsTextEditor(): Boolean = true

        override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
            outAttrs.inputType = EditorInfo.TYPE_CLASS_TEXT
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
            return object : BaseInputConnection(this, false) {
                override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                    val s = text?.toString() ?: return true
                    worker.execute {
                        if (doc >= 0) {
                            for (ch in s) {
                                CoreOfficeNative.nativePostKeyEvent(doc, 0, ch.code, 0)
                                CoreOfficeNative.nativePostKeyEvent(doc, 1, ch.code, 0)
                            }
                        }
                        page.requestTile()
                    }
                    return true
                }

                override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                    worker.execute {
                        if (doc >= 0) {
                            // LOK key code for Backspace in LibreOfficeKitEnums.
                            repeat(beforeLength) {
                                CoreOfficeNative.nativePostKeyEvent(doc, 0, 0, 1283)
                                CoreOfficeNative.nativePostKeyEvent(doc, 1, 0, 1283)
                            }
                        }
                        page.requestTile()
                    }
                    return true
                }
            }
        }
    }

    companion object {
        private const val TAG = "CoreOffice"
        // Keep min/max imports honest if layout math grows.
        @Suppress("unused") private fun clamp(v: Int, lo: Int, hi: Int) = min(hi, max(lo, v))
    }
}
