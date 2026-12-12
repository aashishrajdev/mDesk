package dev.mdesk

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** The mDesk core, written in Rust (apps/android/rust). Failures arrive as a RuntimeException. */
object Core {
    init {
        System.loadLibrary("mdesk_android")
    }

    @JvmStatic
    external fun start(dir: String, name: String, downloads: String)

    @JvmStatic
    external fun stop()

    @JvmStatic
    private external fun call(command: String, args: String): String

    /** Called by Rust, on a thread of its own. */
    @JvmStatic
    fun onEvent(json: String) = Desk.onEvent(JSONObject(json))

    suspend fun ask(command: String, vararg args: Pair<String, Any?>): String =
        withContext(Dispatchers.IO) { call(command, JSONObject(mapOf(*args)).toString()) }
}
