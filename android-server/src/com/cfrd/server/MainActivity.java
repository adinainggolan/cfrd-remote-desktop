package com.cfrd.server;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.media.projection.MediaProjectionManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;

public class MainActivity extends Activity implements ScreenCaptureService.StatusListener {
    private static final int REQ_MEDIA_PROJECTION = 1001;
    private static final int REQ_POST_NOTIFICATIONS = 1002;
    public static final String PREFS_NAME = "cfrd_server_prefs";
    public static final String EXTRA_AUTO_START = "auto_start";

    private static final int BG_DARK = Color.parseColor("#0F131A");
    private static final int CARD_BG = Color.parseColor("#181F2B");
    private static final int CARD_BORDER = Color.parseColor("#2A3548");
    private static final int INPUT_BG = Color.parseColor("#111620");
    private static final int TEXT_PRIMARY = Color.parseColor("#F1F5F9");
    private static final int TEXT_MUTED = Color.parseColor("#94A3B8");
    private static final int ACCENT_GREEN = Color.parseColor("#22C55E");
    private static final int ACCENT_RED = Color.parseColor("#EF4444");
    private static final int ACCENT_BLUE = Color.parseColor("#3B82F6");
    private static final int ACCENT_AMBER = Color.parseColor("#F59E0B");

    private static final String DEVELOPER_NAME = "Adi Nainggolan";
    private static final String DEVELOPER_HANDLE = "@adinainggolan";
    private static final String GITHUB_API_LATEST = "https://api.github.com/repos/adinainggolan/cfrd-remote-desktop/releases/latest";
    private static final String GITHUB_URL = "https://github.com/adinainggolan/cfrd-remote-desktop";
    private static final String RELEASES_URL = "https://github.com/adinainggolan/cfrd-remote-desktop/releases";
    private static final String ISSUES_NEW_URL = "https://github.com/adinainggolan/cfrd-remote-desktop/issues/new";
    private static final String KOFI_URL = "https://ko-fi.com/adinainggolan";
    private static final String PAYPAL_URL = "https://paypal.me/prp1402";

    private String lang = "id"; // "id", "en", "zh"

    private LinearLayout updateBannerCard;
    private TextView updateBannerText;
    private Button updateDownloadBtn;
    private boolean updateAvailable = false;
    private boolean updateChecking = false;
    private String latestVersionTag = "";
    private String latestDownloadUrl = RELEASES_URL;
    private String latestReleaseNotes = "";
    private String updateLastError = "";

    private TextView statusBadge;
    private TextView statusDetail;
    private TextView cfUrlText;
    private Button copyCfBtn;
    private TextView tsUrlText;
    private Button copyTsBtn;
    private TextView lanUrlText;
    private Button copyLanBtn;

    private TextView a11yStatusText;
    private Button openA11yBtn;

    private EditText passwordInput;
    private EditText portInput;
    private Spinner tunnelSpinner;
    private LinearLayout namedTunnelBox;
    private EditText tokenInput;
    private EditText publicUrlInput;
    private CheckBox autoStartCheck;
    private Button startStopBtn;

    private String currentWsUrl = "";
    private String currentTsUrl = "";
    private String currentLanUrl = "";
    private String lastStatusText = "";
    private boolean serverRunning = false;

