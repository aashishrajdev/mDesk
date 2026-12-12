package dev.mdesk

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Environment
import android.provider.OpenableColumns
import android.provider.Settings
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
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
)

/** What the app knows about the other devices. Lives as long as the process, like the core. */
object Desk {
    val state = MutableStateFlow(State())
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var context: Context
    private val outdated = mutableSetOf<String>()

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
        Device(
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
                "text" -> return@launch copy(e.getString("text"))
                "outdated" -> outdated += fingerprint
                "connected" -> outdated -= fingerprint
                "paired" -> state.update { it.copy(paired = fingerprint) }
            }
            refresh()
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
        val copies = withContext(Dispatchers.IO) { shared.files.map(::copyOf) }
        val answer = JSONObject(Core.ask("sendFiles", "fingerprint" to device.fingerprint, "paths" to JSONArray(copies.map { it.path })))
        val ids = answer.getJSONArray("ids")
        copies.forEachIndexed { i, file -> sending[ids.getLong(i)] = file }
        // Small ones may be through already.
        state.value.transfers.filterValues { it.ended }.keys.forEach(::sent)
    }

    /** The copies that are still being sent, by transfer. */
    private val sending = mutableMapOf<Long, File>()

    private fun sent(id: Long) {
        sending.remove(id)?.parentFile?.deleteRecursively()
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
