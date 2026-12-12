package dev.mdesk

import android.app.Activity
import android.content.Context
import android.content.pm.ActivityInfo
import android.media.MediaCodec
import android.media.MediaFormat
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.view.InputDevice
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.util.concurrent.CountDownLatch
import kotlinx.coroutines.delay
import org.json.JSONArray
import org.json.JSONObject

private const val HOLD = 500L // ms
private const val BEHIND = 10 // pictures

/** This phone or tablet as one more screen of a computer: full of its picture, and touchable. */
@Composable
fun Extra(device: Device, state: State) {
    val linked = device.rtt != null
    var space by remember { mutableStateOf(IntSize.Zero) } // in pixels
    var options by remember { mutableStateOf(false) }
    var typing by remember { mutableStateOf(false) }
    val settings = LocalContext.current.getSharedPreferences("extra", Context.MODE_PRIVATE)
    var sound by remember { mutableStateOf(settings.getBoolean("sound", false)) }
    val close = { Desk.extending(null) }
    BackHandler { if (typing) typing = false else close() }
    Alone(device)
    DisposableEffect(sound) {
        Speaker.use(sound)
        onDispose { Speaker.use(false) }
    }
    // Again when this phone turns, or the link comes back. And until there is a picture.
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(space, linked, state.refused == null, sound) {
        if (space == IntSize.Zero || !linked || state.refused != null) return@LaunchedEffect
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                Desk.extend(device, space, sound)
                do delay(1500) while (Desk.state.value.picture != null)
            }
        }
    }

    val to by rememberUpdatedState(device)
    val send = remember { { act: JSONObject? -> Desk.act(to, act) } }
    // Nothing of it under the camera.
    Box(Modifier.fillMaxSize().background(Color.Black).windowInsetsPadding(WindowInsets.displayCutout).onSizeChanged { space = it }, Alignment.Center) {
        val picture = state.picture ?: space
        if (picture != IntSize.Zero) {
            Glass(device, picture, send, Modifier.aspectRatio(picture.width.toFloat() / picture.height, space.height * picture.width < space.width * picture.height))
        }
        Column(Modifier.widthIn(max = 420.dp).padding(24.dp), Arrangement.spacedBy(12.dp)) {
            when {
                state.refused != null -> {
                    Note(state.refused)
                    Button("Try again", Modifier.fillMaxWidth(), primary = true) { Desk.refused(null) }
                    Button("Done", Modifier.fillMaxWidth(), onClick = close)
                }
                !linked -> Note("${device.name} is not connected. The screen comes back with the link.")
                state.picture == null -> Note("Getting a screen from ${device.name}…")
                device.fingerprint in state.blocked ->
                    Note("${device.name} has to allow touches first. On it, open mDesk, click this device, then Open System Settings.")
            }
        }
        // In the corner where a computer has the least to show.
        Column(Modifier.align(Alignment.BottomEnd).imePadding().padding(8.dp), Arrangement.spacedBy(8.dp), Alignment.End) {
            if (options) {
                Button("Keyboard") { typing = true; options = false }
                Button(if (sound) "Play sound on ${device.name}" else "Play sound here") {
                    sound = !sound
                    settings.edit().putBoolean("sound", sound).apply()
                    options = false
                }
                Button("Stop being a screen", onClick = close)
            }
            if (typing) {
                val focus = remember { FocusRequester() }
                LaunchedEffect(Unit) { focus.requestFocus() }
                Row(Modifier.widthIn(max = 560.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                    val key = { code: Int -> send(act("keys", JSONArray().put(code))) }
                    Box(Modifier.weight(1f)) {
                        Typing({}, { key(ENTER) }, { key(BACKSPACE) }, Modifier.focusRequester(focus)) { send(act("text", it)); true }
                    }
                    Button("Done") { typing = false }
                }
            } else {
                Image(
                    painterResource(R.drawable.logo),
                    "Screen options",
                    Modifier.alpha(0.6f).clip(Shape).press { options = !options }.padding(8.dp).size(32.dp),
                )
            }
        }
    }
}

