package dev.mdesk

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.Context
import android.content.res.Configuration
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.Display
import android.view.View
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import org.json.JSONObject

/** Taps and types for the computer that shows this screen, once the user allowed that in the settings. */
class TouchService : AccessibilityService() {
    /** While it is there, the screen is at its darkest. */
    private var dim: View? = null

    val mouse by lazy { Mouse(this) }

    override fun onServiceConnected() {
        instance = this
        Desk.refresh()
        Desk.place()
    }

    override fun onDestroy() {
        instance = null
        mouse.leave()
        Desk.refresh()
        Desk.place()
    }

    /** The screen may have been turned. */
    override fun onConfigurationChanged(newConfig: Configuration) = Desk.place()

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() = Unit

    /** `Touch` in crates/core/src/phone.rs, as JSON. */
    fun touch(touch: Any) {
        when (touch) {
            "back" -> performGlobalAction(GLOBAL_ACTION_BACK)
            "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            "recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            "backspace" -> edit { text, from, to ->
                val start = if (from == to) maxOf(0, text.offsetBefore(from)) else from
                text.removeRange(start, to) to start
            }
            "enter" -> if (Build.VERSION.SDK_INT >= 30) field()?.performAction(AccessibilityAction.ACTION_IME_ENTER.id)
            is JSONObject -> {
                if (touch.has("dim")) dim(touch.getBoolean("dim"))
                touch.optJSONArray("stroke")?.let { stroke ->
                    val points = stroke.getJSONArray(0)
                    swipe(List(points.length()) { i -> points.getJSONArray(i).let { it.getDouble(0) to it.getDouble(1) } }, stroke.getLong(1))
                }
                touch.optString("text").takeIf { it.isNotEmpty() }?.let { new ->
                    edit { text, from, to -> text.replaceRange(from, to, new) to from + new.length }
                }
            }
        }
    }

    /**
     * Android can't switch the screen off and still share it. But it sets the brightness that the front window asks for,
     * here an invisible one, and the computer's picture stays as bright as ever.
     */
    fun dim(on: Boolean) {
        if (on == (dim != null)) return
        val windows = getSystemService(WindowManager::class.java)
        dim?.let(windows::removeView)
        dim = if (!on) null else View(this).also {
            val flags = LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_NOT_TOUCHABLE
            val look = LayoutParams(1, 1, LayoutParams.TYPE_ACCESSIBILITY_OVERLAY, flags, PixelFormat.TRANSLUCENT)
            look.screenBrightness = LayoutParams.BRIGHTNESS_OVERRIDE_OFF
            windows.addView(it, look)
        }
    }

    /** The whole screen in pixels. */
    @Suppress("DEPRECATION") // the replacement needs Android 11
    fun real() = Point().also(getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)::getRealSize)

    private fun swipe(points: List<Pair<Double, Double>>, time: Long) {
        val size = real()
        val path = Path()
        points.forEachIndexed { i, (x, y) ->
            val (px, py) = (x * (size.x - 1)).toFloat() to (y * (size.y - 1)).toFloat()
            if (i == 0) path.moveTo(px, py) else path.lineTo(px, py)
        }
        val stroke = GestureDescription.StrokeDescription(path, 0, time.coerceIn(1, GestureDescription.getMaxGestureDuration()))
        dispatchGesture(GestureDescription.Builder().addStroke(stroke).build(), null, null)
    }

    private fun field(): AccessibilityNodeInfo? = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)?.takeIf { it.isEditable }

    /** `change` gets the text and the selection, and returns the new text and where the cursor goes. */
    private fun edit(change: (String, Int, Int) -> Pair<String, Int>) {
        val field = field() ?: return
        // A password reads as dots, so writing it back would break it.
        if (field.isPassword) return Desk.say("Passwords can only be typed on the phone itself.")
        val text = if (field.isShowingHintText) "" else field.text?.toString().orEmpty()
        val ends = listOf(field.textSelectionStart, field.textSelectionEnd).map { if (it in 0..text.length) it else text.length }
        val (new, cursor) = change(text, ends.min(), ends.max())
        field.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, new)
        })
        field.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        })
    }

    /** Where the character before `at` starts. An emoji takes two places. */
    private fun String.offsetBefore(at: Int) = if (at >= 2 && this[at - 1].isLowSurrogate() && this[at - 2].isHighSurrogate()) at - 2 else at - 1

    companion object {
        var instance: TouchService? = null
            private set

        /** What to do when there is no `instance`. After "Stop" in the phone's menu, Android keeps it off, though its switch is on. */
        fun help(context: Context): String {
            val on = Settings.Secure.getString(context.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty()
            return if ("${context.packageName}/" in on) "Android stopped this. Under Accessibility, switch mDesk off and on again."
            else "Switch on mDesk under Accessibility."
        }
    }
}
