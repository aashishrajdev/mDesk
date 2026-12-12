package dev.mdesk

import android.Manifest.permission.ACCESS_LOCAL_NETWORK
import android.Manifest.permission.POST_NOTIFICATIONS
import android.content.ClipboardManager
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
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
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
                while (true) {
                    Desk.refresh()
                    delay(2000)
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

@Composable
private fun App(blocked: Boolean) = CompositionLocalProvider(LocalColors provides colors()) {
    val state by Desk.state.collectAsState()
    // The fingerprint of a device, or "" to pair by address.
    var open by rememberSaveable { mutableStateOf<String?>(null) }
    LaunchedEffect(state.paired) {
        if (state.paired != null) {
            open = state.paired
            Desk.state.update { it.copy(paired = null) }
        }
    }
    val device = state.devices.find { it.fingerprint == open }
    val panel = open == "" || device != null
    BackHandler(panel || state.shared != null) {
        if (panel) open = null else Desk.state.update { it.copy(shared = null) }
    }
    val scope = rememberCoroutineScope()
    val tap: (Device) -> Unit = { d ->
        val shared = state.shared
        if (shared != null && d.rtt != null) {
            Desk.state.update { it.copy(shared = null) }
            Desk.scope.launch {
                runCatching { Desk.send(d, shared) }.onFailure { e -> Desk.state.update { it.copy(error = "Not sent: ${e.message}") } }
            }
        }
        open = d.fingerprint
    }
    BoxWithConstraints(Modifier.fillMaxSize().background(LocalColors.current.bg).safeDrawingPadding().imePadding()) {
        if (maxWidth >= 720.dp) {
            Row {
                Home(state, blocked, open, Modifier.weight(1f), tap) { open = "" }
                val line = LocalColors.current.line
                if (panel) {
                    Box(Modifier.width(1.dp).fillMaxHeight().background(line))
                    Panel(device, state, Modifier.width(380.dp).fillMaxHeight()) { open = null }
                }
            }
        } else if (panel) {
            Panel(device, state, Modifier.fillMaxSize()) { open = null }
        } else {
            Home(state, blocked, open, Modifier.fillMaxSize(), tap) { open = "" }
        }
    }
}

@Composable
private fun Home(state: State, blocked: Boolean, open: String?, modifier: Modifier, tap: (Device) -> Unit, byAddress: () -> Unit) {
    val c = LocalColors.current
    val context = LocalContext.current
    Column(modifier.dots(c.dot)) {
        Row(
            Modifier.fillMaxWidth().background(c.bg).drawBehind { drawRect(c.line, Offset(0f, size.height), Size(size.width, 1.dp.toPx())) }.padding(20.dp, 14.dp),
            Arrangement.spacedBy(10.dp),
            Alignment.CenterVertically,
        ) {
            Mark()
            Label("mDesk", size = 18.sp, bold = true)
        }
        LazyVerticalGrid(
            GridCells.Adaptive(150.dp),
            Modifier.weight(1f).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }) {
                Column(Modifier.padding(top = 20.dp, bottom = 4.dp), Arrangement.spacedBy(8.dp)) {
                    Label("Your desk", size = 30.sp, bold = true)
                    Label("Computers running mDesk on this network show up here. Tap one to pair it.", color = c.muted)
                    val shared = state.shared
                    if (shared != null) {
                        val what = if (shared.files.isEmpty()) "the text" else if (shared.files.size == 1) "1 file" else "${shared.files.size} files"
                        Note(if (state.devices.any { it.rtt != null }) "Tap a device to send it $what." else "No device is connected to send $what to.")
                    }
                    state.error?.let { Note(it) }
                    if (blocked) {
                        Note("Allow mDesk to reach nearby devices, or it can't find your computers.")
                        Button("Open settings", Modifier.fillMaxWidth()) {
                            context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
                        }
                    }
                }
            }
            item { Tile(state.name.ifEmpty { "This device" }, "android", "You are here", true, here = true) }
            items(state.devices, key = { it.fingerprint }) { d ->
                Tile(d.name, d.kind, detail(d, state), d.rtt != null, selected = d.fingerprint == open) { tap(d) }
            }
            item(span = { GridItemSpan(maxLineSpan) }) {
                Button("Pair by address", Modifier.padding(bottom = 20.dp), quiet = true, onClick = byAddress)
            }
        }
    }
}

