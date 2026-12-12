package dev.mdesk

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.hardware.display.DisplayManager
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Environment
import android.os.PowerManager
import android.provider.OpenableColumns
import android.provider.Settings
import android.view.Display
import androidx.compose.ui.unit.IntSize
import java.io.File
import java.util.UUID
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

data class Device(
    val name: String,
    val kind: String,
    val fingerprint: String,
    val addr: String,
    val paired: Boolean,
    /** Milliseconds to it and back. Null while it is not connected. */
    val rtt: Double? = null,
    val outdated: Boolean = false,
    /** What the user switched on for it. */
    val clipboard: Boolean = true,
    val notices: Boolean = true,
    val touch: Boolean = true,
)

data class Transfer(
    val fingerprint: String,
    val name: String,
    val incoming: Boolean,
    val share: Float,
    val ended: Boolean = false,
    val error: String? = null,
)

/** Something from another app's share sheet, waiting for a tap on a device. */
data class Shared(val files: List<Uri>, val text: String?)

data class State(
    val name: String = "",
    val devices: List<Device> = emptyList(),
    val transfers: Map<Long, Transfer> = emptyMap(),
    val shared: Shared? = null,
    /** Fingerprint of a device that was just paired, so its panel opens. */
    val paired: String? = null,
    val error: String? = null,
    /** The computer that sees this screen now. */
    val showing: String? = null,
    /** Computers whose system doesn't let mDesk click and type yet. */
    val blocked: Set<String> = emptySet(),
    /** The computer that this device is an extra screen for. */
    val extending: String? = null,
    /** How many pixels its picture has. Null until there is one. */
    val picture: IntSize? = null,
    /** Why there is none. */
    val refused: String? = null,
)

/** What the app knows about the other devices. Lives as long as the process, like the core. */
object Desk {
    val state = MutableStateFlow(State())
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var context: Context
    private val outdated = mutableSetOf<String>()

    /** Whether the app is in front. */
    var visible = false

    fun devices() = state.value.devices.filter { it.paired }

    fun say(error: String?) = state.update { it.copy(error = error) }

    fun showing(to: String?) = state.update { it.copy(showing = to) }

    fun extending(to: String?) = state.update { it.copy(extending = to, refused = null) }

    fun picture(size: IntSize?) = state.update { it.copy(picture = size) }

    fun refused(why: String?) = state.update { it.copy(refused = why) }

    /** Asks a computer for an extra screen of this many pixels, and for what it plays. Again for a key picture, null to stop. */
    suspend fun extend(device: Device, size: IntSize?, sound: Boolean = false) {
        val (width, height) = (size?.width ?: 0) to (size?.height ?: 0)
        val display = context.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
        val rate = if (saving()) 60 else display.supportedModes.maxOf { it.refreshRate }.roundToInt()
        // Not connected: it has none by now, and gets asked again.
        val _ = runCatching {
            Core.ask("extend", "fingerprint" to device.fingerprint, "width" to width, "height" to height, "rate" to rate.coerceAtMost(240), "sound" to sound)
        }
    }

    /** What other devices call this one. */
    suspend fun rename(name: String) {
        Core.ask("rename", "text" to name)
        refresh()
    }

    /** The user wants the battery to last. */
    fun saving() = context.getSystemService(PowerManager::class.java).isPowerSaveMode

    fun stopExtra(device: Device) = scope.launch { extend(device, null) }

    private fun settings() = context.getSharedPreferences("devices", Context.MODE_PRIVATE)

    /** Everything is on until the user switches it off for a computer. */
    fun switch(device: Device, what: String, on: Boolean) {
        settings().edit().putBoolean("$what:${device.fingerprint}", on).apply()
        scope.launch {
            refresh().join() // what follows looks at the switches
            if (what == "notices" && on) NoticeService.instance?.sendAll(device.fingerprint)
            if (what == "touch") place(device.fingerprint)
        }
    }

