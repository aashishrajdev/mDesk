package dev.mdesk

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityService.GestureResultCallback
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.Point
import android.graphics.PointF
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.KeyEvent
import android.view.KeyEvent.*
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.widget.FrameLayout
import android.widget.ImageView
import kotlin.math.roundToInt
import kotlin.math.sign
import org.json.JSONObject

/** A computer's mouse and keyboard on this phone: its pointer, a finger where it clicks, and its keys. */
class Mouse(private val service: TouchService) {
    private val windows = service.getSystemService(WindowManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private val density get() = service.resources.displayMetrics.density
    private val finger = Finger()

    /** The pointer, while it is here. The frame around it covers the screen, so that moving it costs little. */
    private var arrow: ImageView? = null
    private var at = Point()
    private var pressed = false

    @Suppress("DEPRECATION") // the replacement is for activities, and there is none here
    private val awake = service.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP, "mDesk:mouse")
        .apply { setReferenceCounted(false) }

    /** This screen in dp, which are about as big as the points of a computer's screen. */
    fun size() = service.real().let { PointF(it.x / density, it.y / density) }

    /** `InputEvent` in crates/core/src/input.rs, as JSON. Null when the pointer goes home. */
    fun on(event: JSONObject?) {
        if (event == null) return leave()
        event.optJSONObject("MouseMove")?.let { move(it.getDouble("x"), it.getDouble("y")) }
        event.optJSONObject("Button")?.let { button(it.getString("button"), it.getBoolean("down")) }
        event.optJSONObject("Scroll")?.let { scroll(it.getInt("dx"), it.getInt("dy")) }
        event.optJSONObject("Key")?.let { key(it.getInt("code"), it.getBoolean("down")) }
    }

    fun leave() {
        val arrow = arrow ?: return
        stopScrolling.run()
        if (pressed) button("Left", false)
        handler.removeCallbacksAndMessages(null)
        // When the link breaks, nobody lets go of the keys.
        held = 0
        modifiers = modifiers and (META_NUM_LOCK_ON or META_CAPS_LOCK_ON)
        windows.removeView(arrow.parent as FrameLayout)
        this.arrow = null
        awake.release()
    }

    private fun move(x: Double, y: Double) {
        val real = service.real()
        at = Point((x * density).roundToInt().coerceIn(0, real.x - 1), (y * density).roundToInt().coerceIn(0, real.y - 1))
        val arrow = arrow ?: show()
        val corner = IntArray(2).also((arrow.parent as FrameLayout)::getLocationOnScreen)
        arrow.translationX = (at.x - corner[0]).toFloat()
        arrow.translationY = (at.y - corner[1]).toFloat()
        if (pressed) finger.go(Step.MOVE, at)
    }

    private fun show(): ImageView {
        awake.acquire()
        val flags = LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_NOT_TOUCHABLE or
            LayoutParams.FLAG_LAYOUT_IN_SCREEN or LayoutParams.FLAG_LAYOUT_NO_LIMITS
        val look = LayoutParams(
            LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT, LayoutParams.TYPE_ACCESSIBILITY_OVERLAY, flags, PixelFormat.TRANSLUCENT,
        )
        look.layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        if (Build.VERSION.SDK_INT >= 30) {
            look.layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            look.fitInsetsTypes = 0
        }
        val arrow = ImageView(service).apply { setImageResource(R.drawable.pointer) }
        val size = (24 * density).roundToInt()
        windows.addView(FrameLayout(service).apply { addView(arrow, size, size) }, look)
        return arrow.also { this.arrow = it }
    }

    private fun button(button: String, down: Boolean) {
        if (button == "Left") {
            stopScrolling.run()
            pressed = down
            finger.go(if (down) Step.PRESS else Step.LIFT, at)
        } else if (down) {
            service.performGlobalAction(if (button == "Middle") AccessibilityService.GLOBAL_ACTION_HOME else AccessibilityService.GLOBAL_ACTION_BACK)
        }
    }

    // ---- The wheel: a finger that drags the page along, and lifts when the wheel rests

    private var wheel: PointF? = null
    private val stopScrolling = Runnable {
        wheel?.let { finger.go(Step.LIFT, it.point()) }
        wheel = null
    }

