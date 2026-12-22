package com.cfrd.server;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.content.res.Configuration;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Environment;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.WindowManager;

import java.io.File;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.nio.ByteBuffer;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

public class ScreenCaptureService extends Service implements NativeServer.ServerCallback {
    private static final String TAG = "CFRD-Capture";
    private static final String CHANNEL_ID = "cfrd_server_channel";
    private static final int NOTIF_ID = 4401;
    private static final int MAX_CAPTURE_EDGE = 1280;
    private static final long MIN_FRAME_INTERVAL_MS = 30L; // ~33 FPS ceiling for smooth streaming & low heat

    public static final String ACTION_START = "com.cfrd.server.ACTION_START";
    public static final String ACTION_STOP = "com.cfrd.server.ACTION_STOP";

    public static final String EXTRA_RESULT_CODE = "result_code";
    public static final String EXTRA_RESULT_DATA = "result_data";
    public static final String EXTRA_PASSWORD = "password";
    public static final String EXTRA_PORT = "port";
    public static final String EXTRA_TUNNEL_MODE = "tunnel_mode";
    public static final String EXTRA_TUNNEL_TOKEN = "tunnel_token";
    public static final String EXTRA_PUBLIC_URL = "public_url";

    public interface StatusListener {
        void onStateChanged(boolean running, String statusText, String wsUrl, String tailscaleUrl, String lanUrl, String password);
    }

    private static volatile boolean sRunning = false;
    private static volatile String sStatusText = "";
    private static volatile String sWsUrl = "";

    private String tr(String idStr, String enStr, String zhStr) {
        String l = "id";
        try {
            l = getSharedPreferences(MainActivity.PREFS_NAME, MODE_PRIVATE).getString("language", "id");
        } catch (Exception ignored) {
        }
        if ("en".equals(l)) return enStr;
        if ("zh".equals(l)) return zhStr;
        return idStr;
    }
    private static volatile String sTailscaleUrl = "";
    private static volatile String sLanUrl = "";
    private static volatile String sPassword = "";
    private static volatile StatusListener sListener = null;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private MediaProjection mediaProjection;
    private VirtualDisplay virtualDisplay;
    private ImageReader imageReader;
    private HandlerThread captureThread;
    private Handler captureHandler;
    private PowerManager.WakeLock wakeLock;
    private int captureWidth = 720;
    private int captureHeight = 1280;
    private int captureDpi = 320;
    private long lastFramePushMs = 0L;

    public static void setStatusListener(StatusListener listener) {
        sListener = listener;
        if (listener != null) {
            listener.onStateChanged(sRunning, sStatusText, sWsUrl, sTailscaleUrl, sLanUrl, sPassword);
        }
    }

    public static boolean isRunning() {
        return sRunning;
    }

    public static boolean isTailscaleIpv4(Inet4Address addr) {
        byte[] b = addr.getAddress();
        if (b == null || b.length != 4) {
            return false;
        }
        int a = b[0] & 0xFF;
        int c = b[1] & 0xFF;
        return a == 100 && c >= 64 && c <= 127;
    }

    public static String getTailscaleIpv4Address() {
        try {
            List<NetworkInterface> ifaces = Collections.list(NetworkInterface.getNetworkInterfaces());
            for (NetworkInterface nif : ifaces) {
                if (!nif.isUp() || nif.isLoopback()) {
                    continue;
                }
                for (InetAddress addr : Collections.list(nif.getInetAddresses())) {
                    if (addr instanceof Inet4Address && isTailscaleIpv4((Inet4Address) addr)) {
                        return addr.getHostAddress();
                    }
                }
            }
        } catch (Exception e) {
            Log.w(TAG, "Failed to enumerate Tailscale IP: " + e.getMessage());
        }
        return "";
    }

    public static String getLocalIpv4Address() {
        String fallback = null;
        try {
            List<NetworkInterface> ifaces = Collections.list(NetworkInterface.getNetworkInterfaces());
            for (NetworkInterface nif : ifaces) {
                if (!nif.isUp() || nif.isLoopback() || nif.isVirtual()) {
                    continue;
                }
                String name = nif.getName().toLowerCase();
                if (name.startsWith("rmnet") || name.startsWith("dummy") || name.startsWith("tun")) {
                    continue;
                }
                for (InetAddress addr : Collections.list(nif.getInetAddresses())) {
                    if (addr instanceof Inet4Address && !addr.isLoopbackAddress() && !isTailscaleIpv4((Inet4Address) addr)) {
                        String ip = addr.getHostAddress();
                        if (name.startsWith("wlan") || name.startsWith("eth") || name.startsWith("ap")) {
                            return ip;
                        }
                        if (fallback == null) {
                            fallback = ip;
                        }
                    }
                }
            }
        } catch (Exception e) {
            Log.w(TAG, "Failed to enumerate local IP: " + e.getMessage());
        }
        return (fallback != null) ? fallback : "127.0.0.1";
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || ACTION_STOP.equals(intent.getAction())) {
            stopCaptureAndServer();
            stopSelf();
            return START_NOT_STICKY;
        }

