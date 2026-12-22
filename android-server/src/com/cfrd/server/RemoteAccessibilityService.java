package com.cfrd.server;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.Context;
import android.graphics.Path;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;

public class RemoteAccessibilityService extends AccessibilityService {
    private static final String TAG = "CFRD-A11y";
    private static volatile RemoteAccessibilityService instance;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());

    private float curX = 0.5f;
    private float curY = 0.5f;
    private boolean leftDown = false;
    private float downPx = 0f;
    private float downPy = 0f;
    private float lastPathPx = 0f;
    private float lastPathPy = 0f;
    private long downTimeMs = 0L;
    private Path dragPath = null;
    private int dragPoints = 0;

    private float scrollAccumX = 0f;
    private float scrollAccumY = 0f;
    private boolean scrollPending = false;

    private boolean shiftDown = false;
    private boolean ctrlDown = false;
    private boolean altDown = false;

    private final Runnable flushScrollRunnable = new Runnable() {
        @Override
        public void run() {
            scrollPending = false;
            float dx = scrollAccumX;
            float dy = scrollAccumY;
            scrollAccumX = 0f;
            scrollAccumY = 0f;
            performScrollGesture(dx, dy);
        }
    };

    @Override
    protected void onServiceConnected() {
        super.onServiceConnected();
        instance = this;
        Log.i(TAG, "RemoteAccessibilityService connected");
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        // No-op: service is driven by incoming remote input events.
    }

    @Override
    public void onInterrupt() {
        resetInputState();
    }

    @Override
    public void onDestroy() {
        if (instance == this) {
            instance = null;
        }
        resetInputState();
        super.onDestroy();
    }

    public static boolean isServiceActive(Context ctx) {
        if (instance != null) {
            return true;
        }
        try {
            String enabled = Settings.Secure.getString(
                    ctx.getContentResolver(),
                    Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES);
            if (enabled == null) {
                return false;
            }
            String fullName = ctx.getPackageName() + "/" + RemoteAccessibilityService.class.getName();
            String shortName = ctx.getPackageName() + "/." + RemoteAccessibilityService.class.getSimpleName();
            return enabled.contains(fullName) || enabled.contains(shortName);
        } catch (Exception e) {
            return false;
        }
    }

    public static void dispatchRemoteInput(final int kind, final float a, final float b, final int c, final int d) {
        final RemoteAccessibilityService svc = instance;
        if (svc == null) {
            return;
        }
        svc.mainHandler.post(new Runnable() {
            @Override
            public void run() {
                svc.handleInputOnMain(kind, a, b, c, d);
            }
        });
    }

    private void resetInputState() {
        leftDown = false;
        dragPath = null;
        dragPoints = 0;
        shiftDown = false;
        ctrlDown = false;
        altDown = false;
        scrollAccumX = 0f;
        scrollAccumY = 0f;
        scrollPending = false;
        mainHandler.removeCallbacks(flushScrollRunnable);
    }

    private int[] getScreenSizePx() {
        WindowManager wm = (WindowManager) getSystemService(Context.WINDOW_SERVICE);
        if (wm != null) {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Rect bounds = wm.getMaximumWindowMetrics().getBounds();
                return new int[] { Math.max(1, bounds.width()), Math.max(1, bounds.height()) };
            } else {
                DisplayMetrics dm = new DisplayMetrics();
                wm.getDefaultDisplay().getRealMetrics(dm);
                return new int[] { Math.max(1, dm.widthPixels), Math.max(1, dm.heightPixels) };
            }
        }
        DisplayMetrics dm = getResources().getDisplayMetrics();
        return new int[] { Math.max(1, dm.widthPixels), Math.max(1, dm.heightPixels) };
    }

    private float clamp(float v, float lo, float hi) {
        return Math.max(lo, Math.min(hi, v));
    }

    private void handleInputOnMain(int kind, float a, float b, int c, int d) {
        int[] sz = getScreenSizePx();
        float screenW = sz[0];
        float screenH = sz[1];

        switch (kind) {
            case 1: { // MouseMove(x, y)
                curX = clamp(a, 0f, 1f);
                curY = clamp(b, 0f, 1f);
                if (leftDown && dragPath != null) {
                    float px = clamp(curX * screenW, 1f, screenW - 2f);
                    float py = clamp(curY * screenH, 1f, screenH - 2f);
                    float distSq = (px - lastPathPx) * (px - lastPathPx)
                            + (py - lastPathPy) * (py - lastPathPy);
                    if (distSq >= 16f && dragPoints < 120) {
                        dragPath.lineTo(px, py);
                        lastPathPx = px;
                        lastPathPy = py;
                        dragPoints++;
                    }
                }
                break;
            }
            case 2: { // MouseButton(btn_code, pressed)
                boolean pressed = (d != 0);
                if (c == 1) { // Left button -> Tap / Long-press / Swipe drag
                    float px = clamp(curX * screenW, 1f, screenW - 2f);
                    float py = clamp(curY * screenH, 1f, screenH - 2f);
                    if (pressed) {
                        leftDown = true;
                        downPx = px;
                        downPy = py;
                        lastPathPx = px;
                        lastPathPy = py;
                        downTimeMs = SystemClock.uptimeMillis();
                        dragPath = new Path();
                        dragPath.moveTo(px, py);
                        dragPoints = 1;
                    } else if (leftDown) {
                        leftDown = false;
                        long elapsed = Math.max(40L, SystemClock.uptimeMillis() - downTimeMs);
                        float dx = px - downPx;
                        float dy = py - downPy;
                        float dist = (float) Math.hypot(dx, dy);

                        Path strokePath;
                        long durationMs;
                        if (dist < 18f) {
                            strokePath = new Path();
                            strokePath.moveTo(downPx, downPy);
                            durationMs = Math.max(45L, Math.min(900L, elapsed));
                        } else {
                            strokePath = (dragPath != null) ? dragPath : new Path();
                            if (dragPath == null) {
                                strokePath.moveTo(downPx, downPy);
                            }
                            strokePath.lineTo(px, py);
                            durationMs = Math.max(120L, Math.min(1200L, elapsed));
                        }
                        dragPath = null;
                        dispatchStroke(strokePath, durationMs);
                    }
                } else if (!pressed) {
                    if (c == 2) { // Right click -> Android Back
                        performGlobalAction(GLOBAL_ACTION_BACK);
                    } else if (c == 3) { // Middle click -> Android Home
                        performGlobalAction(GLOBAL_ACTION_HOME);
                    } else if (c == 4) { // Mouse Back -> Recents
                        performGlobalAction(GLOBAL_ACTION_RECENTS);
                    } else if (c == 5) { // Mouse Forward -> Notifications shade
                        performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS);
                    }
                }
                break;
            }
            case 3: { // MouseScroll(delta_x, delta_y)
                scrollAccumX += a;
                scrollAccumY += b;
                if (!scrollPending) {
                    scrollPending = true;
                    mainHandler.postDelayed(flushScrollRunnable, 55L);
                }
                break;
            }
            case 4: { // Key(x11_keysym, pressed)
                handleKeyEvent(c, d != 0);
                break;
            }
            case 5: { // ReleaseAllKeys
                resetInputState();
                break;
            }
            default:
                break;
        }
    }

    private void performScrollGesture(float dx, float dy) {
        if (Math.abs(dx) < 0.01f && Math.abs(dy) < 0.01f) {
            return;
        }
        int[] sz = getScreenSizePx();
        float screenW = sz[0];
        float screenH = sz[1];
        float cx = clamp(curX * screenW, screenW * 0.15f, screenW * 0.85f);
        float cy = clamp(curY * screenH, screenH * 0.2f, screenH * 0.8f);

        // Positive wheel dy scrolls content UP (finger swipes DOWN); negative dy scrolls DOWN (finger swipes UP).
        float stepY = clamp(dy * (screenH * 0.09f), -screenH * 0.35f, screenH * 0.35f);
        float stepX = clamp(dx * (screenW * 0.09f), -screenW * 0.35f, screenW * 0.35f);
        if (Math.abs(stepY) < 40f && Math.abs(dy) >= 0.01f) {
            stepY = Math.copySign(Math.min(180f, screenH * 0.14f), dy);
        }

        float endX = clamp(cx + stepX, 10f, screenW - 10f);
        float endY = clamp(cy + stepY, 10f, screenH - 10f);
        if (Math.hypot(endX - cx, endY - cy) < 10f) {
            return;
        }

        Path path = new Path();
        path.moveTo(cx, cy);
        path.lineTo(endX, endY);
        dispatchStroke(path, 180L);
    }

    private void dispatchStroke(Path path, long durationMs) {
        try {
            GestureDescription.StrokeDescription stroke =
                    new GestureDescription.StrokeDescription(path, 0L, Math.max(10L, durationMs));
            GestureDescription gesture = new GestureDescription.Builder()
                    .addStroke(stroke)
                    .build();
            dispatchGesture(gesture, null, null);
        } catch (Exception e) {
            Log.w(TAG, "dispatchGesture failed: " + e.getMessage());
        }
    }

    private void handleKeyEvent(int keysym, boolean pressed) {
        // Track modifiers
        if (keysym == 0xffe1 || keysym == 0xffe2) {
            shiftDown = pressed;
            return;
        }
        if (keysym == 0xffe3 || keysym == 0xffe4) {
            ctrlDown = pressed;
            return;
        }
        if (keysym == 0xffe9 || keysym == 0xffea) {
            altDown = pressed;
            return;
        }
        if (!pressed) {
            return;
        }

        // Global navigation shortcuts
        if (keysym == 0xff1b) { // Escape -> Back
            performGlobalAction(GLOBAL_ACTION_BACK);
            return;
        }
        if (keysym == 0xffeb || keysym == 0xffec || keysym == 0xff50) { // Super / Home -> Home
            performGlobalAction(GLOBAL_ACTION_HOME);
            return;
        }
        if (altDown && keysym == 0xff09) { // Alt+Tab -> Recents
            performGlobalAction(GLOBAL_ACTION_RECENTS);
            return;
        }

        // Text editing into focused editable node
        AccessibilityNodeInfo focus = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
        if (focus == null) {
            return;
        }
        try {
            if (ctrlDown) {
                if (keysym == 'a' || keysym == 'A') {
                    CharSequence cur = focus.getText();
                    int len = (cur != null) ? cur.length() : 0;
                    Bundle args = new Bundle();
                    args.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, 0);
                    args.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, len);
                    focus.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, args);
                    return;
                } else if (keysym == 'c' || keysym == 'C') {
                    focus.performAction(AccessibilityNodeInfo.ACTION_COPY);
                    return;
                } else if (keysym == 'v' || keysym == 'V') {
                    focus.performAction(AccessibilityNodeInfo.ACTION_PASTE);
                    return;
                } else if (keysym == 'x' || keysym == 'X') {
                    focus.performAction(AccessibilityNodeInfo.ACTION_CUT);
                    return;
                }
                return;
            }

            if (keysym == 0xff0d) { // Enter
                if (Build.VERSION.SDK_INT >= 30) {
                    if (focus.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.getId())) {
                        return;
                    }
                }
                insertTextIntoNode(focus, "\n");
                return;
            }

            if (keysym == 0xff08) { // Backspace
                backspaceInNode(focus);
                return;
            }

            if (keysym >= 0x0020 && keysym <= 0x007e) {
                char ch = applyShift((char) keysym, shiftDown);
                insertTextIntoNode(focus, String.valueOf(ch));
            }
        } catch (Exception e) {
            Log.w(TAG, "Key edit failed: " + e.getMessage());
        } finally {
            focus.recycle();
        }
    }

    private void insertTextIntoNode(AccessibilityNodeInfo node, String insert) {
        String existing = getActualNodeText(node);
        int start = node.getTextSelectionStart();
        int end = node.getTextSelectionEnd();
        if (start < 0 || end < 0 || start > existing.length() || end > existing.length()) {
            start = existing.length();
            end = existing.length();
        }
        if (start > end) {
            int tmp = start;
            start = end;
            end = tmp;
        }
        String updated = existing.substring(0, start) + insert + existing.substring(end);
        int newCursor = start + insert.length();
        setNodeTextAndCursor(node, updated, newCursor);
    }

    private void backspaceInNode(AccessibilityNodeInfo node) {
        String existing = getActualNodeText(node);
        if (existing.isEmpty()) {
            return;
        }
        int start = node.getTextSelectionStart();
        int end = node.getTextSelectionEnd();
        if (start < 0 || end < 0 || start > existing.length() || end > existing.length()) {
            start = existing.length();
            end = existing.length();
        }
        if (start > end) {
            int tmp = start;
            start = end;
            end = tmp;
        }
        String updated;
        int newCursor;
        if (start != end) {
            updated = existing.substring(0, start) + existing.substring(end);
            newCursor = start;
        } else if (start > 0) {
            updated = existing.substring(0, start - 1) + existing.substring(start);
            newCursor = start - 1;
        } else {
            return;
        }
        setNodeTextAndCursor(node, updated, newCursor);
    }

    private String getActualNodeText(AccessibilityNodeInfo node) {
        if (Build.VERSION.SDK_INT >= 26 && node.isShowingHintText()) {
            return "";
        }
        CharSequence t = node.getText();
        return (t != null) ? t.toString() : "";
    }

    private void setNodeTextAndCursor(AccessibilityNodeInfo node, String text, int cursor) {
        Bundle setArgs = new Bundle();
        setArgs.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text);
        node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, setArgs);

        Bundle selArgs = new Bundle();
        int pos = Math.max(0, Math.min(cursor, text.length()));
        selArgs.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, pos);
        selArgs.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, pos);
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, selArgs);
    }

    private static char applyShift(char c, boolean shift) {
        if (!shift) {
            return c;
        }
        if (c >= 'a' && c <= 'z') {
            return (char) (c - 32);
        }
        switch (c) {
            case '1': return '!';
            case '2': return '@';
            case '3': return '#';
            case '4': return '$';
            case '5': return '%';
            case '6': return '^';
            case '7': return '&';
            case '8': return '*';
            case '9': return '(';
            case '0': return ')';
            case '-': return '_';
            case '=': return '+';
            case '[': return '{';
            case ']': return '}';
            case '\\': return '|';
            case ';': return ':';
            case '\'': return '"';
            case '`': return '~';
            case ',': return '<';
            case '.': return '>';
            case '/': return '?';
            default: return c;
        }
    }
}
