package dev.mdesk

import android.Manifest.permission.RECORD_AUDIO
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.AudioManager
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.PowerManager
import android.view.Display
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import kotlin.math.abs
import kotlinx.coroutines.launch

private const val BITS = 8_000_000 // a second, at full quality

/** Shows the system's question whether the screen may be shared. Android wants that every time. Once, it also asks
    for what other apps play. */
class ScreenActivity : ComponentActivity() {
    private val askSound = registerForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (!allowed) Desk.say("To hear this phone on the computer, allow mDesk the microphone in Android's settings. It only listens to other apps.")
        val sharing = ScreenService.instance ?: return@registerForActivityResult askScreen()
        if (allowed) sharing.sound(true)
        finish()
    }

    private val ask = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { answer ->
        val data = answer.data
        if (answer.resultCode == Activity.RESULT_OK && data != null) {
            startForegroundService(
                Intent(this, ScreenService::class.java).putExtra("data", data).putExtra("to", intent.getStringExtra("to"))
                    .putExtra("sound", intent.getBooleanExtra("sound", false)),
            )
        }
        finish()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState != null) return
        if (intent.getBooleanExtra("sound", false) && !Listener.allowed(this)) askSound.launch(RECORD_AUDIO) else askScreen()
    }

    private fun askScreen() {
        val manager = getSystemService(MediaProjectionManager::class.java)
        ask.launch(
            if (Build.VERSION.SDK_INT < 34) manager.createScreenCaptureIntent()
            else manager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay()),
        )
    }
}

/** Sends this screen to a computer as H.264, until either side stops it. */
class ScreenService : Service() {
    private val worker = HandlerThread("screen").apply { start() }
    private val handler = Handler(worker.looper)
    private var projection: MediaProjection? = null
    private var display: VirtualDisplay? = null
    private var codec: MediaCodec? = null
    private var listener: Listener? = null
    private var to = ""
    private var size = Point()

