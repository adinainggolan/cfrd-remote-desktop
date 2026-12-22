package com.cfrd.server;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.util.Log;

public class BootReceiver extends BroadcastReceiver {
    private static final String TAG = "CFRD-Boot";
    private static final String CHANNEL_ID = "cfrd_boot_channel";
    private static final int BOOT_NOTIF_ID = 4409;

    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null) {
            return;
        }
        String action = intent.getAction();
        if (!Intent.ACTION_BOOT_COMPLETED.equals(action)
                && !Intent.ACTION_LOCKED_BOOT_COMPLETED.equals(action)) {
            return;
        }

        SharedPreferences prefs = context.getSharedPreferences(MainActivity.PREFS_NAME, Context.MODE_PRIVATE);
        boolean autoStart = prefs.getBoolean("auto_start_on_boot", false);
        if (!autoStart) {
            return;
        }

        String lang = prefs.getString("language", "id");
        String title;
        String body;
        if ("en".equals(lang)) {
            title = "CFRD Server — Auto-Start Ready";
            body = "Tap to approve Screen Capture and start CFRD Server automatically.";
        } else if ("zh".equals(lang)) {
            title = "CFRD 服务器 — 开机自启就绪";
            body = "点击授予屏幕共享权限并自动启动 CFRD 服务器。";
        } else {
            title = "CFRD Server — Siap Mulai Otomatis";
            body = "Ketuk untuk menyetujui izin layar & langsung menjalankan CFRD Server.";
        }

        try {
            NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
            if (nm == null) {
                return;
            }
            if (Build.VERSION.SDK_INT >= 26) {
                NotificationChannel ch = new NotificationChannel(
                        CHANNEL_ID,
                        "CFRD Auto-Start",
                        NotificationManager.IMPORTANCE_HIGH);
                nm.createNotificationChannel(ch);
            }

            Intent launch = new Intent(context, MainActivity.class);
            launch.putExtra(MainActivity.EXTRA_AUTO_START, true);
            launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
            int flags = PendingIntent.FLAG_UPDATE_CURRENT
                    | (Build.VERSION.SDK_INT >= 23 ? PendingIntent.FLAG_IMMUTABLE : 0);
            PendingIntent pi = PendingIntent.getActivity(context, 44, launch, flags);

            Notification.Builder b = (Build.VERSION.SDK_INT >= 26)
                    ? new Notification.Builder(context, CHANNEL_ID)
                    : new Notification.Builder(context);

            Notification notif = b
                    .setContentTitle(title)
                    .setContentText(body)
                    .setSmallIcon(R.drawable.ic_launcher)
                    .setContentIntent(pi)
                    .setAutoCancel(true)
                    .build();
            nm.notify(BOOT_NOTIF_ID, notif);
            Log.i(TAG, "Posted CFRD auto-start boot notification");
        } catch (Exception e) {
            Log.w(TAG, "BootReceiver notification failed: " + e.getMessage());
        }
    }
}
