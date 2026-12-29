package org.coreoffice

import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.MotionEvent
import android.view.ScaleGestureDetector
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

    // Invalidation polling: the engine bumps a native sequence number
    // from its callback thread; we check it on the UI thread and
    // repaint when it moves. 100 ms bounds the added latency for
    // engine-initiated changes (layout, cursor blink, async edits);
    // input we send ourselves still repaints immediately as before.
    @Volatile private var lastRepaintSeq: Long = -1
    private val pollHandler = Handler(Looper.getMainLooper())
    private val pollInvalidation = object : Runnable {
        override fun run() {
            val d = doc
            if (d >= 0) {
                val seq = CoreOfficeNative.nativeRepaintSeq(d)
                if (seq >= 0 && seq != lastRepaintSeq) {
                    lastRepaintSeq = seq
                    page.requestTile()
                }
            }
            pollHandler.postDelayed(this, POLL_MS)
        }
    }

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
            lastRepaintSeq = CoreOfficeNative.nativeRepaintSeq(doc)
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

    override fun onResume() {
        super.onResume()
        pollHandler.removeCallbacks(pollInvalidation)
        pollHandler.post(pollInvalidation)
    }

    override fun onPause() {
        pollHandler.removeCallbacks(pollInvalidation)
        super.onPause()
    }

    override fun onDestroy() {
        pollHandler.removeCallbacks(pollInvalidation)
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
        // Pinch zoom: 1.0 fits document width to the view. Math mirrors
        // coreoffice-lok tile::viewport (host-tested there): focal point
        // stays fixed, zoom clamps 0.5..4.0, scroll clamps to document.
        private var zoom = 1.0
        private var scaling = false
        private var suppressNextUp = false
        private val scaleDetector = ScaleGestureDetector(context,
            object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
                override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
                    scaling = true
                    suppressNextUp = true
                    return true
                }
                override fun onScale(detector: ScaleGestureDetector): Boolean {
                    val oldTpp = twipsPerPx()
                    zoom = (zoom * detector.scaleFactor).coerceIn(MIN_ZOOM, MAX_ZOOM)
                    val newTpp = twipsPerPx()
                    scrollXTwips = zoomAt(scrollXTwips, detector.focusX, oldTpp, newTpp)
                    scrollYTwips = zoomAt(scrollYTwips, detector.focusY, oldTpp, newTpp)
                    clampScroll()
                    requestTile()
                    return true
                }
                override fun onScaleEnd(detector: ScaleGestureDetector) {
                    scaling = false
                    requestTile()
                }
            })

        private fun zoomAt(scroll: Int, focalPx: Float, oldTpp: Double, newTpp: Double): Int =
            Math.round(scroll + focalPx * oldTpp - focalPx * newTpp).toInt()

        private fun clampScroll() {
            val tpp = twipsPerPx()
            scrollXTwips = scrollXTwips.coerceIn(0,
                max(0L, docWTwips - (width * tpp).toLong()).toInt())
            scrollYTwips = scrollYTwips.coerceIn(0,
                max(0L, docHTwips - (height * tpp).toLong()).toInt())
        }

        init {
            isFocusable = true
            isFocusableInTouchMode = true
        }

        /** Twips per pixel: fit page width to view width, divided by zoom. */
        private fun twipsPerPx(): Double =
            if (width > 0 && docWTwips > 0) docWTwips.toDouble() / width / zoom else 15.0

        // Coalesce repaints: at most one paint in flight; requests
        // that arrive during a paint collapse into one follow-up.
        // Both flags are guarded by paintLock so a request landing
        // exactly as a paint finishes cannot be lost.
        private val paintLock = Any()
        private var paintInFlight = false
        private var tilePending = false

        fun requestTile() {
            if (width <= 0 || height <= 0 || doc < 0) return
            synchronized(paintLock) {
                if (paintInFlight) {
                    tilePending = true
                    return
                }
                paintInFlight = true
            }
            paintTileAsync()
        }

        /** Caller must hold the paintInFlight slot. */
        private fun paintTileAsync() {
            val w = width; val h = height
            val tpp = twipsPerPx()
            worker.execute {
                try {
                    val bytes = CoreOfficeNative.nativePaintTile(
                        doc, w, h, scrollXTwips, scrollYTwips,
                        (w * tpp).toInt(), (h * tpp).toInt()
                    )
                    if (bytes == null) {
                        Log.e(TAG, "paintTile: ${CoreOfficeNative.nativeLastError()}")
                    } else {
                        // LOK paints BGRA; Android ARGB_8888 buffer is
                        // RGBA in memory on little-endian, so swap R/B.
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
                } finally {
                    val again = synchronized(paintLock) {
                        if (tilePending) {
                            tilePending = false
                            true // keep the slot, paint once more
                        } else {
                            paintInFlight = false
                            false
                        }
                    }
                    if (again) paintTileAsync()
                }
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
            scaleDetector.onTouchEvent(event)
            if (scaling) return true
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = event.x; downY = event.y
                    lastTouchX = event.x; lastTouchY = event.y
                }
                MotionEvent.ACTION_MOVE -> {
                    val tpp = twipsPerPx()
                    scrollXTwips -= ((event.x - lastTouchX) * tpp).toInt()
                    scrollYTwips -= ((event.y - lastTouchY) * tpp).toInt()
                    clampScroll()
                    lastTouchX = event.x; lastTouchY = event.y
                }
                MotionEvent.ACTION_UP -> {
                    if (suppressNextUp) { suppressNextUp = false; requestTile(); return true }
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
                            repeat(beforeLength) {
                                CoreOfficeNative.nativePostKeyEvent(doc, 0, 0, KEY_BACKSPACE)
                                CoreOfficeNative.nativePostKeyEvent(doc, 1, 0, KEY_BACKSPACE)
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
        private const val POLL_MS = 100L
        private const val MIN_ZOOM = 0.5
        private const val MAX_ZOOM = 4.0
        // com.sun.star.awt.Key.BACKSPACE, verified at 65046a9:
        // offapi/com/sun/star/awt/Key.idl line 252 (RETURN=1280,
        // DELETE=1286). This is the keyCode postKeyEvent expects.
        private const val KEY_BACKSPACE = 1283
        // Keep min/max imports honest if layout math grows.
        @Suppress("unused") private fun clamp(v: Int, lo: Int, hi: Int) = min(hi, max(lo, v))
    }
}
