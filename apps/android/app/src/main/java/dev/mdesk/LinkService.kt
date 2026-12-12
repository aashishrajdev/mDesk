package dev.mdesk

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import kotlin.concurrent.thread

/** Keeps the links alive while the app is closed and the screen is off. */
class LinkService : Service() {
    private lateinit var multicast: WifiManager.MulticastLock

    override fun onCreate() {
        val channel = NotificationChannel("link", "Connection", NotificationManager.IMPORTANCE_LOW)
        channel.description = "Shown while mDesk keeps this device linked"
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val clip = PendingIntent.getActivity(
            this, 1, Intent(this, ClipActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = Notification.Builder(this, "link")
            .setSmallIcon(R.drawable.ic_link)
            .setContentTitle("mDesk is linked to your desk")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Send what I copied", clip).build())
            .build()
        startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        multicast = getSystemService(WifiManager::class.java).createMulticastLock("mdesk")
        multicast.acquire()
        thread { Desk.start(this) }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ScreenService.STOP) ScreenService.stop(this)
        return START_STICKY
    }

    override fun onDestroy() {
        multicast.release()
        thread { Core.stop() }
    }

    override fun onBind(intent: Intent?) = null

    companion object {
        /** Without this, Android 17 lets an app reach nothing on the local network. */
        fun allowed(context: Context) = Build.VERSION.SDK_INT < 37 ||
            context.checkSelfPermission(android.Manifest.permission.ACCESS_LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED

        fun start(context: Context) {
            if (allowed(context)) context.startForegroundService(Intent(context, LinkService::class.java))
        }
    }
}

/** Links again after the phone restarts, or mDesk is updated. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = LinkService.start(context)
}
