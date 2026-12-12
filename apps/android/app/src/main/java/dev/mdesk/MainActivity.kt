package dev.mdesk

import android.Manifest.permission.ACCESS_LOCAL_NETWORK
import android.Manifest.permission.POST_NOTIFICATIONS
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private var blocked by mutableStateOf(false)
    private val ask = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { begin() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Not when the screen is only drawn again: that share is done.
        if (savedInstanceState == null) onShare(intent)
        val wanted = buildList {
            if (Build.VERSION.SDK_INT >= 37) add(ACCESS_LOCAL_NETWORK)
            if (Build.VERSION.SDK_INT >= 33) add(POST_NOTIFICATIONS)
        }
        ask.launch(wanted.toTypedArray())
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                begin() // the permission may have been given in the settings meanwhile
                Desk.visible = true
                try {
                    while (true) {
                        Desk.refresh()
                        delay(2000)
                    }
                } finally {
                    Desk.visible = false
                }
            }
        }
        setContent { App(blocked) }
    }

    private fun begin() {
        blocked = !LinkService.allowed(this)
        LinkService.start(this)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        onShare(intent)
    }

    @Suppress("DEPRECATION") // the replacements need Android 13
    private fun onShare(intent: Intent) {
        val files = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> return
        }
        val text = intent.getStringExtra(Intent.EXTRA_TEXT).takeIf { files.isEmpty() }
        // Only what other apps hand out on purpose, never a path into our own files.
        val shared = Shared(files.filter { it.scheme == "content" && it.authority?.startsWith(packageName) != true }, text)
        if (shared.files.isNotEmpty() || shared.text != null) Desk.state.update { it.copy(shared = shared) }
    }
}

private enum class Tab(val title: String, val icon: Int) {
    Desk("Desk", R.drawable.tab_desk),
    Pad("Trackpad", R.drawable.tab_pad),
    Files("Files", R.drawable.tab_files),
}

@Composable
private fun App(blocked: Boolean) = CompositionLocalProvider(LocalColors provides colors()) {
    val c = LocalColors.current
    val state by Desk.state.collectAsState()
    var tab by rememberSaveable { mutableStateOf(Tab.Desk) }
    var chosen by rememberSaveable { mutableStateOf<String?>(null) } // which computer, when there are several
    var pairing by rememberSaveable { mutableStateOf(false) }
    var menu by rememberSaveable { mutableStateOf(false) }
    val paired = state.devices.filter { it.paired }
    val device = paired.find { it.fingerprint == chosen } ?: paired.find { it.rtt != null } ?: paired.firstOrNull()
    LaunchedEffect(state.paired) {
        if (state.paired != null) {
            chosen = state.paired
            pairing = false
            tab = Tab.Desk
            Desk.state.update { it.copy(paired = null) }
        }
    }
    // With one computer there is nothing to choose.
    val shared = state.shared
    val give: (Device) -> Unit = { d ->
        Desk.state.update { it.copy(shared = null) }
        chosen = d.fingerprint
        pairing = false
        tab = Tab.Files
        Desk.scope.launch { runCatching { Desk.send(d, shared!!) }.onFailure { e -> Desk.say("Not sent: ${e.message}") } }
    }
    LaunchedEffect(shared, paired.map { it.rtt != null }) {
        if (shared != null) paired.singleOrNull()?.takeIf { it.rtt != null }?.let(give)
    }
    BackHandler(pairing || shared != null || tab != Tab.Desk) {
        when {
            shared != null -> Desk.state.update { it.copy(shared = null) }
            pairing -> pairing = false
            else -> tab = Tab.Desk
        }
    }
    paired.find { it.fingerprint == state.extending }?.let { return@CompositionLocalProvider Extra(it, state) }
    Column(Modifier.fillMaxSize().background(c.bg).safeDrawingPadding().imePadding()) {
        Header(device, paired, { menu = true }) { chosen = it }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val wide = maxWidth >= 720.dp
            when {
                shared != null -> Give(shared, paired, give)
                device == null || pairing -> Page { Pairing(state, blocked) { if (device != null) pairing = false } }
                wide -> Row {
                    Box(Modifier.width(400.dp).fillMaxHeight()) { Page { Overview(device, state, blocked) { pairing = true } } }
                    Box(Modifier.width(1.dp).fillMaxHeight().background(c.line))
                    Box(Modifier.weight(1f)) {
                        if (tab == Tab.Files) Page { Files(device, state) }
                        else Pad(device, device.fingerprint in state.blocked, Modifier.fillMaxSize())
                    }
                }
                tab == Tab.Desk -> Page { Overview(device, state, blocked) { pairing = true } }
                tab == Tab.Pad -> Pad(device, device.fingerprint in state.blocked, Modifier.fillMaxSize())
                else -> Page { Files(device, state) }
            }
        }
        if (device != null && shared == null && !pairing) Tabs(tab) { tab = it }
    }
    Menu(menu) { menu = false }
}

