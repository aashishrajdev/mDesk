package dev.mdesk

import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import kotlinx.coroutines.launch

/** Sends what was copied, from the button on the notification. Android lets only an app in front read it. */
class ClipActivity : Activity() {
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        if (!hasFocus || isFinishing) return
        val text = copied(this)
        val to = Desk.devices().filter { it.rtt != null }
        if (text == null || to.isEmpty()) {
            Toast.makeText(this, if (text == null) "There is no copied text." else "No computer is connected.", Toast.LENGTH_SHORT).show()
        } else {
            val app = applicationContext
            Desk.scope.launch {
                val sent = to.count { runCatching { Desk.send(it, Shared(emptyList(), text)) }.isSuccess }
                Toast.makeText(app, if (sent > 0) "Sent to ${to.first().name}." else "Not sent.", Toast.LENGTH_SHORT).show()
            }
        }
        finish()
    }
}

fun copied(context: Context): String? {
    val clip = context.getSystemService(ClipboardManager::class.java).primaryClip
    return clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()?.ifEmpty { null }
}
