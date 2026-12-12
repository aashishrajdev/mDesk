package dev.mdesk

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

/** The colors of apps/desktop/src/lib/tokens.css. Their contrast is checked in docs/design.md. */
class Colors(
    val bg: Color,
    val panel: Color,
    val raise: Color,
    val line: Color,
    val text: Color,
    val muted: Color,
    val accent: Color,
    val onAccent: Color,
    val danger: Color,
    val ok: Color,
    val dot: Color,
)

private val Dark = Colors(
    Color(0xFF0B0C0E), Color(0xFF121418), Color(0xFF1A1D22), Color(0xFF262A30), Color(0xFFECEDEF),
    Color(0xFF9BA1A9), Color(0xFFFF5A1F), Color(0xFF140803), Color(0xFFFF6B7D), Color(0xFF8FE36B), Color(0xFF23272D),
)
private val Light = Colors(
    Color(0xFFF4F3EF), Color(0xFFFFFFFF), Color(0xFFECEBE6), Color(0xFFD9D7D0), Color(0xFF141517),
    Color(0xFF5C6068), Color(0xFFC73A0C), Color(0xFFFFFFFF), Color(0xFFB3173A), Color(0xFF1F7A1F), Color(0xFFCFCDC6),
)
val LocalColors = staticCompositionLocalOf { Dark }

@Composable
fun colors() = if (isSystemInDarkTheme()) Dark else Light

val Shape = RoundedCornerShape(10.dp)
val Large = RoundedCornerShape(14.dp)

@Composable
fun Label(text: String, modifier: Modifier = Modifier, size: TextUnit = 16.sp, color: Color = LocalColors.current.text, bold: Boolean = false, lines: Int = Int.MAX_VALUE) =
    BasicText(
        text,
        modifier,
        TextStyle(color, size, if (bold) FontWeight.SemiBold else FontWeight.Normal, lineHeight = 1.4.em),
        maxLines = lines,
        overflow = TextOverflow.Ellipsis,
    )

/** Small print in capitals, for states and units. */
@Composable
fun Readout(text: String, modifier: Modifier = Modifier, color: Color = LocalColors.current.muted) = BasicText(
    text.uppercase(),
    modifier,
    TextStyle(color, 12.sp, fontFamily = FontFamily.Monospace, letterSpacing = 0.04.em, lineHeight = 1.5.em),
)

/** Something the user has to know or do. */
@Composable
fun Note(text: String) = Label(
    text,
    Modifier.fillMaxWidth().background(LocalColors.current.raise, RoundedCornerShape(6.dp)).padding(12.dp, 8.dp),
    size = 14.sp,
)

@Composable
fun Button(text: String, modifier: Modifier = Modifier, primary: Boolean = false, quiet: Boolean = false, danger: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    val c = LocalColors.current
    val look = when {
        primary && enabled -> Modifier.background(c.accent)
        quiet -> Modifier.background(c.raise)
        else -> Modifier.background(c.panel).border(1.dp, if (danger) c.danger else c.line, Shape)
    }
    Box(
        modifier.clip(Shape).then(look).clickable(enabled, role = Role.Button, onClick = onClick).heightIn(min = 48.dp).padding(16.dp, 8.dp),
        Alignment.Center,
    ) {
        Label(text, color = if (primary && enabled) c.onAccent else if (!enabled) c.muted else if (danger) c.danger else c.text, bold = primary || danger)
    }
}

@Composable
fun Field(label: String, value: String, keyboard: KeyboardOptions, hint: String = "", onChange: (String) -> Unit) {
    val c = LocalColors.current
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Readout(label)
        BasicTextField(
            value,
            onChange,
            Modifier.fillMaxWidth().semantics { contentDescription = label },
            textStyle = TextStyle(c.text, 20.sp, fontFamily = FontFamily.Monospace),
            keyboardOptions = keyboard,
            singleLine = true,
            cursorBrush = SolidColor(c.accent),
        ) { field ->
            Box(
                Modifier.background(c.bg, Shape).border(1.dp, c.line, Shape).heightIn(min = 52.dp).padding(16.dp, 8.dp),
                Alignment.CenterStart,
            ) {
                if (value.isEmpty()) BasicText(hint, style = TextStyle(c.muted, 20.sp, fontFamily = FontFamily.Monospace))
                field()
            }
        }
    }
}

fun Modifier.press(onClick: () -> Unit) = clickable(role = Role.Button, onClick = onClick)

/** What goes one way between this phone and a computer. */
@Composable
fun Flow(from: String, to: String, content: @Composable ColumnScope.() -> Unit) {
    val c = LocalColors.current
    Column(Modifier.fillMaxWidth().clip(Large).background(c.panel).border(1.dp, c.line, Large)) {
        Row(Modifier.fillMaxWidth().background(c.raise).padding(16.dp, 10.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Readout(from, Modifier.weight(1f, fill = false))
            Readout("→", color = c.accent)
            Readout(to, Modifier.weight(1f, fill = false), c.text)
        }
        content()
    }
}

/** Something to switch on and off, and what it does or still needs. */
@Composable
fun Switch(name: String, detail: String, on: Boolean, onChange: (Boolean) -> Unit) {
    val c = LocalColors.current
    Row(
        Modifier.fillMaxWidth().toggleable(on, role = Role.Switch, onValueChange = onChange).heightIn(min = 64.dp).padding(16.dp, 10.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Label(name)
            Label(detail, color = c.muted, size = 14.sp)
        }
        Row(Modifier.clip(RoundedCornerShape(8.dp)).border(1.dp, c.line, RoundedCornerShape(8.dp))) {
            for (side in listOf(true, false)) {
                Box(Modifier.background(if (side == on) c.text else Color.Transparent).padding(10.dp, 7.dp)) {
                    Readout(if (side) "On" else "Off", color = if (side == on) c.bg else c.muted)
                }
            }
        }
    }
}

/** A device on the desk. */
@Composable
fun Tile(name: String, kind: String, detail: String, linked: Boolean, modifier: Modifier = Modifier, selected: Boolean = false, here: Boolean = false, onClick: (() -> Unit)? = null) {
    val c = LocalColors.current
    Column(
        modifier
            .clip(Large)
            .background(if (here) c.raise else c.panel)
            .border(if (selected) 1.5.dp else 1.dp, if (selected) c.accent else c.line, Large)
            .then(if (onClick == null) Modifier else Modifier.clickable(role = Role.Button, onClick = onClick))
            .heightIn(min = 128.dp)
            .padding(16.dp),
        Arrangement.SpaceBetween,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.size(8.dp).background(if (linked) c.ok else c.muted, CircleShape))
            Readout(kindName(kind))
        }
        Label(name, Modifier.padding(vertical = 10.dp), 18.sp, bold = true, lines = 2)
        Readout(detail)
    }
}

fun kindName(kind: String) = when (kind.lowercase()) {
    "mac" -> "macOS"
    "android" -> "Android"
    else -> kind.replaceFirstChar(Char::uppercase)
}

fun Modifier.dots(color: Color) = drawBehind {
    val step = 22.dp.toPx()
    var y = step / 2
    while (y < size.height) {
        var x = step / 2
        while (x < size.width) {
            drawCircle(color, 1.2.dp.toPx(), Offset(x, y))
            x += step
        }
        y += step
    }
}
