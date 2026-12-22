package com.cfrd.server;

import java.nio.ByteBuffer;

public final class NativeServer {
    static {
        System.loadLibrary("cfrd_android_server");
    }

    public interface ServerCallback {
        void onServerStatus(boolean running, String statusText, String wsUrl);

        void onRemoteInput(int kind, float a, float b, int c, int d);

        String onReadClipboard();

        void onWriteClipboard(String text);
    }

    private NativeServer() {}

    public static native boolean nativeStartServer(
            String password,
            int port,
            String tunnelMode,
            String tunnelToken,
            String publicUrl,
            String cloudflaredPath,
            String homeDir,
            String deviceName,
            int initWidth,
            int initHeight,
            ServerCallback callback);

    public static native void nativePushFrameRgba(
            ByteBuffer rgbaBuffer,
            int width,
            int height,
            int rowStride);

    public static native void nativeStopServer();
}