    /** Not on the main thread: it makes a key on the first run. */
    fun start(context: Context) {
        this.context = context.applicationContext
        val name = Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME) ?: android.os.Build.MODEL
        val downloads = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        try {
            outgoing().deleteRecursively() // copies that a crash left behind
            Core.start(context.filesDir.path, name, File(downloads, "mDesk").path)
            state.update { it.copy(error = null) }
        } catch (e: RuntimeException) {
            state.update { it.copy(error = "mDesk can't start: ${e.message}") }
        }
        refresh()
    }

    fun refresh() = scope.launch {
        val json = runCatching { JSONObject(Core.ask("devices")) }.getOrNull() ?: return@launch
        val devices = devices(json.getJSONArray("peers"), true) + devices(json.getJSONArray("nearby"), false)
        state.update { it.copy(name = json.getString("name"), devices = devices) }
    }

    private fun devices(list: JSONArray, paired: Boolean) = List(list.length()) { i ->
        val d = list.getJSONObject(i)
        val on = { what: String -> settings().getBoolean("$what:${d.getString("fingerprint")}", true) }
        Device(
            clipboard = on("clipboard"),
            notices = on("notices"),
            touch = on("touch"),
            name = d.getString("name"),
            kind = d.getString("kind"),
            fingerprint = d.getString("fingerprint"),
            addr = d.getString("addr"),
            paired = paired,
            rtt = d.optDouble("rtt").takeUnless { it.isNaN() },
            outdated = d.optBoolean("outdated") || d.getString("fingerprint") in outdated,
        )
    }

    /** From the core, on one of its threads. */
    fun onEvent(e: JSONObject) {
        scope.launch {
            val fingerprint = e.optString("fingerprint")
            when (e.getString("type")) {
                "progress" -> return@launch progress(e)
                "ended" -> return@launch ended(e)
                "text" -> return@launch if (known(fingerprint)?.clipboard == true) copy(e.getString("text")) else Unit
                "answer" -> return@launch answer(e)
                "mirror" -> return@launch mirror(fingerprint, e.getBoolean("on"), e.getBoolean("sound"))
                "touch" -> return@launch if (state.value.showing == fingerprint && known(fingerprint)?.touch == true) {
                    TouchService.instance?.touch(e.get("touch")) ?: say("Your computer can't tap here yet. ${TouchService.help(context)}")
                } else Unit
                "input" -> return@launch TouchService.instance?.mouse?.on(e.optJSONObject("input").takeIf { known(fingerprint)?.touch == true }) ?: Unit
                "blocked" -> return@launch blocked(fingerprint)
                "noScreen" -> return@launch if (state.value.extending == fingerprint) refused(e.getString("why")) else Unit
                "outdated" -> outdated += fingerprint
                "connected" -> {
                    outdated -= fingerprint
                    refresh().join() // it may be new, and its switches decide what it gets
                    NoticeService.instance?.sendAll(fingerprint)
                    place(fingerprint)
                }
                "unpaired" -> {
                    settings().edit().apply { for (what in listOf("clipboard", "notices", "touch")) remove("$what:$fingerprint") }.apply()
                    if (state.value.extending == fingerprint) extending(null)
                }
                "paired" -> state.update { it.copy(paired = fingerprint) }
            }
            refresh()
        }
    }

    private fun known(fingerprint: String) = devices().find { it.fingerprint == fingerprint }

    private fun answer(e: JSONObject) {
        if (known(e.getString("fingerprint"))?.notices != true) return
        val text = if (e.isNull("text")) null else e.getString("text")
        runCatching { NoticeService.instance?.answer(e.getString("key"), text) }.onFailure { say(it.message) }
    }

    private fun mirror(fingerprint: String, on: Boolean, sound: Boolean) {
        val device = known(fingerprint) ?: return
        val showing = state.value.showing == fingerprint
        when {
            !on -> if (showing) ScreenService.stop(context)
            showing && (!sound || Listener.allowed(context)) -> ScreenService.instance?.run { refresh(); sound(sound) }
            else -> ScreenService.ask(context, device, sound)
        }
    }

    /** To one computer, or to all that want it. */
    fun notice(notice: JSONObject, only: String? = null) = tell(only) {
        if (it.notices) Core.ask("notice", "fingerprint" to it.fingerprint, "notice" to notice)
    }

    fun noticeGone(key: String) = tell(null) { if (it.notices) Core.ask("noticeGone", "fingerprint" to it.fingerprint, "key" to key) }

    /** Tells computers how big this screen is, so that their mouse can come over. An empty one if it can't. */
    fun place(only: String? = null) = tell(only) {
        val size = if (it.touch) TouchService.instance?.mouse?.size() else null
        Core.ask("screen", "fingerprint" to it.fingerprint, "width" to (size?.x ?: 0f), "height" to (size?.y ?: 0f))
    }

    private fun tell(only: String?, send: suspend (Device) -> Unit) {
        for (d in devices()) {
            if (d.rtt == null || (only != null && only != d.fingerprint)) continue
            scope.launch { val _ = runCatching { send(d) } } // gone meanwhile: it hears all of it when it is back
        }
    }

    private var unblock: Job? = null

    /** The computer says it again while fingers move, so silence means that it works now. */
    private fun blocked(fingerprint: String) {
        state.update { it.copy(blocked = it.blocked + fingerprint) }
        unblock?.cancel()
        unblock = scope.launch {
            delay(8000)
            state.update { it.copy(blocked = emptySet()) }
        }
    }

    private val acts = ArrayDeque<JSONObject>()
    private var sending = false

    /** Passes on what fingers do on the trackpad. One message at a time keeps the order, and what
        happens meanwhile goes together in the next. */
    fun act(to: Device, act: JSONObject?) {
        val last = acts.lastOrNull()
        val same = act?.keys()?.next()?.takeIf { last?.has(it) == true }
        when (same) {
            "text" -> last!!.put("text", last.getString("text") + act.getString("text"))
            "at" -> last!!.put("at", act.getJSONArray("at"))
            "move", "scroll" -> {
                val (sum, more) = last!!.getJSONArray(same) to act.getJSONArray(same)
                if (same == "move") for (i in 0..1) sum.put(i, sum.getDouble(i) + more.getDouble(i))
                else for (i in 0..1) sum.put(i, sum.getInt(i) + more.getInt(i))
            }
            else -> act?.let(acts::add)
        }
        if (sending) return
        sending = true
        scope.launch {
            do {
                val batch = JSONArray(acts)
                acts.clear()
                // Late clicks would land anywhere, so what can't be sent is dropped.
                runCatching { Core.ask("acts", "fingerprint" to to.fingerprint, "acts" to batch) }.onFailure { acts.clear() }
            } while (acts.isNotEmpty())
            sending = false
        }
    }

    private fun copy(text: String) {
        val clipboard = context.getSystemService(ClipboardManager::class.java)
        try {
            clipboard.setPrimaryClip(ClipData.newPlainText("mDesk", text))
        } catch (e: RuntimeException) {
            // The system refuses very long texts.
            state.update { it.copy(error = "A copied text was too long for this phone.") }
        }
    }

    private fun progress(e: JSONObject) {
        val total = e.getLong("total")
        val transfer = Transfer(
            fingerprint = e.getString("fingerprint"),
            name = e.getString("name"),
            incoming = e.getBoolean("incoming"),
            share = if (total == 0L) 0f else e.getLong("done").toFloat() / total,
        )
        state.update { it.copy(transfers = it.transfers + (e.getLong("id") to transfer)) }
    }

    private fun ended(e: JSONObject) {
        val id = e.getLong("id")
        val error = e.optString("error").ifEmpty { null }
        val path = e.optString("path")
        val transfer = state.value.transfers[id]
        if (transfer?.incoming == true && error == null) {
            // Makes it show up in the gallery and in other apps.
            MediaScannerConnection.scanFile(context, arrayOf(path), null, null)
        }
        state.update { s ->
            val ended = transfer?.copy(ended = true, error = error, share = 1f) ?: return@update s
            s.copy(transfers = s.transfers + (id to ended))
        }
        sent(id)
    }

    suspend fun pair(addr: String, code: String) {
        Core.ask("pair", "addr" to addr, "code" to code)
        refresh()
    }

    suspend fun unpair(device: Device) {
        Core.ask("unpair", "fingerprint" to device.fingerprint)
        refresh()
    }

    suspend fun send(device: Device, shared: Shared) {
        shared.text?.let { Core.ask("sendText", "fingerprint" to device.fingerprint, "text" to it) }
        if (shared.files.isEmpty()) return
        val files = withContext(Dispatchers.IO) { shared.files.map(::copyOf) }
        val answer = JSONObject(Core.ask("sendFiles", "fingerprint" to device.fingerprint, "paths" to JSONArray(files.map { it.path })))
        val ids = answer.getJSONArray("ids")
        files.forEachIndexed { i, file -> copies[ids.getLong(i)] = file }
        // Small ones may be through already.
        state.value.transfers.filterValues { it.ended }.keys.forEach(::sent)
    }

    /** The copies that are still being sent, by transfer. */
    private val copies = mutableMapOf<Long, File>()

    private fun sent(id: Long) {
        copies.remove(id)?.parentFile?.deleteRecursively()
    }

    private fun outgoing() = File(context.cacheDir, "outgoing")

    // shortcut: copies every file before sending, which takes its size in free space; let the core read
    // from a file descriptor when someone sends big videos.
    private fun copyOf(uri: Uri): File {
        val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }
        // Another app chose this name. Only its last part counts, and in a folder of its own.
        val safe = File(name ?: "file").name.takeUnless { it.isBlank() || it == "." || it == ".." } ?: "file"
        val copy = File(File(outgoing(), UUID.randomUUID().toString()).apply { mkdirs() }, safe)
        val input = context.contentResolver.openInputStream(uri) ?: error("$safe can't be read")
        input.use { from -> copy.outputStream().use { from.copyTo(it) } }
        return copy
    }

    fun clear(device: Device) {
        val mine = state.value.transfers.filterValues { it.fingerprint == device.fingerprint }
        scope.launch { mine.filterValues { !it.ended }.keys.forEach { Core.ask("cancel", "id" to it) } }
        state.update { s -> s.copy(transfers = s.transfers - mine.filterValues { it.ended }.keys) }
    }
}