@Composable
private fun Page(content: @Composable ColumnScope.() -> Unit) = Column(
    Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp, 20.dp),
    Arrangement.spacedBy(16.dp),
    content = content,
)

/** Which computer this is about, and how the link to it is. With several, a tap takes the next one. */
@Composable
private fun Header(device: Device?, paired: List<Device>, menu: () -> Unit, choose: (String) -> Unit) {
    val c = LocalColors.current
    Row(
        Modifier.fillMaxWidth().drawBehind { drawRect(c.line, Offset(0f, size.height - 1.dp.toPx()), Size(size.width, 1.dp.toPx())) }
            .then(if (paired.size < 2) Modifier else Modifier.press { choose(paired[(paired.indexOf(device) + 1) % paired.size].fingerprint) })
            .padding(8.dp, 4.dp, 16.dp, 4.dp),
        Arrangement.spacedBy(4.dp),
        Alignment.CenterVertically,
    ) {
        Image(painterResource(R.drawable.logo), "Menu", Modifier.clip(Shape).press(menu).padding(8.dp).size(32.dp))
        Column(Modifier.weight(1f)) {
            Label(device?.name ?: "mDesk", size = 18.sp, bold = true, lines = 1)
            if (device != null) {
                Row(Modifier, Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                    Box(Modifier.size(8.dp).background(if (device.rtt != null) c.ok else c.muted, CircleShape))
                    Readout(if (device.outdated) "Other version of mDesk" else device.rtt?.let { "Linked · ${ms(it)}" } ?: "Not connected")
                }
            }
        }
        if (paired.size > 1) Readout("${paired.indexOf(device) + 1}/${paired.size} · next")
    }
}

private fun ms(rtt: Double) = if (rtt < 1) "<1 ms" else "${Math.round(rtt)} ms"

@Composable
private fun Tabs(now: Tab, choose: (Tab) -> Unit) {
    val c = LocalColors.current
    Row(Modifier.fillMaxWidth().background(c.panel).drawBehind { drawRect(c.line, size = Size(size.width, 1.dp.toPx())) }) {
        for (tab in Tab.entries) {
            val on = tab == now
            Column(
                Modifier.weight(1f).selectable(on, role = Role.Tab) { choose(tab) }
                    .drawBehind { if (on) drawRect(c.accent, size = Size(size.width, 2.dp.toPx())) }
                    .padding(vertical = 10.dp),
                Arrangement.spacedBy(4.dp),
                Alignment.CenterHorizontally,
            ) {
                Image(painterResource(tab.icon), null, Modifier.size(22.dp), colorFilter = ColorFilter.tint(if (on) c.accent else c.muted))
                Label(tab.title, size = 13.sp, color = if (on) c.text else c.muted, bold = on)
            }
        }
    }
}