    private String tr(String idStr, String enStr, String zhStr) {
        if ("en".equals(lang)) return enStr;
        if ("zh".equals(lang)) return zhStr;
        return idStr;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        lang = prefs.getString("language", "id");
        buildUi();
        loadSavedSettings();
        ScreenCaptureService.setStatusListener(this);
        refreshAccessibilityBanner();
        refreshUpdateBanner();
        checkGithubUpdateAsync(false);

        if (getIntent() != null && getIntent().getBooleanExtra(EXTRA_AUTO_START, false) && !serverRunning) {
            beginStartFlow();
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (intent != null && intent.getBooleanExtra(EXTRA_AUTO_START, false) && !serverRunning) {
            beginStartFlow();
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        refreshAccessibilityBanner();
        ScreenCaptureService.setStatusListener(this);
    }

    @Override
    protected void onDestroy() {
        ScreenCaptureService.setStatusListener(null);
        super.onDestroy();
    }

    private void switchLanguage(String newLang) {
        if (lang.equals(newLang)) {
            return;
        }
        saveSettings();
        lang = newLang;
        getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit().putString("language", lang).apply();
        buildUi();
        loadSavedSettings();
        refreshAccessibilityBanner();
        refreshUpdateBanner();
        onStateChanged(serverRunning, lastStatusText, currentWsUrl, currentTsUrl, currentLanUrl,
                passwordInput.getText().toString().trim());
    }

    private int dp(int v) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics()));
    }

    private GradientDrawable roundedBox(int fillColor, int strokeColor, int radiusDp) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(fillColor);
        d.setCornerRadius(dp(radiusDp));
        if (strokeColor != 0) {
            d.setStroke(dp(1), strokeColor);
        }
        return d;
    }

    private LinearLayout createCard(LinearLayout parent, String title) {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundedBox(CARD_BG, CARD_BORDER, 14));
        int pad = dp(16);
        card.setPadding(pad, pad, pad, pad);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.bottomMargin = dp(14);
        parent.addView(card, lp);

        TextView hdr = new TextView(this);
        hdr.setText(title);
        hdr.setTextColor(TEXT_PRIMARY);
        hdr.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        hdr.setTypeface(Typeface.DEFAULT_BOLD);
        LinearLayout.LayoutParams hlp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        hlp.bottomMargin = dp(10);
        card.addView(hdr, hlp);
        return card;
    }

    private EditText createStyledInput(LinearLayout parent, String label, String hint, int inputType) {
        TextView lbl = new TextView(this);
        lbl.setText(label);
        lbl.setTextColor(TEXT_MUTED);
        lbl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams llp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        llp.topMargin = dp(6);
        llp.bottomMargin = dp(4);
        parent.addView(lbl, llp);

        EditText et = new EditText(this);
        et.setHint(hint);
        et.setHintTextColor(Color.parseColor("#64748B"));
        et.setTextColor(TEXT_PRIMARY);
        et.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        et.setInputType(inputType);
        et.setSingleLine(true);
        et.setBackground(roundedBox(INPUT_BG, CARD_BORDER, 8));
        et.setPadding(dp(12), dp(10), dp(12), dp(10));
        LinearLayout.LayoutParams elp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        elp.bottomMargin = dp(6);
        parent.addView(et, elp);
        return et;
    }

    private Button createSmallButton(String text, int bgColor) {
        Button btn = new Button(this);
        btn.setText(text);
        btn.setTextColor(Color.WHITE);
        btn.setAllCaps(false);
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        btn.setBackground(roundedBox(bgColor, 0, 8));
        btn.setPadding(dp(12), dp(6), dp(12), dp(6));
        btn.setMinimumHeight(0);
        btn.setMinHeight(dp(34));
        return btn;
    }

    private void buildUi() {
        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(BG_DARK);
        scroll.setFillViewport(true);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(16), dp(22), dp(16), dp(28));
        scroll.addView(root, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // Top header + Language Switcher (ID | EN | 中文)
        LinearLayout hdrRow = new LinearLayout(this);
        hdrRow.setOrientation(LinearLayout.HORIZONTAL);
        hdrRow.setGravity(Gravity.CENTER_VERTICAL);
        root.addView(hdrRow, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView title = new TextView(this);
        title.setText(tr("CFRD Server (Android)", "CFRD Server (Android)", "CFRD 服务器 (Android)"));
        title.setTextColor(TEXT_PRIMARY);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        hdrRow.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        String[][] langs = new String[][] { {"id", "ID"}, {"en", "EN"}, {"zh", "中文"} };
        for (final String[] pair : langs) {
            boolean active = lang.equals(pair[0]);
            Button lb = createSmallButton(pair[1], active ? ACCENT_BLUE : Color.parseColor("#243044"));
            lb.setPadding(dp(8), dp(4), dp(8), dp(4));
            lb.setMinHeight(dp(30));
            lb.setMinimumWidth(0);
            lb.setMinWidth(dp(38));
            LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            blp.leftMargin = dp(4);
            lb.setOnClickListener(new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    switchLanguage(pair[0]);
                }
            });
            hdrRow.addView(lb, blp);
        }

        TextView subtitle = new TextView(this);
        subtitle.setText("v" + getAppVersionName() + "  •  Cloudflare Tunnel & Tailscale Host  •  "
                + (Build.MANUFACTURER + " " + Build.MODEL).trim());
        subtitle.setTextColor(TEXT_MUTED);
        subtitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(4);
        subLp.bottomMargin = dp(12);
        root.addView(subtitle, subLp);

        // Auto-Update Notification Banner (shown automatically when a newer GitHub Release exists)
        updateBannerCard = new LinearLayout(this);
        updateBannerCard.setOrientation(LinearLayout.VERTICAL);
        updateBannerCard.setBackground(roundedBox(Color.parseColor("#132D22"), ACCENT_GREEN, 12));
        updateBannerCard.setPadding(dp(14), dp(12), dp(14), dp(12));
        LinearLayout.LayoutParams ubLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        ubLp.bottomMargin = dp(14);
        updateBannerCard.setVisibility(View.GONE);
        root.addView(updateBannerCard, ubLp);

        updateBannerText = new TextView(this);
        updateBannerText.setTextColor(Color.parseColor("#DCFCE7"));
        updateBannerText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        updateBannerText.setTypeface(Typeface.DEFAULT_BOLD);
        LinearLayout.LayoutParams ubtLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        ubtLp.bottomMargin = dp(8);
        updateBannerCard.addView(updateBannerText, ubtLp);

        LinearLayout ubBtnRow = new LinearLayout(this);
        ubBtnRow.setOrientation(LinearLayout.HORIZONTAL);
        updateBannerCard.addView(ubBtnRow);

        updateDownloadBtn = createSmallButton(tr("Unduh Update APK", "Download APK Update", "下载 APK 更新"), ACCENT_GREEN);
        updateDownloadBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                openUrl(latestDownloadUrl);
            }
        });
        LinearLayout.LayoutParams udlLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        udlLp.rightMargin = dp(8);
        ubBtnRow.addView(updateDownloadBtn, udlLp);

        Button ubReleaseBtn = createSmallButton(tr("Lihat Rilis", "Release Notes", "查看版本说明"), Color.parseColor("#1E3A5F"));
        ubReleaseBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                openUrl(RELEASES_URL);
            }
        });
        ubBtnRow.addView(ubReleaseBtn);

        // Card 1: Status & URLs
        LinearLayout statusCard = createCard(root, tr(
                "Status & Alamat Koneksi",
                "Status & Connection Addresses",
                "状态与连接地址"));

        statusBadge = new TextView(this);
        statusBadge.setText(tr("●  OFFLINE", "●  OFFLINE", "●  离线"));
        statusBadge.setTextColor(TEXT_MUTED);
        statusBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        statusBadge.setTypeface(Typeface.DEFAULT_BOLD);
        statusCard.addView(statusBadge);

        statusDetail = new TextView(this);
        statusDetail.setText(tr(
                "Tekan \"Mulai Server\" untuk membagikan layar Android ini.",
                "Tap \"Start Server\" to share this Android screen.",
                "点击“启动服务器”以共享此 Android 屏幕。"));
        statusDetail.setTextColor(TEXT_MUTED);
        statusDetail.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams sdLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        sdLp.topMargin = dp(4);
        sdLp.bottomMargin = dp(12);
        statusCard.addView(statusDetail, sdLp);

        String copyLbl = tr("Salin", "Copy", "复制");

        // Cloudflare URL row
        LinearLayout cfRow = new LinearLayout(this);
        cfRow.setOrientation(LinearLayout.HORIZONTAL);
        cfRow.setGravity(Gravity.CENTER_VERTICAL);
        cfRow.setBackground(roundedBox(INPUT_BG, CARD_BORDER, 8));
        cfRow.setPadding(dp(10), dp(8), dp(8), dp(8));
        LinearLayout.LayoutParams rowLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        rowLp.bottomMargin = dp(8);
        statusCard.addView(cfRow, rowLp);

        cfUrlText = new TextView(this);
        cfUrlText.setText("Cloudflare: (" + tr("belum aktif", "inactive", "未启用") + ")");
        cfUrlText.setTextColor(TEXT_PRIMARY);
        cfUrlText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        cfUrlText.setTypeface(Typeface.MONOSPACE);
        cfRow.addView(cfUrlText, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        copyCfBtn = createSmallButton(copyLbl, ACCENT_BLUE);
        copyCfBtn.setEnabled(false);
        copyCfBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                copyToClipboard("CFRD URL", currentWsUrl);
            }
        });
        cfRow.addView(copyCfBtn);

        // Tailscale URL row
        LinearLayout tsRow = new LinearLayout(this);
        tsRow.setOrientation(LinearLayout.HORIZONTAL);
        tsRow.setGravity(Gravity.CENTER_VERTICAL);
        tsRow.setBackground(roundedBox(INPUT_BG, CARD_BORDER, 8));
        tsRow.setPadding(dp(10), dp(8), dp(8), dp(8));
        LinearLayout.LayoutParams tsRowLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        tsRowLp.bottomMargin = dp(8);
        statusCard.addView(tsRow, tsRowLp);

        String detectedTs = ScreenCaptureService.getTailscaleIpv4Address();
        tsUrlText = new TextView(this);
        tsUrlText.setText(detectedTs.isEmpty()
                ? ("Tailscale: (" + tr("VPN Tailscale belum aktif", "Tailscale VPN inactive", "Tailscale VPN 未连接") + ")")
                : ("Tailscale: ws://" + detectedTs + ":8443/ws"));
        tsUrlText.setTextColor(detectedTs.isEmpty() ? TEXT_MUTED : ACCENT_GREEN);
        tsUrlText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        tsUrlText.setTypeface(Typeface.MONOSPACE);
        tsRow.addView(tsUrlText, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        copyTsBtn = createSmallButton(copyLbl, detectedTs.isEmpty() ? Color.parseColor("#334155") : ACCENT_BLUE);
        copyTsBtn.setEnabled(!detectedTs.isEmpty());
        copyTsBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                String ip = ScreenCaptureService.getTailscaleIpv4Address();
                String url = !currentTsUrl.isEmpty()
                        ? currentTsUrl
                        : (ip.isEmpty() ? "" : ("ws://" + ip + ":" + parsePort() + "/ws"));
                copyToClipboard("CFRD Tailscale URL", url);
            }
        });
        tsRow.addView(copyTsBtn);

        // LAN URL row
        LinearLayout lanRow = new LinearLayout(this);
        lanRow.setOrientation(LinearLayout.HORIZONTAL);
        lanRow.setGravity(Gravity.CENTER_VERTICAL);
        lanRow.setBackground(roundedBox(INPUT_BG, CARD_BORDER, 8));
        lanRow.setPadding(dp(10), dp(8), dp(8), dp(8));
        statusCard.addView(lanRow);

        lanUrlText = new TextView(this);
        lanUrlText.setText("Wi-Fi / LAN: ws://" + ScreenCaptureService.getLocalIpv4Address() + ":8443/ws");
        lanUrlText.setTextColor(TEXT_MUTED);
        lanUrlText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        lanUrlText.setTypeface(Typeface.MONOSPACE);
        lanRow.addView(lanUrlText, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        copyLanBtn = createSmallButton(copyLbl, Color.parseColor("#334155"));
        copyLanBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                String url = currentLanUrl.isEmpty()
                        ? ("ws://" + ScreenCaptureService.getLocalIpv4Address() + ":" + parsePort() + "/ws")
                        : currentLanUrl;
                copyToClipboard("CFRD LAN URL", url);
            }
        });
        lanRow.addView(copyLanBtn);

        // Card 2: Accessibility
        LinearLayout a11yCard = createCard(root, tr(
                "Kontrol Sentuh & Keyboard (Accessibility)",
                "Touch & Keyboard Control (Accessibility)",
                "触控与键盘控制（无障碍服务）"));

        a11yStatusText = new TextView(this);
        a11yStatusText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        LinearLayout.LayoutParams aLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        aLp.bottomMargin = dp(10);
        a11yCard.addView(a11yStatusText, aLp);

        openA11yBtn = createSmallButton(tr(
                "Buka Pengaturan Accessibility",
                "Open Accessibility Settings",
                "打开无障碍设置"), ACCENT_AMBER);
        openA11yBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                try {
                    startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS));
                    Toast.makeText(MainActivity.this, tr(
                            "Aktifkan \"CFRD Remote Control\" di daftar layanan",
                            "Enable \"CFRD Remote Control\" in the service list",
                            "请在列表中开启“CFRD Remote Control”"),
                            Toast.LENGTH_LONG).show();
                } catch (Exception e) {
                    Toast.makeText(MainActivity.this, tr(
                            "Tidak bisa membuka Pengaturan Accessibility",
                            "Unable to open Accessibility Settings",
                            "无法打开无障碍设置"), Toast.LENGTH_SHORT).show();
                }
            }
        });
        a11yCard.addView(openA11yBtn);

        // Card 3: Server Configuration
        LinearLayout cfgCard = createCard(root, tr(
                "Pengaturan Server",
                "Server Settings",
                "服务器设置"));

        TextView pwLbl = new TextView(this);
        pwLbl.setText(tr("Password Akses Client", "Client Access Password", "客户端访问密码"));
        pwLbl.setTextColor(TEXT_MUTED);
        pwLbl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        cfgCard.addView(pwLbl);

        LinearLayout pwRow = new LinearLayout(this);
        pwRow.setOrientation(LinearLayout.HORIZONTAL);
        pwRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams pwRowLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        pwRowLp.topMargin = dp(4);
        pwRowLp.bottomMargin = dp(8);
        cfgCard.addView(pwRow, pwRowLp);

        passwordInput = new EditText(this);
        passwordInput.setHint(tr("Masukkan password", "Enter password", "输入密码"));
        passwordInput.setHintTextColor(Color.parseColor("#64748B"));
        passwordInput.setTextColor(TEXT_PRIMARY);
        passwordInput.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        passwordInput.setTypeface(Typeface.MONOSPACE);
        passwordInput.setSingleLine(true);
        passwordInput.setBackground(roundedBox(INPUT_BG, CARD_BORDER, 8));
        passwordInput.setPadding(dp(12), dp(10), dp(12), dp(10));
        LinearLayout.LayoutParams pwEtLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        pwEtLp.rightMargin = dp(8);
        pwRow.addView(passwordInput, pwEtLp);

        Button genPwBtn = createSmallButton(tr("Acak", "Random", "随机"), Color.parseColor("#334155"));
        genPwBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                passwordInput.setText(generateRandomPassword(10));
                saveSettings();
            }
        });
        pwRow.addView(genPwBtn);

        // Tunnel Mode Spinner
        TextView tmLbl = new TextView(this);
        tmLbl.setText(tr("Mode Koneksi / Tunnel", "Connection / Tunnel Mode", "连接 / 隧道模式"));
        tmLbl.setTextColor(TEXT_MUTED);
        tmLbl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams tmLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        tmLp.topMargin = dp(4);
        tmLp.bottomMargin = dp(4);
        cfgCard.addView(tmLbl, tmLp);

        tunnelSpinner = new Spinner(this);
        String[] tunnelOptions = new String[] {
                tr("Cloudflare Quick Tunnel (Otomatis, Gratis)", "Cloudflare Quick Tunnel (Auto, Free)", "Cloudflare 快速隧道（自动、免费）"),
                tr("Cloudflare Named Tunnel (Token Zero Trust)", "Cloudflare Named Tunnel (Zero Trust Token)", "Cloudflare 命名隧道（Zero Trust 令牌）"),
                tr("Tailscale Direct P2P (WireGuard VPN)", "Tailscale Direct P2P (WireGuard VPN)", "Tailscale 点对点直连（WireGuard VPN）"),
                tr("Wi-Fi / LAN Lokal Saja (Tanpa Tunnel)", "Local Wi-Fi / LAN Only (No Tunnel)", "仅本地 Wi-Fi / 局域网（无隧道）")
        };
        ArrayAdapter<String> adapter = new ArrayAdapter<>(
                this, android.R.layout.simple_spinner_item, tunnelOptions);
        adapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        tunnelSpinner.setAdapter(adapter);
        tunnelSpinner.setBackground(roundedBox(INPUT_BG, CARD_BORDER, 8));
        tunnelSpinner.setPadding(dp(10), dp(8), dp(10), dp(8));
        cfgCard.addView(tunnelSpinner);

        namedTunnelBox = new LinearLayout(this);
        namedTunnelBox.setOrientation(LinearLayout.VERTICAL);
        namedTunnelBox.setVisibility(View.GONE);
        cfgCard.addView(namedTunnelBox);

        tokenInput = createStyledInput(
                namedTunnelBox,
                "Cloudflare Tunnel Token",
                "eyJhIjoi...",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD);
        publicUrlInput = createStyledInput(
                namedTunnelBox,
                tr("Domain Publik (opsional)", "Public Domain (optional)", "公共域名（可选）"),
                "https://android.example.com",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);

        tunnelSpinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int pos, long id) {
                if (view instanceof TextView) {
                    ((TextView) view).setTextColor(TEXT_PRIMARY);
                }
                namedTunnelBox.setVisibility(pos == 1 ? View.VISIBLE : View.GONE);
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {}
        });

        portInput = createStyledInput(
                cfgCard,
                tr("Port WebSocket Lokal", "Local WebSocket Port", "本地 WebSocket 端口"),
                "8443",
                InputType.TYPE_CLASS_NUMBER);

        // Start on Android Boot checkbox
        autoStartCheck = new CheckBox(this);
        autoStartCheck.setText(tr(
                "Siapkan mulai otomatis saat Android menyala (Start on Boot)",
                "Auto-start prompt when Android boots (Start on Boot)",
                "Android 开机时自动提示启动服务器（开机自启）"));
        autoStartCheck.setTextColor(TEXT_PRIMARY);
        autoStartCheck.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        autoStartCheck.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(CompoundButton buttonView, boolean isChecked) {
                saveSettings();
            }
        });
        LinearLayout.LayoutParams cbLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        cbLp.topMargin = dp(6);
        cfgCard.addView(autoStartCheck, cbLp);

        // Big Start / Stop button
        startStopBtn = new Button(this);
        startStopBtn.setText(tr("Mulai Server", "Start Server", "启动服务器"));
        startStopBtn.setTextColor(Color.WHITE);
        startStopBtn.setAllCaps(false);
        startStopBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        startStopBtn.setTypeface(Typeface.DEFAULT_BOLD);
        startStopBtn.setBackground(roundedBox(ACCENT_GREEN, 0, 12));
        startStopBtn.setPadding(dp(16), dp(14), dp(16), dp(14));
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        btnLp.topMargin = dp(4);
        btnLp.bottomMargin = dp(12);
        root.addView(startStopBtn, btnLp);

        startStopBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (serverRunning) {
                    stopServerService();
                } else {
                    beginStartFlow();
                }
            }
        });

        TextView tips = new TextView(this);
        tips.setText(tr(
                "Tips Kontrol dari Client (Windows / macOS / Ubuntu / Android):\n"
                        + "• Klik Kiri / Geser = Sentuh & Geser layar\n"
                        + "• Tahan Klik Kiri = Long-press\n"
                        + "• Klik Kanan atau Esc = Tombol Back Android\n"
                        + "• Klik Tengah atau Super/Home = Tombol Home Android\n"
                        + "• Scroll Mouse = Geser halaman atas/bawah",
                "Control Tips from Client (Windows / macOS / Ubuntu / Android):\n"
                        + "• Left Click / Drag = Tap & Swipe\n"
                        + "• Hold Left Click = Long-press\n"
                        + "• Right Click or Esc = Android Back\n"
                        + "• Middle Click or Super/Home = Android Home\n"
                        + "• Mouse Scroll = Smooth page swipe",
                "客户端控制提示（Windows / macOS / Ubuntu / Android）：\n"
                        + "• 左键点击/拖动 = 点击与滑动\n"
                        + "• 长按左键 = 长按\n"
                        + "• 右键或 Esc = Android 返回键\n"
                        + "• 中键或 Super/Home = Android 主页键\n"
                        + "• 鼠标滚轮 = 页面上下滑动"));
        tips.setTextColor(TEXT_MUTED);
        tips.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        tips.setLineSpacing(dp(2), 1.0f);
        LinearLayout.LayoutParams tipsLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        tipsLp.bottomMargin = dp(14);
        root.addView(tips, tipsLp);

        // Footer: About Developer & Check Updates
        LinearLayout footerRow = new LinearLayout(this);
        footerRow.setOrientation(LinearLayout.HORIZONTAL);
        footerRow.setGravity(Gravity.CENTER_VERTICAL);
        root.addView(footerRow, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        Button aboutBtn = createSmallButton(
                tr("Tentang Developer", "About Developer", "关于开发者"),
                Color.parseColor("#243044"));
        aboutBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showAboutDeveloperDialog();
            }
        });
        LinearLayout.LayoutParams abLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        abLp.rightMargin = dp(8);
        footerRow.addView(aboutBtn, abLp);

        Button checkUpdBtn = createSmallButton(
                tr("Cek Update", "Check Updates", "检查更新"),
                Color.parseColor("#1E3A5F"));
        checkUpdBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                checkGithubUpdateAsync(true);
            }
        });
        LinearLayout.LayoutParams cuLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        cuLp.rightMargin = dp(8);
        footerRow.addView(checkUpdBtn, cuLp);

        Button bugBtn = createSmallButton(
                tr("Laporkan Bug", "Report Bug", "报告问题"),
                Color.parseColor("#4C1D24"));
        bugBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showBugReportDialog();
            }
        });
        footerRow.addView(bugBtn, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView devFoot = new TextView(this);
        devFoot.setText("CFRD v" + getAppVersionName() + "  •  " + DEVELOPER_NAME + " (" + DEVELOPER_HANDLE + ")");
        devFoot.setTextColor(Color.parseColor("#64748B"));
        devFoot.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        devFoot.setGravity(Gravity.CENTER_HORIZONTAL);
        LinearLayout.LayoutParams dfLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        dfLp.topMargin = dp(10);
        root.addView(devFoot, dfLp);

        setContentView(scroll);
    }

    private void loadSavedSettings() {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String pw = prefs.getString("password", "");
        if (pw.isEmpty()) {
            pw = generateRandomPassword(10);
            prefs.edit().putString("password", pw).apply();
        }
        passwordInput.setText(pw);
        portInput.setText(String.valueOf(prefs.getInt("port", 8443)));
        int idx = prefs.getInt("tunnel_idx", 0);
        if (idx >= 0 && idx < 4) {
            tunnelSpinner.setSelection(idx);
        }
        tokenInput.setText(prefs.getString("tunnel_token", ""));
        publicUrlInput.setText(prefs.getString("public_url", ""));
        autoStartCheck.setChecked(prefs.getBoolean("auto_start_on_boot", false));
    }

    private void saveSettings() {
        if (passwordInput == null) {
            return;
        }
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        prefs.edit()
                .putString("password", passwordInput.getText().toString().trim())
                .putInt("port", parsePort())
                .putInt("tunnel_idx", tunnelSpinner.getSelectedItemPosition())
                .putString("tunnel_token", tokenInput.getText().toString().trim())
                .putString("public_url", publicUrlInput.getText().toString().trim())
                .putBoolean("auto_start_on_boot", autoStartCheck.isChecked())
                .apply();
    }

    private int parsePort() {
        try {
            int p = Integer.parseInt(portInput.getText().toString().trim());
            if (p >= 1024 && p <= 65535) {
                return p;
            }
        } catch (Exception ignored) {
        }
        return 8443;
    }

    private String selectedTunnelMode() {
        int idx = tunnelSpinner.getSelectedItemPosition();
        if (idx == 0) return "quick";
        if (idx == 1) return "named";
        if (idx == 2) return "tailscale";
        return "none";
    }

    private void refreshAccessibilityBanner() {
        boolean active = RemoteAccessibilityService.isServiceActive(this);
        if (active) {
            a11yStatusText.setText(tr(
                    "●  AKTIF — Klien dapat mengontrol sentuhan, geser, scroll & ketik.",
                    "●  ACTIVE — Clients can tap, drag, scroll & type remotely.",
                    "●  已启用 — 客户端可远程点击、滑动、滚动和输入。"));
            a11yStatusText.setTextColor(ACCENT_GREEN);
            openA11yBtn.setText(tr("Pengaturan Accessibility", "Accessibility Settings", "无障碍设置"));
            openA11yBtn.setBackground(roundedBox(Color.parseColor("#334155"), 0, 8));
        } else {
            a11yStatusText.setText(tr(
                    "●  BELUM AKTIF — Aktifkan \"CFRD Remote Control\" agar klien bisa mengklik & mengetik.",
                    "●  INACTIVE — Enable \"CFRD Remote Control\" to allow remote clicks & typing.",
                    "●  未启用 — 请开启“CFRD Remote Control”以允许远程操作。"));
            a11yStatusText.setTextColor(ACCENT_AMBER);
            openA11yBtn.setText(tr(
                    "Aktifkan Kontrol Sentuh (Accessibility)",
                    "Enable Touch Control (Accessibility)",
                    "开启触控控制（无障碍服务）"));
            openA11yBtn.setBackground(roundedBox(ACCENT_AMBER, 0, 8));
        }
    }

    private void beginStartFlow() {
        String pw = passwordInput.getText().toString().trim();
        if (pw.isEmpty()) {
            Toast.makeText(this, tr("Password tidak boleh kosong", "Password cannot be empty", "密码不能为空"), Toast.LENGTH_SHORT).show();
            return;
        }
        if ("named".equals(selectedTunnelMode()) && tokenInput.getText().toString().trim().isEmpty()) {
            Toast.makeText(this, tr(
                    "Masukkan Cloudflare Tunnel Token terlebih dahulu",
                    "Enter your Cloudflare Tunnel Token first",
                    "请先输入 Cloudflare Tunnel 令牌"), Toast.LENGTH_SHORT).show();
            return;
        }
        saveSettings();

        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, REQ_POST_NOTIFICATIONS);
            return;
        }
        requestMediaProjectionConsent();
    }

    private void requestMediaProjectionConsent() {
        MediaProjectionManager mpm = (MediaProjectionManager) getSystemService(Context.MEDIA_PROJECTION_SERVICE);
        if (mpm == null) {
            Toast.makeText(this, tr(
                    "MediaProjection tidak tersedia",
                    "MediaProjection unavailable",
                    "MediaProjection 不可用"), Toast.LENGTH_LONG).show();
            return;
        }
        startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_POST_NOTIFICATIONS) {
            requestMediaProjectionConsent();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_MEDIA_PROJECTION) {
            if (resultCode != RESULT_OK || data == null) {
                Toast.makeText(this, tr(
                        "Izin berbagi layar dibatalkan",
                        "Screen sharing permission cancelled",
                        "屏幕共享权限已取消"), Toast.LENGTH_SHORT).show();
                return;
            }
            Intent svc = new Intent(this, ScreenCaptureService.class);
            svc.setAction(ScreenCaptureService.ACTION_START);
            svc.putExtra(ScreenCaptureService.EXTRA_RESULT_CODE, resultCode);
            svc.putExtra(ScreenCaptureService.EXTRA_RESULT_DATA, data);
            svc.putExtra(ScreenCaptureService.EXTRA_PASSWORD, passwordInput.getText().toString().trim());
            svc.putExtra(ScreenCaptureService.EXTRA_PORT, parsePort());
            svc.putExtra(ScreenCaptureService.EXTRA_TUNNEL_MODE, selectedTunnelMode());
            svc.putExtra(ScreenCaptureService.EXTRA_TUNNEL_TOKEN, tokenInput.getText().toString().trim());
            svc.putExtra(ScreenCaptureService.EXTRA_PUBLIC_URL, publicUrlInput.getText().toString().trim());
            if (Build.VERSION.SDK_INT >= 26) {
                startForegroundService(svc);
            } else {
                startService(svc);
            }
        }
    }

    private void stopServerService() {
        Intent svc = new Intent(this, ScreenCaptureService.class);
        svc.setAction(ScreenCaptureService.ACTION_STOP);
        startService(svc);
    }

    @Override
    public void onStateChanged(boolean running, String statusText, String wsUrl, String tailscaleUrl, String lanUrl, String password) {
        serverRunning = running;
        lastStatusText = (statusText != null) ? statusText : "";
        currentWsUrl = (wsUrl != null) ? wsUrl : "";
        String liveTsIp = ScreenCaptureService.getTailscaleIpv4Address();
        currentTsUrl = (tailscaleUrl != null && !tailscaleUrl.isEmpty())
                ? tailscaleUrl
                : (liveTsIp.isEmpty() ? "" : ("ws://" + liveTsIp + ":" + parsePort() + "/ws"));
        currentLanUrl = (lanUrl != null && !lanUrl.isEmpty())
                ? lanUrl
                : ("ws://" + ScreenCaptureService.getLocalIpv4Address() + ":" + parsePort() + "/ws");

        if (running) {
            statusBadge.setText(tr("●  ONLINE", "●  ONLINE", "●  在线"));
            statusBadge.setTextColor(ACCENT_GREEN);
            startStopBtn.setText(tr("Hentikan Server", "Stop Server", "停止服务器"));
            startStopBtn.setBackground(roundedBox(ACCENT_RED, 0, 12));
        } else {
            statusBadge.setText(tr("●  OFFLINE", "●  OFFLINE", "●  离线"));
            statusBadge.setTextColor(TEXT_MUTED);
            startStopBtn.setText(tr("Mulai Server", "Start Server", "启动服务器"));
            startStopBtn.setBackground(roundedBox(ACCENT_GREEN, 0, 12));
        }

        statusDetail.setText(lastStatusText.isEmpty()
                ? tr(
                        "Tekan \"Mulai Server\" untuk membagikan layar Android ini.",
                        "Tap \"Start Server\" to share this Android screen.",
                        "点击“启动服务器”以共享此 Android 屏幕。")
                : lastStatusText);
        if (!currentWsUrl.isEmpty()) {
            cfUrlText.setText("Cloudflare: " + currentWsUrl);
            cfUrlText.setTextColor(ACCENT_GREEN);
            copyCfBtn.setEnabled(true);
            copyCfBtn.setBackground(roundedBox(ACCENT_BLUE, 0, 8));
        } else {
            cfUrlText.setText("Cloudflare: (" + tr("tidak aktif", "inactive", "未启用") + ")");
            cfUrlText.setTextColor(TEXT_MUTED);
            copyCfBtn.setEnabled(false);
            copyCfBtn.setBackground(roundedBox(Color.parseColor("#334155"), 0, 8));
        }

        if (!currentTsUrl.isEmpty()) {
            tsUrlText.setText("Tailscale: " + currentTsUrl);
            tsUrlText.setTextColor(ACCENT_GREEN);
            copyTsBtn.setEnabled(true);
            copyTsBtn.setBackground(roundedBox(ACCENT_BLUE, 0, 8));
        } else {
            tsUrlText.setText("Tailscale: (" + tr("VPN Tailscale belum aktif", "Tailscale VPN inactive", "Tailscale VPN 未连接") + ")");
            tsUrlText.setTextColor(TEXT_MUTED);
            copyTsBtn.setEnabled(false);
            copyTsBtn.setBackground(roundedBox(Color.parseColor("#334155"), 0, 8));
        }

        lanUrlText.setText("Wi-Fi / LAN: " + currentLanUrl);
        setInputsEnabled(!running);
    }

    private void setInputsEnabled(boolean enabled) {
        passwordInput.setEnabled(enabled);
        portInput.setEnabled(enabled);
        tunnelSpinner.setEnabled(enabled);
        tokenInput.setEnabled(enabled);
        publicUrlInput.setEnabled(enabled);
    }

    private void copyToClipboard(String label, String text) {
        if (text == null || text.isEmpty()) {
            return;
        }
        ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        if (cm != null) {
            cm.setPrimaryClip(ClipData.newPlainText(label, text));
            Toast.makeText(this, tr("Disalin: ", "Copied: ", "已复制: ") + text, Toast.LENGTH_SHORT).show();
        }
    }

    private String getAppVersionName() {
        try {
            PackageInfo pi = getPackageManager().getPackageInfo(getPackageName(), 0);
            if (pi != null && pi.versionName != null && !pi.versionName.isEmpty()) {
                return pi.versionName;
            }
        } catch (Exception ignored) {
        }
        return "0.5.1";
    }

    private void openUrl(String url) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (Exception e) {
            Toast.makeText(this, url, Toast.LENGTH_LONG).show();
        }
    }

    private void refreshUpdateBanner() {
        if (updateBannerCard == null || updateBannerText == null) {
            return;
        }
        if (updateAvailable && !latestVersionTag.isEmpty()) {
            updateBannerCard.setVisibility(View.VISIBLE);
            String msg = tr(
                    "Update baru tersedia: " + latestVersionTag + " (terpasang: v" + getAppVersionName() + ")",
                    "New update available: " + latestVersionTag + " (installed: v" + getAppVersionName() + ")",
                    "发现新版本: " + latestVersionTag + "（当前: v" + getAppVersionName() + "）");
            if (!latestReleaseNotes.isEmpty()) {
                msg = msg + "\n" + latestReleaseNotes;
            }
            updateBannerText.setText(msg);
        } else {
            updateBannerCard.setVisibility(View.GONE);
        }
    }

    private void showAboutDeveloperDialog() {
        String statusLine;
        if (updateChecking) {
            statusLine = tr("Memeriksa update dari GitHub...", "Checking GitHub for updates...", "正在检查 GitHub 更新...");
        } else if (updateAvailable && !latestVersionTag.isEmpty()) {
            statusLine = tr(
                    "Update tersedia: " + latestVersionTag,
                    "Update available: " + latestVersionTag,
                    "有可用更新: " + latestVersionTag);
        } else if (!updateLastError.isEmpty()) {
            statusLine = tr("Status update: ", "Update status: ", "更新状态: ") + updateLastError;
        } else {
            statusLine = tr(
                    "Versi Anda sudah paling baru (v" + getAppVersionName() + ").",
                    "You are on the latest version (v" + getAppVersionName() + ").",
                    "当前已是最新版本 (v" + getAppVersionName() + ")。");
        }

        String body = tr(
                "CFRD — Cloudflare & Tailscale Remote Desktop\n"
                        + "Versi: v" + getAppVersionName() + "\n"
                        + "Lisensi: MIT License (Open Source)\n\n"
                        + "Developer: " + DEVELOPER_NAME + " (" + DEVELOPER_HANDLE + ")\n"
                        + "GitHub: " + GITHUB_URL + "\n"
                        + "Ko-fi: " + KOFI_URL + "\n"
                        + "PayPal: " + PAYPAL_URL + "\n\n"
                        + statusLine,
                "CFRD — Cloudflare & Tailscale Remote Desktop\n"
                        + "Version: v" + getAppVersionName() + "\n"
                        + "License: MIT License (Open Source)\n\n"
                        + "Developer: " + DEVELOPER_NAME + " (" + DEVELOPER_HANDLE + ")\n"
                        + "GitHub: " + GITHUB_URL + "\n"
                        + "Ko-fi: " + KOFI_URL + "\n"
                        + "PayPal: " + PAYPAL_URL + "\n\n"
                        + statusLine,
                "CFRD — Cloudflare & Tailscale 远程桌面\n"
                        + "版本: v" + getAppVersionName() + "\n"
                        + "许可证: MIT License（开源）\n\n"
                        + "开发者: " + DEVELOPER_NAME + " (" + DEVELOPER_HANDLE + ")\n"
                        + "GitHub: " + GITHUB_URL + "\n"
                        + "Ko-fi: " + KOFI_URL + "\n"
                        + "PayPal: " + PAYPAL_URL + "\n\n"
                        + statusLine);

        AlertDialog.Builder builder = new AlertDialog.Builder(this)
                .setTitle(tr("Tentang Developer", "About Developer", "关于开发者"))
                .setMessage(body)
                .setPositiveButton(
                        updateAvailable
                                ? tr("Unduh Update", "Download Update", "下载更新")
                                : tr("Buka GitHub", "Open GitHub", "打开 GitHub"),
                        new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                openUrl(updateAvailable ? latestDownloadUrl : GITHUB_URL);
                            }
                        })
                .setNeutralButton(tr("Dukung (Ko-fi)", "Support (Ko-fi)", "赞助 (Ko-fi)"),
                        new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                openUrl(KOFI_URL);
                            }
                        })
                .setNegativeButton(tr("Tutup", "Close", "关闭"), null);
        builder.show();
    }

    private void showBugReportDialog() {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(18), dp(12), dp(18), dp(6));

        TextView hint = new TextView(this);
        hint.setText(tr(
                "Laporan akan membuka GitHub Issues dengan info perangkat terisi otomatis (tanpa password/token).",
                "Opens GitHub Issues with device diagnostics pre-filled (no passwords or tokens).",
                "将打开已自动填充设备信息的 GitHub Issues 页面（不包含密码或令牌）。"));
        hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams hlp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        hlp.bottomMargin = dp(10);
        box.addView(hint, hlp);

        final EditText titleEt = new EditText(this);
        titleEt.setHint(tr("Judul bug singkat...", "Short bug title...", "简短问题标题..."));
        titleEt.setSingleLine(true);
        box.addView(titleEt);

        final EditText descEt = new EditText(this);
        descEt.setHint(tr(
                "Jelaskan bug & langkah reproduksinya...",
                "Describe the bug & steps to reproduce...",
                "请描述问题与复现步骤..."));
        descEt.setMinLines(3);
        descEt.setGravity(Gravity.TOP | Gravity.START);
        box.addView(descEt);

        new AlertDialog.Builder(this)
                .setTitle(tr("Laporkan Bug ke GitHub", "Report Bug to GitHub", "向 GitHub 报告问题"))
                .setView(box)
                .setPositiveButton(tr("Kirim ke GitHub", "Send to GitHub", "发送到 GitHub"),
                        new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                String rawTitle = titleEt.getText().toString().trim();
                                String issueTitle = rawTitle.isEmpty()
                                        ? "[Bug][Android Server] "
                                        : (rawTitle.startsWith("[") ? rawTitle : ("[Bug][Android Server] " + rawTitle));
                                String desc = descEt.getText().toString().trim();
                                if (desc.isEmpty()) {
                                    desc = "_(Please describe the bug and steps to reproduce here)_";
                                }
                                String body = "### Description & Steps to Reproduce\n" + desc
                                        + "\n\n### Environment & Diagnostics (Auto-Collected)\n"
                                        + "- **App**: CFRD Android Server `v" + getAppVersionName() + "`\n"
                                        + "- **Device**: `" + (Build.MANUFACTURER + " " + Build.MODEL).trim() + "`\n"
                                        + "- **Android**: `Android " + Build.VERSION.RELEASE + " (API " + Build.VERSION.SDK_INT + ")`\n"
                                        + "- **Tunnel Mode**: `" + selectedTunnelMode() + "`\n"
                                        + "- **Accessibility Active**: `" + RemoteAccessibilityService.isServiceActive(MainActivity.this) + "`\n"
                                        + "- **Server Running**: `" + serverRunning + "`\n"
                                        + (lastStatusText.isEmpty() ? "" : ("- **Last Status**: `" + lastStatusText + "`\n"));
                                String issueUrl = Uri.parse(ISSUES_NEW_URL)
                                        .buildUpon()
                                        .appendQueryParameter("labels", "bug")
                                        .appendQueryParameter("title", issueTitle)
                                        .appendQueryParameter("body", body)
                                        .build()
                                        .toString();
                                openUrl(issueUrl);
                            }
                        })
                .setNegativeButton(tr("Batal", "Cancel", "取消"), null)
                .show();
    }

    private void checkGithubUpdateAsync(final boolean showUserToast) {
        if (updateChecking) {
            return;
        }
        updateChecking = true;
        updateLastError = "";
        if (showUserToast) {
            Toast.makeText(this, tr(
                    "Memeriksa versi terbaru di GitHub...",
                    "Checking GitHub for the latest release...",
                    "正在检查 GitHub 最新版本..."), Toast.LENGTH_SHORT).show();
        }
        final String currentVer = getAppVersionName();
        new Thread(new Runnable() {
            @Override
            public void run() {
                HttpURLConnection conn = null;
                try {
                    URL url = new URL(GITHUB_API_LATEST);
                    conn = (HttpURLConnection) url.openConnection();
                    conn.setRequestMethod("GET");
                    conn.setConnectTimeout(6000);
                    conn.setReadTimeout(6000);
                    conn.setRequestProperty("Accept", "application/vnd.github+json");
                    conn.setRequestProperty("User-Agent", "CFRD-Android-Server/" + currentVer);

                    int code = conn.getResponseCode();
                    if (code != 200) {
                        final String err = "HTTP " + code;
                        runOnUiThread(new Runnable() {
                            @Override
                            public void run() {
                                updateChecking = false;
                                updateLastError = err;
                                if (showUserToast) {
                                    Toast.makeText(MainActivity.this, tr(
                                            "Gagal cek update (" + err + ")",
                                            "Update check failed (" + err + ")",
                                            "检查更新失败 (" + err + ")"), Toast.LENGTH_SHORT).show();
                                }
                            }
                        });
                        return;
                    }

                    InputStream is = conn.getInputStream();
                    BufferedReader br = new BufferedReader(new InputStreamReader(is, StandardCharsets.UTF_8));
                    StringBuilder sb = new StringBuilder();
                    String line;
                    while ((line = br.readLine()) != null) {
                        sb.append(line);
                    }
                    br.close();

                    JSONObject json = new JSONObject(sb.toString());
                    final String tag = json.optString("tag_name", "").trim();
                    final String htmlUrl = json.optString("html_url", RELEASES_URL);
                    final String titleName = json.optString("name", "").trim();
                    String dlUrl = htmlUrl;
                    JSONArray assets = json.optJSONArray("assets");
                    if (assets != null) {
                        for (int i = 0; i < assets.length(); i++) {
                            JSONObject a = assets.optJSONObject(i);
                            if (a != null) {
                                String aname = a.optString("name", "").toLowerCase();
                                if (aname.contains("server") && aname.endsWith(".apk")) {
                                    dlUrl = a.optString("browser_download_url", htmlUrl);
                                    break;
                                }
                            }
                        }
                    }

                    final boolean newer = isNewerSemver(currentVer, tag);
                    final String finalDlUrl = dlUrl;
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            updateChecking = false;
                            updateAvailable = newer;
                            latestVersionTag = tag;
                            latestDownloadUrl = finalDlUrl;
                            latestReleaseNotes = titleName.equals(tag) ? "" : titleName;
                            refreshUpdateBanner();
                            if (newer) {
                                Toast.makeText(MainActivity.this, tr(
                                        "Update CFRD " + tag + " tersedia!",
                                        "CFRD update " + tag + " is available!",
                                        "发现 CFRD 更新 " + tag + "！"), Toast.LENGTH_LONG).show();
                            } else if (showUserToast) {
                                Toast.makeText(MainActivity.this, tr(
                                        "Sudah menggunakan versi terbaru (v" + currentVer + ")",
                                        "Already on the latest version (v" + currentVer + ")",
                                        "已是最新版本 (v" + currentVer + ")"), Toast.LENGTH_SHORT).show();
                            }
                        }
                    });
                } catch (Exception e) {
                    final String err = e.getClass().getSimpleName();
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            updateChecking = false;
                            updateLastError = err;
                            if (showUserToast) {
                                Toast.makeText(MainActivity.this, tr(
                                        "Tidak bisa menghubungi GitHub (" + err + ")",
                                        "Could not reach GitHub (" + err + ")",
                                        "无法连接到 GitHub (" + err + ")"), Toast.LENGTH_SHORT).show();
                            }
                        }
                    });
                } finally {
                    if (conn != null) {
                        conn.disconnect();
                    }
                }
            }
        }, "cfrd-update-check").start();
    }

    private static int[] parseSemver(String raw) {
        int[] out = new int[] { 0, 0, 0, 0 };
        if (raw == null) return out;
        String clean = raw.trim();
        if (clean.startsWith("v") || clean.startsWith("V")) {
            clean = clean.substring(1);
        }
        String revStr = null;
        int dash = clean.indexOf('-');
        if (dash >= 0) {
            revStr = clean.substring(dash + 1).trim();
            clean = clean.substring(0, dash);
        }
        String[] parts = clean.split("\\.");
        for (int i = 0; i < Math.min(3, parts.length); i++) {
            try {
                out[i] = Integer.parseInt(parts[i].replaceAll("[^0-9]", ""));
            } catch (Exception ignored) {
                out[i] = 0;
            }
        }
        if (revStr != null && !revStr.isEmpty()) {
            try {
                out[3] = Integer.parseInt(revStr);
            } catch (Exception ignored) {
                out[3] = 0;
            }
        }
        return out;
    }

    private static boolean isNewerSemver(String current, String latest) {
        int[] c = parseSemver(current);
        int[] l = parseSemver(latest);
        for (int i = 0; i < 4; i++) {
            if (l[i] != c[i]) {
                return l[i] > c[i];
            }
        }
        return false;
    }

    private static String generateRandomPassword(int len) {
        final String chars = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
        SecureRandom rng = new SecureRandom();
        StringBuilder sb = new StringBuilder(len);
        for (int i = 0; i < len; i++) {
            sb.append(chars.charAt(rng.nextInt(chars.length())));
        }
        return sb.toString();
    }
}