/** Only this on the screen, which stays on and turns the way it is held. */
@Composable
private fun Alone(device: Device) {
    val activity = LocalActivity.current ?: return
    val owner = LocalLifecycleOwner.current
    DisposableEffect(device.fingerprint) {
        val bars = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        bars.hide(WindowInsetsCompat.Type.systemBars())
        activity.window.decorView.keepScreenOn = true
        val saving = Desk.saving()
        quick(activity, !saving)
        // Otherwise Wi-Fi dozes between two pictures, and the next one waits for it.
        val wifi = activity.getSystemService(WifiManager::class.java).createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "mDesk")
        if (!saving) wifi.acquire()
        activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR
        // Nobody sees it any more, so the computer gets its windows back.
        val left = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_STOP) Desk.stopExtra(device) }
        owner.lifecycle.addObserver(left)
        onDispose {
            owner.lifecycle.removeObserver(left)
            Desk.stopExtra(device)
            activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            activity.window.decorView.keepScreenOn = false
            quick(activity, false)
            if (!saving) wifi.release()
            bars.show(WindowInsetsCompat.Type.systemBars())
        }
    }
}

/** The screen draws as often as it can, and fingers are heard as they move instead of once per drawing. */
private fun quick(activity: Activity, on: Boolean) {
    val display = activity.window.decorView.display ?: return
    val now = display.mode
    val best = display.supportedModes.filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }.maxBy { it.refreshRate }
    activity.window.attributes = activity.window.attributes.apply { preferredDisplayModeId = if (on) best.modeId else 0 }
    if (Build.VERSION.SDK_INT >= 30) {
        activity.window.decorView.requestUnbufferedDispatch(if (on) InputDevice.SOURCE_TOUCHSCREEN else InputDevice.SOURCE_CLASS_NONE)
    }
}

/** The picture, and fingers on it. */
@Composable
private fun Glass(device: Device, picture: IntSize, send: (JSONObject?) -> Unit, modifier: Modifier) {
    var dragging by remember { mutableStateOf(false) }
    // The computer lets go of a button when it hears nothing for 3 seconds.
    LaunchedEffect(dragging) {
        while (dragging) {
            delay(1000)
            send(null)
        }
    }
    val now by rememberUpdatedState(picture)
    AndroidView(
        { context ->
            SurfaceView(context).apply {
                holder.addCallback(object : SurfaceHolder.Callback {
                    override fun surfaceCreated(holder: SurfaceHolder) = Player.use(holder.surface)
                    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit
                    override fun surfaceDestroyed(holder: SurfaceHolder) = Player.use(null)
                })
            }
        },
        // A drag from the edge is for the computer, not Back.
        modifier.systemGestureExclusion().semantics { contentDescription = "Screen of ${device.name}" }
            .pointerInput(Unit) { touches({ now }, { dragging = it }, send) },
    )
}

private enum class Doing { Waiting, Dragging, Scrolling, Done }

/** One finger clicks and drags where it is, two scroll. Holding still, or a tap with two, is a right click. */
private suspend fun PointerInputScope.touches(picture: () -> IntSize, dragging: (Boolean) -> Unit, send: (JSONObject) -> Unit) = awaitEachGesture {
    val first = awaitFirstDown()
    val slop = SLOP.dp.toPx()
    var doing = Doing.Waiting
    var far = 0f
    var left = Offset.Zero // scrolled less than a point
    fun go(to: Offset) {
        val (x, y) = (to.x / size.width).coerceIn(0f, 1f) to (to.y / size.height).coerceIn(0f, 1f)
        send(act("at", JSONArray().put(x.toDouble()).put(y.toDouble())))
    }
    fun click(button: String) {
        go(first.position)
        send(act("down", button))
        send(act("up", button))
    }
    go(first.position)
    try {
        while (true) {
            val event = if (doing != Doing.Waiting) awaitPointerEvent() else {
                withTimeoutOrNull(maxOf(1, first.uptimeMillis + HOLD - SystemClock.uptimeMillis())) { awaitPointerEvent() }
            }
            if (event == null) {
                click("Right")
                doing = Doing.Done
                continue
            }
            val down = event.changes.count { it.pressed }
            if (doing == Doing.Waiting && down > 1) doing = if (down == 2) Doing.Scrolling else Doing.Done
            val finger = event.changes.find { it.id == first.id }
            if (doing == Doing.Waiting && finger != null && (finger.position - first.position).getDistance() > slop) {
                doing = Doing.Dragging
                go(first.position) // what is under the finger moves, not what it has come to since
                send(act("down", "Left"))
                dragging(true)
            }
            if (doing == Doing.Dragging && finger != null) {
                go(finger.position)
                if (!finger.pressed) break
            }
            if (doing == Doing.Scrolling) {
                val moved = event.changes.filter { it.pressed && it.previousPressed }
                if (moved.isNotEmpty()) left += moved.fold(Offset.Zero) { sum, f -> sum + f.positionChange() } / moved.size.toFloat()
                far = maxOf(far, left.getDistance())
                // The computer draws two pixels for each of its points.
                val scale = picture().width / 2f / size.width
                val (x, y) = (left.x * scale).toInt() to (left.y * scale).toInt()
                if (far >= slop && (x != 0 || y != 0)) {
                    left -= Offset(x / scale, y / scale)
                    send(act("scroll", JSONArray().put(x).put(y)))
                }
            }
            event.changes.forEach { it.consume() }
            if (down == 0) {
                if (doing == Doing.Waiting) click("Left")
                if (doing == Doing.Scrolling && far < slop) click("Right")
                break
            }
        }
    } finally {
        if (doing == Doing.Dragging) {
            send(act("up", "Left"))
            dragging(false)
        }
    }
}