    private fun scroll(dx: Int, dy: Int) {
        if (pressed) return
        val real = service.real()
        val to = wheel ?: PointF(at).apply {
            // Not from the very top or bottom, where a swipe belongs to the system.
            y = y.coerceIn(real.y * 0.1f, real.y * 0.9f)
            finger.go(Step.PRESS, point())
            // Apps ignore the first bit of a drag.
            val slop = ViewConfiguration.get(service).scaledTouchSlop
            offset(sign(dx.toFloat()) * slop, sign(dy.toFloat()) * slop)
        }
        to.offset(dx * density, dy * density)
        wheel = to
        finger.go(Step.MOVE, to.point())
        handler.removeCallbacks(stopScrolling)
        // Out of room: lift, and the next turn starts at the pointer again.
        if (to.x !in 0f..real.x.toFloat() || to.y !in 0f..real.y.toFloat()) stopScrolling.run() else handler.postDelayed(stopScrolling, 120)
    }

    private fun PointF.point(): Point {
        val real = service.real()
        return Point(x.roundToInt().coerceIn(0, real.x - 1), y.roundToInt().coerceIn(0, real.y - 1))
    }

    private enum class Step { PRESS, MOVE, LIFT }

    /** One finger on the screen. Android takes its way in pieces, and has to finish one before the next. */
    private inner class Finger : GestureResultCallback() {
        private val steps = ArrayDeque<Pair<Step, Point>>()
        private var stroke: GestureDescription.StrokeDescription? = null
        private var from = Point()
        private var busy = false

        fun go(step: Step, to: Point) {
            // Of the moves that are waiting, only the last counts.
            if (step == Step.MOVE && steps.lastOrNull()?.first == Step.MOVE) steps.removeLast()
            steps.add(step to to)
            next()
        }

        private fun next() {
            while (!busy) {
                val (step, to) = steps.removeFirstOrNull() ?: return
                val old = stroke
                // After a cancelled gesture, the finger is up until the next press.
                if (old == null && step != Step.PRESS) continue
                if (old == null) from = to
                val path = Path().apply {
                    moveTo(from.x.toFloat(), from.y.toFloat())
                    if (from != to) lineTo(to.x.toFloat(), to.y.toFloat())
                }
                val stays = step != Step.LIFT
                val piece = old?.continueStroke(path, 0, 10, stays) ?: GestureDescription.StrokeDescription(path, 0, 10, stays)
                from = to
                stroke = piece.takeIf { stays }
                busy = service.dispatchGesture(GestureDescription.Builder().addStroke(piece).build(), this, null)
                if (!busy) stroke = null
            }
        }

        override fun onCompleted(gesture: GestureDescription?) {
            busy = false
            next()
        }

        /** Someone touched the screen itself. */
        override fun onCancelled(gesture: GestureDescription?) {
            stroke = null
            busy = false
            next()
        }
    }

    // ---- The keyboard

    private var modifiers = META_NUM_LOCK_ON
    private var held = 0 // the key that repeats
    private var repeating: Runnable? = null
    private var since = 0L