private fun detail(d: Device, state: State): String {
    val running = state.transfers.values.filter { it.fingerprint == d.fingerprint && !it.ended }
    return when {
        d.outdated -> "Update mDesk"
        running.isNotEmpty() -> "${if (running.first().incoming) "Receiving" else "Sending"} ${running.size}"
        !d.paired -> "Nearby · tap to pair"
        d.rtt == null -> "Not connected"
        else -> ms(d.rtt)
    }
}

private fun ms(rtt: Double) = if (rtt < 1) "<1 ms" else "${Math.round(rtt)} ms"

@Composable
private fun Mark() = Image(painterResource(if (isSystemInDarkTheme()) R.drawable.mark else R.drawable.mark_light), null, Modifier.height(24.dp))

/** A device, or pairing with one. Fills the screen on a phone, and sits next to the desk on a tablet. */
@Composable
private fun Panel(device: Device?, state: State, modifier: Modifier, close: () -> Unit) {
    val c = LocalColors.current
    Column(
        modifier
            .background(c.panel)
            .verticalScroll(rememberScrollState())
            .padding(24.dp, 16.dp),
        Arrangement.spacedBy(16.dp),
    ) {
        Button("← Your desk", quiet = true, onClick = close)
        if (device?.paired == true) Paired(device, state) else Pair(device)
    }
}

@Composable
private fun Pair(device: Device?) {
    val c = LocalColors.current
    val scope = rememberCoroutineScope()
    var addr by rememberSaveable { mutableStateOf("") }
    var code by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    Readout("Pair")
    Label("Pair with ${device?.name ?: "a computer"}", size = 26.sp, bold = true)
    Label("On ${device?.name ?: "the computer"}, open mDesk and click Pair a device. Type the code it shows here.", color = c.muted)
    if (device?.outdated == true) Note("${device.name} runs another version of mDesk. Install the same one on both first.")
    if (device == null) {
        Label("The address is at the bottom of that panel, after This device.", color = c.muted, size = 14.sp)
        Field("Address", addr, KeyboardOptions(keyboardType = KeyboardType.Uri), "192.168.1.20") { addr = it }
    }
    Field("6-digit code", code, KeyboardOptions(keyboardType = KeyboardType.Number)) { new -> code = new.filter(Char::isDigit).take(6) }
    error?.let { Note(it) }
    val ready = code.length == 6 && (device != null || addr.isNotBlank())
    Button(if (busy) "Pairing…" else "Pair", Modifier.fillMaxWidth(), primary = true, enabled = !busy && ready) {
        busy = true
        error = null
        scope.launch {
            // Success opens the device's panel.
            runCatching { Desk.pair(device?.addr ?: addr, code) }.onFailure { e -> error = e.message?.replaceFirstChar(Char::uppercase) }
            busy = false
        }
    }
}

@Composable
private fun Paired(device: Device, state: State) {
    val c = LocalColors.current
    val context = LocalContext.current
    var error by remember(device.fingerprint) { mutableStateOf<String?>(null) }
    var unpairing by remember(device.fingerprint) { mutableStateOf(false) }
    fun run(work: suspend () -> Unit) {
        error = null
        // Goes on when the panel closes.
        Desk.scope.launch { runCatching { work() }.onFailure { e -> error = e.message?.replaceFirstChar(Char::uppercase) } }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { files ->
        if (files.isNotEmpty()) run { Desk.send(device, Shared(files, null)) }
    }
    val linked = device.rtt != null
    Readout(if (device.outdated) "Update mDesk on both devices" else if (linked) "Linked · ${ms(device.rtt)}" else "Not connected")
    Label(device.name, size = 26.sp, bold = true)
    Readout("${kindName(device.kind)} · ${device.addr}")
    Button("Send files", Modifier.fillMaxWidth(), primary = true, enabled = linked) { pick.launch(arrayOf("*/*")) }
    Button("Send what I copied", Modifier.fillMaxWidth(), enabled = linked) {
        val clip = context.getSystemService(ClipboardManager::class.java).primaryClip
        val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
        if (text.isNullOrEmpty()) error = "There is no copied text." else run { Desk.send(device, Shared(emptyList(), text)) }
    }
    Label("What you copy on ${device.name} is ready to paste here by itself.", color = c.muted, size = 14.sp)
    error?.let { Note(it) }
    val transfers = state.transfers.filterValues { it.fingerprint == device.fingerprint }
    for ((_, t) in transfers.entries.sortedByDescending { it.key }.take(20)) {
        Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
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
    Spacer(Modifier.height(8.dp))
    Button(if (unpairing) "Tap again to unpair" else "Unpair ${device.name}", quiet = true) {
        if (unpairing) run { Desk.unpair(device) } else unpairing = true
    }
}
