package dev.mdesk

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.hypot
import kotlinx.coroutines.delay
import org.json.JSONArray
import org.json.JSONObject

private fun act(what: String, value: Any) = JSONObject().put(what, value)

private const val SLOP = 8f // a finger is never quite still
private const val TAP = 300L // ms
private const val CTRL = 29
private const val ALT = 56
private const val META = 125
private const val BACKSPACE = 14
private const val ENTER = 28

/** This phone as a trackpad and keyboard for a computer. */
@Composable
fun Pad(device: Device, blocked: Boolean, modifier: Modifier) {
    val c = LocalColors.current
    val to by rememberUpdatedState(device)
    val send = remember { { act: JSONObject? -> Desk.act(to, act) } }
    var down by remember { mutableStateOf(emptySet<String>()) } // mouse buttons
    var touched by remember { mutableStateOf(false) }
    var typing by remember { mutableStateOf(false) }
    var held by remember { mutableStateOf(emptySet<Int>()) } // Ctrl and such, for the next key
    val press = remember {
        { button: String, on: Boolean ->
            if (on != (button in down)) {
                down = if (on) down + button else down - button
                send(act(if (on) "down" else "up", button))
            }
        }
    }
    // The computer lets go of a button when it hears nothing for 3 seconds.
    LaunchedEffect(down) {
        while (down.isNotEmpty()) {
            delay(1000)
            send(null)
        }
    }
    val key = { code: Int ->
        send(act("keys", JSONArray(held.toList() + code)))
        held = emptySet()
    }
    Column(modifier.padding(12.dp), Arrangement.spacedBy(8.dp)) {
        Column(
            Modifier.fillMaxWidth().weight(1f).clip(Large).background(c.panel).border(1.dp, if (touched) c.accent else c.line, Large).dots(c.dot)
                .semantics { contentDescription = "Trackpad" }
                .pointerInput(Unit) { fingers({ touched = it }, press, send) }
                .padding(16.dp),
            Arrangement.Bottom,
            Alignment.CenterHorizontally,
        ) {
            when {
                device.rtt == null -> Note("${device.name} is not connected.")
                blocked -> Note("${device.name} has to allow this first. On it, open System Settings, Privacy & Security, Accessibility, and switch on mDesk.")
                !typing -> Readout("Tap to click · 2 fingers scroll\n2-finger tap: right click\nTap, then hold: drag")
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (button in listOf("Left", "Right")) {
                Box(
                    Modifier.weight(1f).heightIn(min = 52.dp).clip(Shape).background(if (button in down) c.raise else c.panel).border(1.dp, c.line, Shape)
                        .semantics {
                            role = Role.Button
                            // From a screen reader there is only a click.
                            onClick { press(button, true); press(button, false); true }
                        }
                        .pointerInput(Unit) {
                            awaitEachGesture {
                                awaitFirstDown()
                                press(button, true)
                                waitForUpOrCancellation()
                                press(button, false)
                            }
                        },
                    Alignment.Center,
                ) { Label(button) }
            }
        }
        val mac = device.kind == "mac"
        val rows = listOf(
            listOf("Esc" to 1, "Tab" to 15, "Ctrl" to CTRL, (if (mac) "Opt" else "Alt") to ALT, (if (mac) "Cmd" else "Win") to META),
            listOf("Del" to 111, "←" to 105, "↓" to 108, "↑" to 103, "→" to 106),
        )
        for (row in rows) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((name, code) in row) {
                    val sticky = code == CTRL || code == ALT || code == META
                    Key(name, code in held, sticky, Modifier.weight(1f)) {
                        if (!sticky) key(code) else held = if (code in held) held - code else held + code
                    }
                }
            }
        }
        Typing({ typing = it }, { key(ENTER) }, { key(BACKSPACE) }) { text ->
            if (held.isEmpty()) {
                send(act("text", text))
                true
            } else {
                text.lowercase().forEach { send(act("combo", JSONArray().put(JSONArray(held.toList())).put(it.toString()))) }
                held = emptySet()
                false
            }
        }
    }
}

@Composable
private fun Key(name: String, on: Boolean, sticky: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val c = LocalColors.current
    val says = mapOf("←" to "Left arrow", "↓" to "Down arrow", "↑" to "Up arrow", "→" to "Right arrow", "Del" to "Delete")[name] ?: name
    Box(
        modifier.heightIn(min = 48.dp).clip(Shape).background(c.panel).border(if (on) 2.dp else 1.dp, if (on) c.accent else c.line, Shape)
            .press(onClick)
            .semantics {
                contentDescription = says
                if (sticky) selected = on
            },
        Alignment.Center,
    ) { Readout(name, color = c.text) }
}

