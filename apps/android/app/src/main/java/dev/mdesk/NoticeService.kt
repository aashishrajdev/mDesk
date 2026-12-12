package dev.mdesk

import android.app.Notification
import android.app.NotificationManager
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import java.io.ByteArrayOutputStream
import org.json.JSONArray
import org.json.JSONObject

private const val LOGO = 96 // pixels

/** Hears the notifications of this phone, once the user allowed that in the settings. */
class NoticeService : NotificationListenerService() {
    /** What each one said last: apps post the same one again and again. */
    private val said = mutableMapOf<String, String>()
    private val icons = mutableMapOf<String, JSONArray>()

    override fun onListenerConnected() {
        instance = this
        Desk.devices().forEach { sendAll(it.fingerprint) }
        Desk.refresh()
    }

    override fun onListenerDisconnected() {
        instance = null
        Desk.refresh()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        val (title, text) = words(sbn) ?: return
        val before = said.put(sbn.key, "$title\n$text")
        if (before == "$title\n$text") return
        // What makes no sound here doesn't pop up there either. It's still in the list.
        val again = before != null && sbn.notification.flags and Notification.FLAG_ONLY_ALERT_ONCE != 0
        Desk.notice(json(sbn, title, text, fresh = !again && importance(sbn) >= NotificationManager.IMPORTANCE_DEFAULT))
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification) {
        if (said.remove(sbn.key) != null) Desk.noticeGone(sbn.key)
    }

    /** For a computer that just connected. */
    fun sendAll(fingerprint: String) {
        for (sbn in runCatching { activeNotifications }.getOrNull().orEmpty()) {
            val (title, text) = words(sbn) ?: continue
            said[sbn.key] = "$title\n$text"
            Desk.notice(json(sbn, title, text, fresh = false), fingerprint)
        }
    }

    private fun importance(sbn: StatusBarNotification): Int {
        val ranking = Ranking()
        return if (currentRanking?.getRanking(sbn.key, ranking) == true) ranking.importance else NotificationManager.IMPORTANCE_DEFAULT
    }

    /** Title and text, or null for what is no news: music, anything with a progress bar, groups and our own. */
    private fun words(sbn: StatusBarNotification): Pair<String, String>? {
        val n = sbn.notification
        if (sbn.packageName == packageName || sbn.isOngoing || n.flags and Notification.FLAG_GROUP_SUMMARY != 0) return null
        if (n.extras.getInt(Notification.EXTRA_PROGRESS_MAX) > 0 || n.extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE)) return null
        if (n.category == Notification.CATEGORY_PROGRESS || importance(sbn) <= NotificationManager.IMPORTANCE_MIN) return null
        fun extra(key: String) = n.extras.getCharSequence(key)?.toString()?.trim().orEmpty().take(1000)
        val text = extra(Notification.EXTRA_BIG_TEXT).ifEmpty { extra(Notification.EXTRA_TEXT) }
        return (extra(Notification.EXTRA_TITLE) to text).takeUnless { it.first.isEmpty() && it.second.isEmpty() }
    }

    private fun json(sbn: StatusBarNotification, title: String, text: String, fresh: Boolean) = JSONObject(
        mapOf(
            "key" to sbn.key,
            "app" to runCatching { packageManager.getApplicationLabel(packageManager.getApplicationInfo(sbn.packageName, 0)).toString() }.getOrDefault(sbn.packageName),
            "title" to title,
            "text" to text,
            "time" to sbn.postTime,
            "reply" to (answerOf(sbn.notification) != null),
            "fresh" to fresh,
        ),
    ).put("icon", icons.getOrPut(sbn.packageName) { icon(sbn.packageName) })

    private fun icon(app: String): JSONArray {
        val drawable = runCatching { packageManager.getApplicationIcon(app) }.getOrNull() ?: return JSONArray()
        val bitmap = Bitmap.createBitmap(LOGO, LOGO, Bitmap.Config.ARGB_8888)
        drawable.setBounds(0, 0, LOGO, LOGO)
        drawable.draw(Canvas(bitmap))
        val png = ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
        return JSONArray(png.map { it.toInt() and 255 })
    }

    private fun answerOf(n: Notification) = n.actions?.firstOrNull { a -> a.remoteInputs?.any { it.allowFreeFormInput } == true }

    /** Answers a notification the way its own Reply button does. Without text it is swiped away. */
    fun answer(key: String, text: String?) {
        if (text == null) return cancelNotification(key)
        val n = activeNotifications.find { it.key == key }?.notification ?: error("That notification is gone, so the answer was not sent.")
        val action = answerOf(n) ?: error("That notification can't be answered.")
        val field = action.remoteInputs.first { it.allowFreeFormInput }
        val intent = Intent()
        RemoteInput.addResultsToIntent(action.remoteInputs, intent, Bundle().apply { putCharSequence(field.resultKey, text) })
        action.actionIntent.send(this, 0, intent)
    }

    companion object {
        var instance: NoticeService? = null
            private set

        fun component(context: Context) = ComponentName(context, NoticeService::class.java)

        fun allowed(context: Context) =
            context.getSystemService(NotificationManager::class.java).isNotificationListenerAccessGranted(component(context))
    }
}