    private fun key(code: Int, down: Boolean) {
        val modifier = MODIFIERS[code]
        when {
            modifier != null -> modifiers = if (down) modifiers or modifier else modifiers and modifier.inv()
            code == CAPS_LOCK -> if (down) modifiers = modifiers xor META_CAPS_LOCK_ON
            code == ESC -> if (down) service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
            code == TAB && modifiers and META_ALT_ON != 0 -> if (down) service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_RECENTS)
            down -> {
                held = code
                since = SystemClock.uptimeMillis()
                type(code, true, 0)
                // The last key's timer may still be running.
                repeating?.let(handler::removeCallbacks)
                repeat(code, 1, 400)
            }
            else -> {
                if (held == code) held = 0
                type(code, false, 0)
            }
        }
    }

    /** Computers send a held key once, and leave repeating it to us. */
    private fun repeat(code: Int, count: Int, wait: Long) {
        repeating = Runnable {
            if (held == code) {
                type(code, true, count)
                repeat(code, count + 1, 33)
            }
        }.also { handler.postDelayed(it, wait) }
    }

    // shortcut: types as on an American keyboard; send characters along with the codes when someone has another layout.
    private fun type(code: Int, down: Boolean, count: Int) {
        val key = KEYS[code] ?: return
        val event = KeyEvent(since, SystemClock.uptimeMillis(), if (down) ACTION_DOWN else ACTION_UP, key, count, modifiers)
        val field = if (Build.VERSION.SDK_INT >= 33) service.inputMethod?.currentInputConnection else null
        when {
            field != null -> if (Build.VERSION.SDK_INT >= 33) field.sendKeyEvent(event)
            !down -> Unit
            // Before Android 13 only whole texts can be changed.
            key == KEYCODE_DEL -> service.touch("backspace")
            key == KEYCODE_ENTER -> service.touch("enter")
            event.unicodeChar >= 32 -> service.touch(JSONObject().put("text", event.unicodeChar.toChar().toString()))
        }
    }

    private companion object {
        const val ESC = 1
        const val TAB = 15
        const val CAPS_LOCK = 58

        val MODIFIERS = mapOf(
            42 to (META_SHIFT_ON or META_SHIFT_LEFT_ON), 54 to (META_SHIFT_ON or META_SHIFT_RIGHT_ON),
            29 to (META_CTRL_ON or META_CTRL_LEFT_ON), 97 to (META_CTRL_ON or META_CTRL_RIGHT_ON),
            56 to (META_ALT_ON or META_ALT_LEFT_ON), 100 to (META_ALT_ON or META_ALT_RIGHT_ON),
            125 to (META_META_ON or META_META_LEFT_ON), 126 to (META_META_ON or META_META_RIGHT_ON),
        )

        /** Android's key codes, by the Linux ones that computers send (input-event-codes.h). */
        val KEYS = buildMap {
            fun row(first: Int, vararg keys: Int) = keys.forEachIndexed { i, key -> put(first + i, key) }
            fun letters(first: Int, keys: String) = keys.forEachIndexed { i, key -> put(first + i, KEYCODE_A + (key - 'A')) }
            row(2, KEYCODE_1, KEYCODE_2, KEYCODE_3, KEYCODE_4, KEYCODE_5, KEYCODE_6, KEYCODE_7, KEYCODE_8, KEYCODE_9, KEYCODE_0)
            row(12, KEYCODE_MINUS, KEYCODE_EQUALS, KEYCODE_DEL, KEYCODE_TAB)
            letters(16, "QWERTYUIOP")
            row(26, KEYCODE_LEFT_BRACKET, KEYCODE_RIGHT_BRACKET, KEYCODE_ENTER)
            letters(30, "ASDFGHJKL")
            row(39, KEYCODE_SEMICOLON, KEYCODE_APOSTROPHE, KEYCODE_GRAVE)
            put(43, KEYCODE_BACKSLASH)
            letters(44, "ZXCVBNM")
            row(51, KEYCODE_COMMA, KEYCODE_PERIOD, KEYCODE_SLASH)
            put(57, KEYCODE_SPACE)
            put(55, KEYCODE_NUMPAD_MULTIPLY)
            row(71, KEYCODE_NUMPAD_7, KEYCODE_NUMPAD_8, KEYCODE_NUMPAD_9, KEYCODE_NUMPAD_SUBTRACT)
            row(75, KEYCODE_NUMPAD_4, KEYCODE_NUMPAD_5, KEYCODE_NUMPAD_6, KEYCODE_NUMPAD_ADD)
            row(79, KEYCODE_NUMPAD_1, KEYCODE_NUMPAD_2, KEYCODE_NUMPAD_3, KEYCODE_NUMPAD_0, KEYCODE_NUMPAD_DOT)
            put(96, KEYCODE_ENTER)
            put(98, KEYCODE_NUMPAD_DIVIDE)
            row(102, KEYCODE_MOVE_HOME, KEYCODE_DPAD_UP, KEYCODE_PAGE_UP, KEYCODE_DPAD_LEFT, KEYCODE_DPAD_RIGHT)
            row(107, KEYCODE_MOVE_END, KEYCODE_DPAD_DOWN, KEYCODE_PAGE_DOWN, KEYCODE_INSERT, KEYCODE_FORWARD_DEL)
        }
    }
}