    /** Once the screen goes off, Android locks the phone and stops the sharing. */
    @Suppress("DEPRECATION") // the replacement needs a window, and there is none here
    private val awake by lazy {
        getSystemService(PowerManager::class.java).newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "mDesk:screen").apply { setReferenceCounted(false) }
    }

    @Suppress("DEPRECATION") // the replacement needs Android 13
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val data = intent?.getParcelableExtra<Intent>("data")
        val to = intent?.getStringExtra("to")
        // First of all: Android stops an app that takes too long to say that it is in the foreground.
        front()
        if (data == null || to == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        release()
        val projection = getSystemService(MediaProjectionManager::class.java).getMediaProjection(Activity.RESULT_OK, data) ?: return START_NOT_STICKY
        this.projection = projection
        projection.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                // Not when a newer one took its place.
                if (this@ScreenService.projection === projection) stopSelf()
            }
        }, handler)
        instance = this
        this.to = to
        val sound = intent.getBooleanExtra("sound", false)
        Desk.scope.launch {
            try {
                Core.ask("shareScreen", "fingerprint" to to)
                Desk.showing(to)
                awake.acquire()
                handler.post(::start)
                sound(sound)
            } catch (e: RuntimeException) {
                Desk.say("The screen was not shared: ${e.message}")
                stopSelf()
            }
        }
        return START_NOT_STICKY
    }

    private fun front() {
        val screen = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
        if (Build.VERSION.SDK_INT >= 30 && Listener.allowed(this)) {
            try {
                return startForeground(2, notification(), screen or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
            } catch (_: RuntimeException) {
                // Only while the app is in front.
            }
        }
        startForeground(2, notification(), screen)
    }

    /** Whether the computer plays what this phone plays. */
    fun sound(on: Boolean) {
        Desk.scope.launch {
            val ready = runCatching { Core.ask("shareSound", "fingerprint" to to, "sound" to on) }.isSuccess
            if (on) front()
            handler.post {
                val projection = projection?.takeIf { on && ready && Listener.allowed(this@ScreenService) }
                if (projection != null && listener != null) return@post
                listener?.stop()
                listener = try {
                    projection?.let { Listener(it, getSystemService(AudioManager::class.java)) }
                } catch (e: RuntimeException) {
                    Desk.say("This phone's sound can't be shared: ${e.message}")
                    null
                }
            }
        }
    }

    private fun notification(): Notification {
        val channel = NotificationChannel("screen", "Screen sharing", NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val stop = PendingIntent.getService(this, 1, Intent(this, LinkService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, "screen")
            .setSmallIcon(R.drawable.ic_link)
            .setContentTitle("Your computer sees this screen")
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .build()
    }

    /** The screen's size, at most 1920 along the long side. Encoders want multiples of 16. */
    @Suppress("DEPRECATION") // the replacement needs Android 11
    private fun measure(): Point {
        val real = Point()
        getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealSize(real)
        val scale = minOf(1.0, 1920.0 / maxOf(real.x, real.y))
        return Point((real.x * scale / 16).toInt() * 16, (real.y * scale / 16).toInt() * 16)
    }

    private fun start() {
        val projection = projection ?: return
        try {
            size = measure()
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, size.x, size.y).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
                setInteger(MediaFormat.KEY_BIT_RATE, BITS)
                setInteger(MediaFormat.KEY_FRAME_RATE, 60)
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 10)
                setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0) // they would have to wait for later ones
                setInteger(MediaFormat.KEY_PRIORITY, 0)
                // A still screen makes no new pictures. Without these, the last ones would stay blurred.
                setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 200_000)
            }
            val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            this.codec = codec
            codec.setCallback(Output(size), handler)
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            val surface = codec.createInputSurface()
            val old = display
            if (old == null) {
                display = projection.createVirtualDisplay(
                    "mDesk", size.x, size.y, resources.displayMetrics.densityDpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, handler,
                )
            } else {
                old.resize(size.x, size.y, resources.displayMetrics.densityDpi)
                old.surface = surface
            }
            codec.start()
        } catch (e: Exception) {
            Desk.say("The screen can't be shared: ${e.message}")
            stopSelf()
        }
    }

    private inner class Output(private val size: Point) : MediaCodec.Callback() {
        /** How to decode: every key picture starts with it, so a computer can join at any of them. */
        private var head = ByteArray(0)
        private var quality = 100 // percent

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            val bytes = try {
                val buffer = codec.getOutputBuffer(index) ?: return
                buffer.position(info.offset).limit(info.offset + info.size)
                ByteArray(info.size).also(buffer::get).also { codec.releaseOutputBuffer(index, false) }
            } catch (_: IllegalStateException) {
                return // the sharing ended while this picture was waiting
            }
            if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
                head = bytes
                return
            }
            if (bytes.isEmpty()) return
            val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
            when (val now = Core.picture(if (key) head + bytes else bytes, size.x, size.y, key, info.presentationTimeUs)) {
                0 -> refresh()
                -1 -> stopSelf()
                // A worse picture in time is better than a good one that is late.
                else -> if (abs(now - quality) >= 5) {
                    quality = now
                    set(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, BITS / 100 * now)
                }
            }
        }

        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) = Unit

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) = Unit

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) = stopSelf()
    }

    /** Asks the encoder for a picture that can be decoded without the ones before it. */
    fun refresh() = set(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)

    private fun set(what: String, value: Int) {
        val _ = runCatching { codec?.setParameters(Bundle().apply { putInt(what, value) }) }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        handler.post {
            if (display != null && measure() != size) {
                display?.surface = null
                codec?.release()
                start()
            }
        }
    }

    private fun release() {
        listener?.stop()
        listener = null
        display?.release()
        codec?.release()
        val old = projection
        display = null
        codec = null
        projection = null
        old?.stop()
    }

    override fun onDestroy() {
        instance = null
        awake.release()
        TouchService.instance?.dim(false)
        Desk.showing(null)
        Desk.scope.launch { val _ = runCatching { Core.ask("stopScreen"); Core.ask("shareSound") } }
        handler.post {
            release()
            worker.quitSafely()
        }
    }

    override fun onBind(intent: Intent?) = null

    companion object {
        const val STOP = "dev.mdesk.STOP_SCREEN"
        var instance: ScreenService? = null
            private set

        fun stop(context: Context) {
            context.stopService(Intent(context, ScreenService::class.java))
        }

        /** Asks here when the app is open. Otherwise Android only allows a notification. */
        fun ask(context: Context, to: Device, sound: Boolean = false) {
            val intent = Intent(context, ScreenActivity::class.java).putExtra("to", to.fingerprint).putExtra("sound", sound)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            val touch = TouchService.instance
            if (Desk.visible || touch != null) return (touch ?: context).startActivity(intent)
            val manager = context.getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(NotificationChannel("ask", "Questions from your computer", NotificationManager.IMPORTANCE_HIGH))
            val open = PendingIntent.getActivity(context, 2, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            manager.notify(
                3,
                Notification.Builder(context, "ask")
                    .setSmallIcon(R.drawable.ic_link)
                    .setContentTitle("${to.name} wants to show this screen")
                    .setContentText("Tap to decide.")
                    .setContentIntent(open)
                    .setAutoCancel(true)
                    .setTimeoutAfter(60_000)
                    .build(),
            )
        }
    }
}