/** What goes both ways between this phone and a computer. */
@Composable
private fun Overview(device: Device, state: State, blocked: Boolean, pair: () -> Unit) {
    val c = LocalColors.current
    val context = LocalContext.current
    val linked = device.rtt != null
    val phone = state.name.ifEmpty { "This phone" }
    Problems(state, blocked)
    if (!linked && !device.outdated) Note("Open mDesk on ${device.name}, in the same network as this phone.")
    if (device.outdated) Note("${device.name} runs another version of mDesk. Install the same one on both.")

    val showing = state.showing == device.fingerprint
    Button(if (showing) "Stop showing this screen" else "Show this screen on ${device.name}", Modifier.fillMaxWidth(), primary = !showing, enabled = linked) {
        if (showing) ScreenService.stop(context) else ScreenService.ask(context, device)
    }

    Flow(phone, device.name) {
        val allowed = NoticeService.instance != null || NoticeService.allowed(context)
        Switch(
            "Notifications",
            if (allowed) "Read and answer them on the computer" else "Tap, then allow mDesk to read them",
            device.notices && allowed,
        ) { on ->
            Desk.switch(device, "notices", on)
            if (on && !allowed) settings(context, notificationSettings(context))
        }
        Line()
        Column(Modifier.padding(16.dp, 12.dp)) {
            Label("Copied text")
            Label("Tap Send what I copied, in Files or in mDesk's notification", color = c.muted, size = 14.sp)
        }
    }
    val allowed = TouchService.instance != null
    Flow(device.name, phone) {
        // shortcut: Windows and Linux can't add a screen yet: Task 33.
        if (device.kind == "mac") {
            Row(
                Modifier.fillMaxWidth().clickable(linked, role = Role.Button) { Desk.extending(device.fingerprint) }.heightIn(min = 64.dp).padding(16.dp, 10.dp),
                Arrangement.spacedBy(12.dp),
                Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Label("Extra screen")
                    Label("Drag windows over from ${device.name}, and touch them here", color = c.muted, size = 14.sp)
                }
                Readout("Open", color = if (linked) c.accent else c.muted)
            }
            Line()
        }
        Switch("Copied text", "Ready to paste here by itself", device.clipboard) { Desk.switch(device, "clipboard", it) }
        Line()
        Switch(
            "Mouse and keyboard",
            if (allowed) "Slide the pointer over from the computer, or use its window" else TouchService.help(context),
            device.touch && allowed,
        ) { on ->
            Desk.switch(device, "touch", on)
            if (on && !allowed) settings(context, Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
        }
    }
    if (!allowed && Build.VERSION.SDK_INT >= 33) {
        Label("Is mDesk greyed out there? Tap it once, come back, and open App info: the three dots, then Allow restricted settings.", color = c.muted, size = 14.sp)
        Button("Open App info", Modifier.fillMaxWidth(), quiet = true) { context.startActivity(appSettings(context)) }
    }

    var unpairing by remember(device.fingerprint) { mutableStateOf(false) }
    Button("Pair another computer", Modifier.fillMaxWidth(), onClick = pair)
    Button(if (unpairing) "Tap again to unpair" else "Unpair ${device.name}", Modifier.fillMaxWidth(), danger = true) {
        if (unpairing) Desk.scope.launch { runCatching { Desk.unpair(device) }.onFailure { Desk.say(it.message) } } else unpairing = true
    }
}

private fun notificationSettings(context: Context) =
    if (Build.VERSION.SDK_INT < 30) Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)
    else Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)
        .putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, NoticeService.component(context).flattenToString())

private fun appSettings(context: Context) = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))

/** Some phones lack a settings page. The app's own page always exists. */
private fun settings(context: Context, page: Intent) {
    runCatching { context.startActivity(page) }.onFailure { context.startActivity(appSettings(context)) }
}

@Composable
private fun Problems(state: State, blocked: Boolean) {
    val context = LocalContext.current
    state.error?.let {
        Note(it)
        Button("OK", quiet = true) { Desk.say(null) }
    }
    if (blocked) {
        Note("Allow mDesk to reach nearby devices, or it can't find your computers.")
        Button("Open settings", Modifier.fillMaxWidth()) { settings(context, appSettings(context)) }
    }
}

@Composable
private fun Line() = Box(Modifier.fillMaxWidth().height(1.dp).background(LocalColors.current.line))

/** Scanning comes first. Typing the code is for when that doesn't work. */
@Composable
private fun Pairing(state: State, blocked: Boolean, back: () -> Unit) {
    val c = LocalColors.current
    var typing by rememberSaveable { mutableStateOf(false) }
    var to by rememberSaveable { mutableStateOf<String?>(null) }
    val nearby = state.devices.filter { !it.paired && it.kind !in listOf("android", "iphone", "ipad") }
    if (state.devices.any { it.paired }) Button("← Back", quiet = true, onClick = back)
    Label(if (typing) "Type the code" else "Scan to pair", size = 30.sp, bold = true)
    Problems(state, blocked)
    if (!typing) Scan() else {
        val device = nearby.find { it.fingerprint == to }
        for (d in nearby) {
            Tile(d.name, d.kind, if (d.outdated) "Other version of mDesk" else "Nearby", true, Modifier.fillMaxWidth(), selected = d == device) {
                to = if (d == device) null else d.fingerprint
            }
        }
        Typed(device)
    }
    Button(if (typing) "Scan instead" else "Type the code instead", Modifier.fillMaxWidth()) { typing = !typing }
    Label("This phone and the computer have to be in the same network. Your phone's own hotspot works too.", color = c.muted, size = 14.sp)
}

