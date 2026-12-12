package dev.mdesk

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.DigestInputStream
import java.security.MessageDigest
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** Fetches a newer mDesk from GitHub. Android only lets it in with the same signature as this one. */
object Updater {
    class Status(val text: String, val busy: Boolean = false)

    private const val LATEST = "https://api.github.com/repos/aashishrajdev/mDesk/releases/latest"
    val status = MutableStateFlow<Status?>(null)

    fun version(context: Context) = context.packageManager.getPackageInfo(context.packageName, 0).versionName

    fun start(context: Context) {
        val app = context.applicationContext
        status.value = Status("Looking…", true)
        Desk.scope.launch {
            try {
                val answer = withContext(Dispatchers.IO) { open(LATEST) { String(it.readBytes()) } }
                val found = Core.ask("update", "text" to answer)
                if (found == "null") {
                    status.value = Status("This is the newest version.")
                    return@launch
                }
                val update = JSONObject(found)
                val version = update.getString("version")
                if (!app.packageManager.canRequestPackageInstalls()) {
                    status.value = Status("mDesk $version is out. Let mDesk install apps, then come back and tap again.")
                    val page = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.fromParts("package", app.packageName, null))
                    app.startActivity(page.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                    return@launch
                }
                status.value = Status("Installing mDesk $version. It closes when it is ready: then open it again.", true)
                withContext(Dispatchers.IO) { install(app, update) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                status.value = Status(e.message?.replaceFirstChar(Char::uppercase) ?: "That didn't work.")
            }
        }
    }

    private fun <T> open(url: String, read: (InputStream) -> T): T {
        val connection = URL(url).openConnection() as HttpURLConnection
        connection.connectTimeout = 15_000
        connection.readTimeout = 30_000
        try {
            // GitHub explains a refusal in the same way as an answer.
            return (if (connection.responseCode < 400) connection.inputStream else connection.errorStream).use(read)
        } catch (e: java.io.IOException) {
            throw RuntimeException("GitHub can't be reached.", e)
        } finally {
            connection.disconnect()
        }
    }

    private fun install(context: Context, update: JSONObject) {
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setAppPackageName(context.packageName)
        if (Build.VERSION.SDK_INT >= 31) params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { session ->
                val sum = MessageDigest.getInstance("SHA-256")
                session.openWrite("mDesk", 0, -1).use { out ->
                    open(update.getString("url")) { DigestInputStream(it, sum).copyTo(out) }
                    session.fsync(out)
                }
                check(sum.digest().joinToString("") { "%02x".format(it) } == update.getString("sha256")) { "The download is damaged. Try again." }
                val answer = Intent(context, UpdateReceiver::class.java)
                // Android puts its answer into it.
                val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                session.commit(PendingIntent.getBroadcast(context, 0, answer, PendingIntent.FLAG_UPDATE_CURRENT or mutable).intentSender)
            }
        } catch (e: Exception) {
            val _ = runCatching { installer.abandonSession(id) }
            throw e
        }
    }
}

/** What Android says about the new version. Once that is in, this one is gone. */
class UpdateReceiver : BroadcastReceiver() {
    @Suppress("DEPRECATION") // the replacement needs Android 13
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_SUCCESS -> Unit
            PackageInstaller.STATUS_PENDING_USER_ACTION ->
                context.startActivity(intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) ?: return)
            else -> Updater.status.value = Updater.Status("Not installed: ${intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "Android said no"}")
        }
    }
}

/** Comes in from the left when the logo is tapped. */
@Composable
fun Menu(open: Boolean, close: () -> Unit) {
    val c = LocalColors.current
    val context = LocalContext.current
    val status by Updater.status.collectAsState()
    BackHandler(open, close)
    AnimatedVisibility(open, enter = fadeIn(), exit = fadeOut()) {
        // A tap next to it closes it. Screen readers use the button.
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.5f)).clickable(null, null, onClick = close).clearAndSetSemantics {})
    }
    AnimatedVisibility(open, enter = slideInHorizontally { -it }, exit = slideOutHorizontally { -it }) {
        Column(
            Modifier.width(300.dp).fillMaxHeight().background(c.panel).clickable(null, null) {}.safeDrawingPadding().padding(20.dp),
            Arrangement.spacedBy(16.dp),
        ) {
            Row(Modifier, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                Image(painterResource(R.drawable.logo), null, Modifier.size(40.dp))
                Column(Modifier.weight(1f)) {
                    Label("mDesk", size = 20.sp, bold = true)
                    Readout("Version ${Updater.version(context)}")
                }
            }
            Button("Check for updates", Modifier.fillMaxWidth(), primary = true, enabled = status?.busy != true) { Updater.start(context) }
            status?.let { Note(it.text) }
            val now = Desk.state.collectAsState().value.name
            var name by remember(now) { mutableStateOf(now) }
            Field("Name of this device", name, KeyboardOptions.Default) { name = it }
            Button("Save name", Modifier.fillMaxWidth(), enabled = name != now && name.isNotBlank()) {
                Desk.scope.launch { runCatching { Desk.rename(name) }.onFailure { Desk.say(it.message) } }
            }
            Button("Close", Modifier.fillMaxWidth(), quiet = true, onClick = close)
        }
    }
}