        if (ACTION_START.equals(intent.getAction())) {
            int resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, 0);
            Intent resultData = intent.getParcelableExtra(EXTRA_RESULT_DATA);
            String password = intent.getStringExtra(EXTRA_PASSWORD);
            int port = intent.getIntExtra(EXTRA_PORT, 8443);
            String tunnelMode = intent.getStringExtra(EXTRA_TUNNEL_MODE);
            String tunnelToken = intent.getStringExtra(EXTRA_TUNNEL_TOKEN);
            String publicUrl = intent.getStringExtra(EXTRA_PUBLIC_URL);

            if (resultData == null) {
                publishState(false, tr(
                        "Izin rekam layar dibatalkan",
                        "Screen capture permission cancelled",
                        "屏幕录制权限已取消"), "", "", "", "");
                stopSelf();
                return START_NOT_STICKY;
            }

            if (password == null || password.isEmpty()) {
                password = "cfrd";
            }
            if (tunnelMode == null || tunnelMode.isEmpty()) {
                tunnelMode = "quick";
            }

            // CRITICAL Android 14+ rule: MUST call startForeground(..., MEDIA_PROJECTION)
            // BEFORE calling getMediaProjection(resultCode, resultData).
            createNotificationChannel();
            Notification notif = buildNotification(tr(
                    "Memulai server remote desktop...",
                    "Starting remote desktop server...",
                    "正在启动远程桌面服务器..."));
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
            } else {
                startForeground(NOTIF_ID, notif);
            }

            startCaptureAndServer(resultCode, resultData, password, port, tunnelMode, tunnelToken, publicUrl);
        }

        return START_NOT_STICKY;
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (mediaProjection != null && sRunning) {
            Log.i(TAG, "Configuration changed; recreating VirtualDisplay for new orientation");
            recreateVirtualDisplay();
        }
    }

    @Override
    public void onDestroy() {
        stopCaptureAndServer();
        super.onDestroy();
    }

    private void startCaptureAndServer(
            int resultCode,
            Intent resultData,
            String password,
            int port,
            String tunnelMode,
            String tunnelToken,
            String publicUrl) {
        stopCaptureResourcesOnly();

        acquireWakeLock();
        computeCaptureMetrics();

        MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(Context.MEDIA_PROJECTION_SERVICE);
        if (mpm == null) {
            publishState(false, tr(
                    "MediaProjection tidak tersedia di perangkat ini",
                    "MediaProjection is unavailable on this device",
                    "此设备不支持 MediaProjection"), "", "", "", "");
            stopSelf();
            return;
        }

        mediaProjection = mpm.getMediaProjection(resultCode, resultData);
        if (mediaProjection == null) {
            publishState(false, tr(
                    "Gagal mendapatkan izin MediaProjection",
                    "Failed to obtain MediaProjection permission",
                    "无法获取 MediaProjection 权限"), "", "", "", "");
            stopSelf();
            return;
        }

        // Android 14+ REQUIRES registering a callback BEFORE createVirtualDisplay()
        mediaProjection.registerCallback(new MediaProjection.Callback() {
            @Override
            public void onStop() {
                Log.i(TAG, "MediaProjection stopped by system/user");
                stopCaptureAndServer();
                stopSelf();
            }
        }, mainHandler);

        captureThread = new HandlerThread("cfrd-capture");
        captureThread.start();
        captureHandler = new Handler(captureThread.getLooper());

        sPassword = password;
        String tsIp = getTailscaleIpv4Address();
        sTailscaleUrl = tsIp.isEmpty() ? "" : ("ws://" + tsIp + ":" + port + "/ws");
        sLanUrl = "ws://" + getLocalIpv4Address() + ":" + port + "/ws";

        String cloudflaredPath = getApplicationInfo().nativeLibraryDir + "/libcloudflared.so";
        File cfFile = new File(cloudflaredPath);
        if (!cfFile.exists()) {
            Log.w(TAG, "libcloudflared.so not found at " + cloudflaredPath);
        }

        String homeDir = resolveWritableHomeDir();
        String deviceName = (Build.MANUFACTURER + " " + Build.MODEL).trim();

        boolean ok = NativeServer.nativeStartServer(
                password,
                port,
                tunnelMode,
                tunnelToken != null ? tunnelToken : "",
                publicUrl != null ? publicUrl : "",
                cloudflaredPath,
                homeDir,
                deviceName,
                captureWidth,
                captureHeight,
                this);

        if (!ok) {
            publishState(false, tr(
                    "Gagal menjalankan engine Rust server",
                    "Failed to start Rust server engine",
                    "启动 Rust 服务器引擎失败"), "", "", "", "");
            stopCaptureAndServer();
            stopSelf();
            return;
        }

        recreateVirtualDisplay();
    }

    private String resolveWritableHomeDir() {
        File dl = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
        if (dl != null && dl.exists() && dl.canRead()) {
            return dl.getAbsolutePath();
        }
        File ext = getExternalFilesDir(null);
        if (ext != null) {
            if (!ext.exists()) {
                ext.mkdirs();
            }
            return ext.getAbsolutePath();
        }
        return getFilesDir().getAbsolutePath();
    }

    private void computeCaptureMetrics() {
        WindowManager wm = (WindowManager) getSystemService(Context.WINDOW_SERVICE);
        int realW = 1080;
        int realH = 1920;
        int dpi = 320;
        if (wm != null) {
            DisplayMetrics dm = new DisplayMetrics();
            wm.getDefaultDisplay().getRealMetrics(dm);
            dpi = Math.max(120, dm.densityDpi);
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Rect bounds = wm.getMaximumWindowMetrics().getBounds();
                realW = Math.max(2, bounds.width());
                realH = Math.max(2, bounds.height());
            } else {
                realW = Math.max(2, dm.widthPixels);
                realH = Math.max(2, dm.heightPixels);
            }
        }
        int longEdge = Math.max(realW, realH);
        float scale = (longEdge > MAX_CAPTURE_EDGE) ? ((float) MAX_CAPTURE_EDGE / (float) longEdge) : 1.0f;
        int w = Math.max(2, Math.round(realW * scale)) & ~1;
        int h = Math.max(2, Math.round(realH * scale)) & ~1;
        captureWidth = w;
        captureHeight = h;
        captureDpi = dpi;
    }

    private void recreateVirtualDisplay() {
        if (mediaProjection == null || captureHandler == null) {
            return;
        }
        if (virtualDisplay != null) {
            virtualDisplay.release();
            virtualDisplay = null;
        }
        if (imageReader != null) {
            imageReader.setOnImageAvailableListener(null, null);
            imageReader.close();
            imageReader = null;
        }

        computeCaptureMetrics();
        final int w = captureWidth;
        final int h = captureHeight;

        imageReader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2);
        imageReader.setOnImageAvailableListener(new ImageReader.OnImageAvailableListener() {
            @Override
            public void onImageAvailable(ImageReader reader) {
                Image img = null;
                try {
                    img = reader.acquireLatestImage();
                    if (img == null) {
                        return;
                    }
                    long now = SystemClock.uptimeMillis();
                    if (now - lastFramePushMs < MIN_FRAME_INTERVAL_MS) {
                        return;
                    }
                    lastFramePushMs = now;
                    Image.Plane[] planes = img.getPlanes();
                    if (planes == null || planes.length == 0) {
                        return;
                    }
                    ByteBuffer buf = planes[0].getBuffer();
                    int rowStride = planes[0].getRowStride();
                    if (buf != null && buf.isDirect()) {
                        NativeServer.nativePushFrameRgba(buf, w, h, rowStride);
                    }
                } catch (Exception e) {
                    Log.w(TAG, "Frame capture error: " + e.getMessage());
                } finally {
                    if (img != null) {
                        img.close();
                    }
                }
            }
        }, captureHandler);

        virtualDisplay = mediaProjection.createVirtualDisplay(
                "CFRD-VirtualDisplay",
                w,
                h,
                captureDpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                imageReader.getSurface(),
                null,
                captureHandler);
        Log.i(TAG, "VirtualDisplay active: " + w + "x" + h + " @" + captureDpi + "dpi");
    }

    private void stopCaptureResourcesOnly() {
        if (virtualDisplay != null) {
            virtualDisplay.release();
            virtualDisplay = null;
        }
        if (imageReader != null) {
            imageReader.setOnImageAvailableListener(null, null);
            imageReader.close();
            imageReader = null;
        }
        if (mediaProjection != null) {
            try {
                mediaProjection.stop();
            } catch (Exception ignored) {
            }
            mediaProjection = null;
        }
        if (captureThread != null) {
            captureThread.quitSafely();
            captureThread = null;
            captureHandler = null;
        }
        releaseWakeLock();
    }

    private void stopCaptureAndServer() {
        NativeServer.nativeStopServer();
        stopCaptureResourcesOnly();
        publishState(false, tr(
                "Server dihentikan",
                "Server stopped",
                "服务器已停止"), "", sTailscaleUrl, "", sPassword);
    }

    private void acquireWakeLock() {
        try {
            PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
            if (pm != null && wakeLock == null) {
                wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "CFRD:ServerWakeLock");
                wakeLock.acquire();
            }
        } catch (Exception ignored) {
        }
    }

    private void releaseWakeLock() {
        try {
            if (wakeLock != null && wakeLock.isHeld()) {
                wakeLock.release();
            }
            wakeLock = null;
        } catch (Exception ignored) {
        }
    }

    private void createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL_ID,
                    "CFRD Remote Desktop Server",
                    NotificationManager.IMPORTANCE_LOW);
            ch.setDescription(tr(
                    "Notifikasi layanan berbagi layar & remote control CFRD",
                    "CFRD screen sharing & remote control service notification",
                    "CFRD 屏幕共享与远程控制服务通知"));
            NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (nm != null) {
                nm.createNotificationChannel(ch);
            }
        }
    }

    private Notification buildNotification(String text) {
        Intent openIntent = new Intent(this, MainActivity.class);
        openIntent.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        int pendingFlags = PendingIntent.FLAG_UPDATE_CURRENT
                | (Build.VERSION.SDK_INT >= 23 ? PendingIntent.FLAG_IMMUTABLE : 0);
        PendingIntent openPi = PendingIntent.getActivity(this, 1, openIntent, pendingFlags);

        Intent stopIntent = new Intent(this, ScreenCaptureService.class);
        stopIntent.setAction(ACTION_STOP);
        PendingIntent stopPi = PendingIntent.getService(this, 2, stopIntent, pendingFlags);

        Notification.Builder builder = (Build.VERSION.SDK_INT >= 26)
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);

        return builder
                .setContentTitle(tr("CFRD Server Aktif", "CFRD Server Running", "CFRD 服务器运行中"))
                .setContentText(text)
                .setSmallIcon(R.drawable.ic_launcher)
                .setContentIntent(openPi)
                .setOngoing(true)
                .addAction(new Notification.Action.Builder(
                        0, tr("Hentikan", "Stop", "停止"), stopPi).build())
                .build();
    }

    private void publishState(final boolean running, final String status, final String wsUrl,
                              final String tailscaleUrl, final String lanUrl, final String password) {
        sRunning = running;
        sStatusText = status;
        sWsUrl = wsUrl;
        sTailscaleUrl = tailscaleUrl;
        sLanUrl = lanUrl;
        sPassword = password;

        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                if (running) {
                    NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
                    if (nm != null) {
                        String summary = (wsUrl != null && !wsUrl.isEmpty())
                                ? wsUrl
                                : ((tailscaleUrl != null && !tailscaleUrl.isEmpty()) ? tailscaleUrl : status);
                        nm.notify(NOTIF_ID, buildNotification(summary));
                    }
                }
                StatusListener l = sListener;
                if (l != null) {
                    l.onStateChanged(running, status, wsUrl, tailscaleUrl, lanUrl, password);
                }
            }
        });
    }

    // === NativeServer.ServerCallback ===

    @Override
    public void onServerStatus(boolean running, String statusText, String wsUrl) {
        publishState(running, statusText, wsUrl != null ? wsUrl : "", sTailscaleUrl, sLanUrl, sPassword);
    }

    @Override
    public void onRemoteInput(int kind, float a, float b, int c, int d) {
        RemoteAccessibilityService.dispatchRemoteInput(kind, a, b, c, d);
    }

    @Override
    public String onReadClipboard() {
        final AtomicReference<String> out = new AtomicReference<>("");
        final CountDownLatch latch = new CountDownLatch(1);
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                try {
                    ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    if (cm != null && cm.hasPrimaryClip()) {
                        ClipData clip = cm.getPrimaryClip();
                        if (clip != null && clip.getItemCount() > 0) {
                            CharSequence cs = clip.getItemAt(0).coerceToText(ScreenCaptureService.this);
                            if (cs != null) {
                                out.set(cs.toString());
                            }
                        }
                    }
                } catch (Exception ignored) {
                } finally {
                    latch.countDown();
                }
            }
        });
        try {
            latch.await(500, TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {
        }
        return out.get();
    }

    @Override
    public void onWriteClipboard(final String text) {
        if (text == null) {
            return;
        }
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                try {
                    ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    if (cm != null) {
                        cm.setPrimaryClip(ClipData.newPlainText("CFRD Clipboard", text));
                    }
                } catch (Exception ignored) {
                }
            }
        });
    }
}
