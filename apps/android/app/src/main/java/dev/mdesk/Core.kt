package dev.mdesk

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** The mDesk core, written in Rust (crates/phone). Failures arrive as a RuntimeException. */
object Core {
    init {
        System.loadLibrary("mdesk_phone")
    }

    @JvmStatic
    external fun start(dir: String, name: String, downloads: String)

    @JvmStatic
    external fun stop()

    @JvmStatic
    private external fun call(command: String, args: String): String

    /** Sends a frame of this screen: 1 is fine, 0 asks for a key picture, -1 means that nobody watches. */
    @JvmStatic
    external fun picture(data: ByteArray, width: Int, height: Int, key: Boolean, time: Long): Int

    /** The text of a QR code in a camera picture. */
    @JvmStatic
    external fun qr(luma: ByteArray, stride: Int, width: Int, height: Int): String?

    /** Called by Rust, on a thread of its own. */
    @JvmStatic
    fun onEvent(json: String) = Desk.onEvent(JSONObject(json))

    /** Called by Rust with the pictures of a computer's extra screen, and null when they end. */
    @JvmStatic
    fun onPicture(data: ByteArray?, width: Int, height: Int, key: Boolean) = Player.show(data, width, height, key)

    suspend fun ask(command: String, vararg args: Pair<String, Any?>): String =
        withContext(Dispatchers.IO) { call(command, JSONObject(mapOf(*args)).toString()) }
}