/** Puts the pictures of the extra screen on the surface that is there. All of it happens on one thread. */
object Player {
    private class Picture(val data: ByteArray, val key: Boolean)

    private val handler = Handler(HandlerThread("player").apply { start() }.looper)
    private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var size = IntSize.Zero
    private val free = ArrayDeque<Int>() // buffers of the decoder
    private val waiting = ArrayDeque<Picture>()

    /** Returns once nothing is drawn on the one before any more. */
    fun use(surface: Surface?) {
        val done = CountDownLatch(1)
        handler.post {
            stop()
            this.surface = surface
            done.countDown()
        }
        done.await()
    }

    /** H.264 with start codes. Null when the screen is gone. */
    fun show(data: ByteArray?, width: Int, height: Int, key: Boolean) {
        handler.post {
            if (data == null) return@post stop()
            val new = IntSize(width, height)
            if (key && (codec == null || new != size)) start(new)
            if (codec == null) return@post // the next key picture starts it
            if (key) waiting.clear()
            waiting += Picture(data, key)
            if (waiting.size > BEHIND) return@post stop()
            feed()
            if (key) Desk.picture(new)
        }
    }

    private fun start(new: IntSize) {
        stop()
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, new.width, new.height)
        format.setInteger(MediaFormat.KEY_PRIORITY, 0) // as it comes
        format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, new.width * new.height)
        if (Build.VERSION.SDK_INT >= 30) format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        val decoder = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        try {
            decoder.setCallback(callback, handler)
            decoder.configure(format, surface ?: return decoder.release(), null, 0)
            decoder.start()
        } catch (_: Exception) {
            decoder.release()
            return Desk.refused("This device can't show a screen of ${new.width} × ${new.height}.")
        }
        codec = decoder
        size = new
    }

    /** Without a picture, the app asks for a key picture. */
    private fun stop() {
        codec?.release()
        codec = null
        free.clear()
        waiting.clear()
        Desk.picture(null)
    }

    private fun feed() {
        val codec = codec ?: return
        try {
            while (free.isNotEmpty() && waiting.isNotEmpty()) {
                val (index, picture) = free.removeFirst() to waiting.removeFirst()
                codec.getInputBuffer(index)!!.put(picture.data)
                val flags = if (picture.key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                codec.queueInputBuffer(index, 0, picture.data.size, System.nanoTime() / 1000, flags)
            }
        } catch (_: RuntimeException) {
            stop()
        }
    }

    private val callback = object : MediaCodec.Callback() {
        override fun onInputBufferAvailable(from: MediaCodec, index: Int) {
            if (from !== codec) return
            free += index
            feed()
        }

        override fun onOutputBufferAvailable(from: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            // At once. With a time on it, only the newest of several is shown.
            if (from === codec) runCatching { from.releaseOutputBuffer(index, System.nanoTime()) }.onFailure { stop() }
        }

        override fun onOutputFormatChanged(from: MediaCodec, format: MediaFormat) = Unit

        override fun onError(from: MediaCodec, e: MediaCodec.CodecException) {
            if (from === codec) stop()
        }
    }
}