@Composable
private fun Typed(device: Device?) {
    val scope = rememberCoroutineScope()
    var addr by rememberSaveable { mutableStateOf("") }
    var code by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    if (device == null) {
        Field("Address, shown under This device", addr, KeyboardOptions(keyboardType = KeyboardType.Uri), "192.168.1.20") { addr = it }
    }
    Field("Code on ${device?.name ?: "the computer"}", code, KeyboardOptions(keyboardType = KeyboardType.Number), "482 915") { new -> code = new.filter(Char::isDigit).take(6) }
    error?.let { Note(it) }
    val ready = code.length == 6 && (device != null || addr.isNotBlank())
    Button(if (busy) "Pairing…" else "Pair", Modifier.fillMaxWidth(), primary = true, enabled = !busy && ready) {
        busy = true
        error = null
        scope.launch {
            // Success opens the computer.
            runCatching { Desk.pair(device?.addr ?: addr, code) }.onFailure { e -> error = e.message?.replaceFirstChar(Char::uppercase) }
            busy = false
        }
    }
}

/** Something from another app's share sheet, when there are several computers or none is linked. */
@Composable
private fun Give(shared: Shared, paired: List<Device>, give: (Device) -> Unit) = Page {
    val what = if (shared.files.isEmpty()) "the text" else if (shared.files.size == 1) "1 file" else "${shared.files.size} files"
    Label("Send $what to", size = 30.sp, bold = true)
    for (d in paired) {
        Tile(d.name, d.kind, d.rtt?.let(::ms) ?: "Not connected", d.rtt != null, Modifier.fillMaxWidth()) { if (d.rtt != null) give(d) }
    }
    if (paired.isEmpty()) Note("Pair a computer first, then share it again.")
    Button("Don't send", quiet = true) { Desk.state.update { it.copy(shared = null) } }
}

@Composable
private fun Files(device: Device, state: State) {
    val c = LocalColors.current
    val context = LocalContext.current
    var error by remember(device.fingerprint) { mutableStateOf<String?>(null) }
    fun run(shared: Shared) {
        error = null
        // Goes on when this tab closes.
        Desk.scope.launch { runCatching { Desk.send(device, shared) }.onFailure { e -> error = e.message?.replaceFirstChar(Char::uppercase) } }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { files ->
        if (files.isNotEmpty()) run(Shared(files, null))
    }
    val photos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { files ->
        if (files.isNotEmpty()) run(Shared(files, null))
    }
    val linked = device.rtt != null
    Button("Send photos", Modifier.fillMaxWidth(), primary = true, enabled = linked) {
        photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
    }
    Button("Send files", Modifier.fillMaxWidth(), enabled = linked) { pick.launch(arrayOf("*/*")) }
    Button("Send what I copied", Modifier.fillMaxWidth(), enabled = linked) {
        val text = copied(context)
        if (text == null) error = "There is no copied text." else run(Shared(emptyList(), text))
    }
    error?.let { Note(it) }
    val transfers = state.transfers.filterValues { it.fingerprint == device.fingerprint }
    if (transfers.isEmpty()) {
        Label("Files from ${device.name} show up here, and stay in Download/mDesk. You can also use Share in any app and pick mDesk.", color = c.muted)
    }
    for ((_, t) in transfers.entries.sortedByDescending { it.key }.take(20)) {
        Column(Modifier.fillMaxWidth().clip(Shape).background(c.panel).border(1.dp, c.line, Shape).padding(14.dp), Arrangement.spacedBy(6.dp)) {
            Label(t.name, lines = 1)
            val done = if (t.incoming) "Saved in Download/mDesk" else "Sent"
            Readout(t.error ?: if (t.ended) done else "${if (t.incoming) "Receiving" else "Sending"} · ${(t.share * 100).toInt()}%")
            if (!t.ended) {
                Box(Modifier.fillMaxWidth().height(4.dp).background(c.line, Shape)) {
                    Box(Modifier.fillMaxWidth(t.share).height(4.dp).background(c.accent, Shape))
                }
            }
        }
    }
    if (transfers.isNotEmpty()) {
        Button(if (transfers.values.any { !it.ended }) "Cancel" else "Clear", quiet = true) { Desk.clear(device) }
    }
}