/** Screen keyboards report no keys, only that the text changed. So this compares it with what it was. The
    invisible character in front makes Backspace do something when nothing is left. */
@Composable
private fun Typing(focused: (Boolean) -> Unit, enter: () -> Unit, backspace: () -> Unit, text: (String) -> Boolean) {
    val c = LocalColors.current
    val front = "​"
    val blank = TextFieldValue(front, TextRange(1))
    var value by remember { mutableStateOf(blank) }
    val hint = "Type on the computer"
    BasicTextField(
        value,
        { new ->
            val (old, now) = value.text to new.text
            val same = old.commonPrefixWith(now).length
            val added = now.drop(same).replace(front, "")
            // The character in front only counts when it was alone.
            val gone = old.codePointCount(same, old.length) - if (same == 0 && old.length > 1) 1 else 0
            repeat(gone) { backspace() }
            // A shortcut types nothing, so it must not stay in the field.
            val typed = added.isEmpty() || text(added)
            value = when {
                !typed -> value
                now.startsWith(front) -> new
                else -> (front + added).let { TextFieldValue(it, TextRange(it.length)) }
            }
        },
        Modifier.fillMaxWidth().onFocusChanged {
            focused(it.isFocused)
            if (!it.isFocused) value = blank
        }.semantics { contentDescription = hint },
        textStyle = TextStyle(c.text, 17.sp),
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Send),
        keyboardActions = KeyboardActions(onSend = { enter(); value = blank }),
        singleLine = true,
        cursorBrush = SolidColor(c.accent),
    ) { field ->
        Box(Modifier.background(c.bg, Shape).border(1.dp, c.line, Shape).heightIn(min = 52.dp).padding(16.dp, 8.dp), Alignment.CenterStart) {
            if (value.text.length <= 1) BasicText(hint, style = TextStyle(c.muted, 17.sp))
            field()
        }
    }
}

/** One finger moves, a tap clicks, two fingers scroll or right-click, and a tap that comes back holds. */
private suspend fun PointerInputScope.fingers(touched: (Boolean) -> Unit, press: (String, Boolean) -> Unit, send: (JSONObject) -> Unit) {
    var lastTap = -TAP
    awaitEachGesture {
        val first = awaitFirstDown()
        val drag = first.uptimeMillis - lastTap < TAP
        var far = 0f
        var most = 1
        var (restX, restY) = 0f to 0f // scrolled less than a pixel
        var at = first.uptimeMillis
        touched(true)
        try {
            while (true) {
                val event = awaitPointerEvent()
                val fingers = event.changes.filter { it.pressed }
                most = maxOf(most, fingers.size)
                val moved = event.changes.filter { it.pressed && it.previousPressed }
                val (dx, dy) = if (moved.isEmpty()) 0f to 0f else {
                    val sum = moved.map { it.positionChange() }.reduce { a, b -> a + b }
                    (sum.x / moved.size).toDp().value to (sum.y / moved.size).toDp().value
                }
                val time = event.changes.first().uptimeMillis
                val way = hypot(dx, dy)
                far += way
                event.changes.forEach { it.consume() }
                if (far >= SLOP && way > 0) {
                    if (most == 1) {
                        if (drag) press("Left", true)
                        // Slow is precise, fast crosses the screen.
                        val gain = 1.2 * (0.8 + minOf(way / maxOf(1L, time - at), 3f))
                        send(act("move", JSONArray().put(dx * gain).put(dy * gain)))
                    } else if (fingers.size >= 2) {
                        restX += dx
                        restY += dy
                        val (x, y) = restX.toInt() to restY.toInt()
                        restX -= x
                        restY -= y
                        if (x != 0 || y != 0) send(act("scroll", JSONArray().put(x).put(y)))
                    }
                }
                at = time
                if (fingers.isEmpty()) {
                    press("Left", false)
                    val button = if (far < SLOP && time - first.uptimeMillis < TAP) listOf("Left", "Right").getOrNull(most - 1) else null
                    if (button != null) {
                        press(button, true)
                        press(button, false)
                        if (button == "Left") lastTap = time
                    }
                    break
                }
            }
        } finally {
            press("Left", false)
            touched(false)
        }
    }
}
