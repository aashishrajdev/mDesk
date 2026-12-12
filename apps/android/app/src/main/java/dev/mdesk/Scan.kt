package dev.mdesk

import android.Manifest.permission.CAMERA
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Surface
import android.view.TextureView
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.launch

/** Pairs with the computer whose code the camera sees. Success opens it, so this needs no answer. */
@Composable
fun Scan() {
    val c = LocalColors.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var allowed by remember { mutableStateOf(context.checkSelfPermission(CAMERA) == PackageManager.PERMISSION_GRANTED) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed = it }
    LaunchedEffect(Unit) { if (!allowed) ask.launch(CAMERA) }

    Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(16.dp)) {
        if (allowed) {
            Box(Modifier.widthIn(max = 420.dp).fillMaxWidth().aspectRatio(1f).clip(Shape).border(1.dp, c.line, Shape)) {
                AndroidView(
                    factory = { ctx ->
                        Finder(ctx, onError = { error = it }) { text ->
                            if (busy) return@Finder
                            val (addr, code) = pairingCode(text) ?: return@Finder run { error = "That is not a code from mDesk." }
                            busy = true
                            error = null
                            scope.launch {
                                runCatching { Desk.pair(addr, code) }.onFailure { e -> error = "${e.message?.replaceFirstChar(Char::uppercase)}. Show a new code, then scan again." }
                                busy = false
                            }
                        }
                    },
                    modifier = Modifier.fillMaxSize().semantics { contentDescription = "Camera" },
                    onRelease = Finder::close,
                )
            }
            Readout(if (busy) "Pairing…" else "Point the camera at the code")
        } else {
            Note("mDesk needs the camera to scan the code. You can also type the code below.")
            Button("Allow the camera", Modifier.fillMaxWidth(), primary = true) { ask.launch(CAMERA) }
        }
        error?.let { Note(it) }
        Label("On your Mac or PC, open mDesk and click Pair a device. The code shows up there.", color = c.muted, size = 15.sp)
    }
}

/** Address and code from "https://192.168.1.20:47123/#482915". */
fun pairingCode(text: String): Pair<String, String>? {
    val url = Uri.parse(text)
    val code = url.fragment?.takeIf { it.length == 6 && it.all(Char::isDigit) } ?: return null
    val host = url.host?.takeIf { url.scheme == "https" && it.isNotEmpty() } ?: return null
    return (if (url.port > 0) "$host:${url.port}" else host) to code
}

/** The camera's picture, which is also searched for a QR code. */
@SuppressLint("ViewConstructor") // only made in Scan
private class Finder(context: Context, private val onError: (String) -> Unit, private val onFound: (String) -> Unit) :
    TextureView(context), TextureView.SurfaceTextureListener {
    private val worker = HandlerThread("camera").apply { start() }
    private val handler = Handler(worker.looper)
    private val manager = context.getSystemService(CameraManager::class.java)
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    private var size = Size(1280, 720)
    private var closed = false
    private var last = 0L

    init {
        surfaceTextureListener = this
    }

    @SuppressLint("MissingPermission") // Scan asks before it makes this
    override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
        try {
            val back = { id: String -> manager.getCameraCharacteristics(id)[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK }
            val ids = manager.cameraIdList
            val id = ids.firstOrNull(back) ?: ids.firstOrNull() ?: return onError("This device has no camera.")
            val sizes = manager.getCameraCharacteristics(id)[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]!!.getOutputSizes(ImageFormat.YUV_420_888)
            // Enough to read the code, and quick to search.
            size = sizes.filter { it.width <= 1280 }.maxByOrNull { it.width * it.height } ?: sizes.last()
            texture.setDefaultBufferSize(size.width, size.height)
            turn(width, height)
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    if (closed) return device.close()
                    camera = device
                    runCatching { watch(device, Surface(texture)) }.onFailure { fail() }
                }

                override fun onDisconnected(device: CameraDevice) = device.close()

                override fun onError(device: CameraDevice, error: Int) {
                    device.close()
                    fail()
                }
            }, handler)
        } catch (e: Exception) {
            fail()
        }
    }

    private fun fail() = post { onError("The camera can't be used right now. Another app may have it.") }

    @Suppress("DEPRECATION") // the replacement only adds an executor
    private fun watch(device: CameraDevice, screen: Surface) {
        val reader = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
        this.reader = reader
        reader.setOnImageAvailableListener({ search(it) }, handler)
        val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            addTarget(screen)
            addTarget(reader.surface)
            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }
        device.createCaptureSession(listOf(screen, reader.surface), object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                val _ = runCatching { session.setRepeatingRequest(request.build(), null, handler) }
            }

            override fun onConfigureFailed(session: CameraCaptureSession) = run { fail(); Unit }
        }, handler)
    }

    private fun search(reader: ImageReader) {
        val image = reader.acquireLatestImage() ?: return
        val now = System.currentTimeMillis()
        val text = image.use {
            if (now - last < 150) return
            last = now
            val luma = it.planes[0]
            val bytes = ByteArray(luma.buffer.remaining()).also(luma.buffer::get)
            Core.qr(bytes, luma.rowStride, it.width, it.height)
        }
        if (text != null) post { if (!closed) onFound(text) }
    }

    /** The system turns the picture for an upright phone and stretches it to this view. Undo both for other ways to hold it. */
    private fun turn(width: Int, height: Int) {
        val rotation = display?.rotation ?: Surface.ROTATION_0
        val view = RectF(0f, 0f, width.toFloat(), height.toFloat())
        val matrix = Matrix()
        if (rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270) {
            val buffer = RectF(0f, 0f, size.height.toFloat(), size.width.toFloat())
            buffer.offset(view.centerX() - buffer.centerX(), view.centerY() - buffer.centerY())
            matrix.setRectToRect(view, buffer, Matrix.ScaleToFit.FILL)
            val scale = maxOf(height.toFloat() / size.height, width.toFloat() / size.width)
            matrix.postScale(scale, scale, view.centerX(), view.centerY())
            matrix.postRotate(90f * (rotation - 2), view.centerX(), view.centerY())
        } else {
            // Upright, the picture is as wide as the buffer is high.
            val (w, h) = size.height.toFloat() to size.width.toFloat()
            val scale = maxOf(width / w, height / h)
            matrix.setScale(w * scale / width, h * scale / height, view.centerX(), view.centerY())
            if (rotation == Surface.ROTATION_180) matrix.postRotate(180f, view.centerX(), view.centerY())
        }
        setTransform(matrix)
    }

    override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) = turn(width, height)

    override fun onSurfaceTextureDestroyed(texture: SurfaceTexture) = true

    override fun onSurfaceTextureUpdated(texture: SurfaceTexture) = Unit

    fun close() {
        closed = true
        handler.post {
            camera?.close()
            reader?.close()
            worker.quitSafely()
        }
    }
}
