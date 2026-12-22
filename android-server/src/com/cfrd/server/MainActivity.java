package com.cfrd.server;

import android.Manifest;
import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.media.projection.MediaProjectionManager;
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
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import java.security.SecureRandom;

public class MainActivity extends Activity implements ScreenCaptureService.StatusListener {
    private static final int REQ_MEDIA_PROJECTION = 1001;
    private static final int REQ_POST_NOTIFICATIONS = 1002;
    private static final String PREFS_NAME = "cfrd_server_prefs";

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
    private Button startStopBtn;

    private String currentWsUrl = "";
    private String currentTsUrl = "";
    private String currentLanUrl = "";
    private boolean serverRunning = false;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        buildUi();
        loadSavedSettings();
        ScreenCaptureService.setStatusListener(this);
        refreshAccessibilityBanner();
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

        // Header
        TextView title = new TextView(this);
        title.setText("CFRD Server (Android)");
        title.setTextColor(TEXT_PRIMARY);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 22);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        root.addView(title);

        TextView subtitle = new TextView(this);
        subtitle.setText("Cloudflare Tunnel & Tailscale WireGuard Host  •  "
                + (Build.MANUFACTURER + " " + Build.MODEL).trim());
        subtitle.setTextColor(TEXT_MUTED);
        subtitle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        subLp.topMargin = dp(2);
        subLp.bottomMargin = dp(16);
        root.addView(subtitle, subLp);

        // Card 1: Status & URLs
        LinearLayout statusCard = createCard(root, "Status & Alamat Koneksi");

        statusBadge = new TextView(this);
        statusBadge.setText("●  OFFLINE");
        statusBadge.setTextColor(TEXT_MUTED);
        statusBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        statusBadge.setTypeface(Typeface.DEFAULT_BOLD);
        statusCard.addView(statusBadge);

        statusDetail = new TextView(this);
        statusDetail.setText("Tekan \"Mulai Server\" untuk membagikan layar Android ini.");
        statusDetail.setTextColor(TEXT_MUTED);
        statusDetail.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams sdLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        sdLp.topMargin = dp(4);
        sdLp.bottomMargin = dp(12);
        statusCard.addView(statusDetail, sdLp);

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
        cfUrlText.setText("Cloudflare URL: (belum aktif)");
        cfUrlText.setTextColor(TEXT_PRIMARY);
        cfUrlText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        cfUrlText.setTypeface(Typeface.MONOSPACE);
        cfRow.addView(cfUrlText, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        copyCfBtn = createSmallButton("Salin", ACCENT_BLUE);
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
                ? "Tailscale: (VPN Tailscale belum aktif)"
                : ("Tailscale: ws://" + detectedTs + ":8443/ws"));
        tsUrlText.setTextColor(detectedTs.isEmpty() ? TEXT_MUTED : ACCENT_GREEN);
        tsUrlText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        tsUrlText.setTypeface(Typeface.MONOSPACE);
        tsRow.addView(tsUrlText, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        copyTsBtn = createSmallButton("Salin", detectedTs.isEmpty() ? Color.parseColor("#334155") : ACCENT_BLUE);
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

        copyLanBtn = createSmallButton("Salin", Color.parseColor("#334155"));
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

        // Card 2: Accessibility (Touch / Keyboard Control)
        LinearLayout a11yCard = createCard(root, "Kontrol Sentuh & Keyboard (Accessibility)");

        a11yStatusText = new TextView(this);
        a11yStatusText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        LinearLayout.LayoutParams aLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        aLp.bottomMargin = dp(10);
        a11yCard.addView(a11yStatusText, aLp);

        openA11yBtn = createSmallButton("Buka Pengaturan Accessibility", ACCENT_AMBER);
        openA11yBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                try {
                    startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS));
                    Toast.makeText(MainActivity.this,
                            "Aktifkan \"CFRD Remote Control\" di daftar layanan",
                            Toast.LENGTH_LONG).show();
                } catch (Exception e) {
                    Toast.makeText(MainActivity.this, "Tidak bisa membuka Pengaturan Accessibility", Toast.LENGTH_SHORT).show();
                }
            }
        });
        a11yCard.addView(openA11yBtn);

        // Card 3: Server Configuration
        LinearLayout cfgCard = createCard(root, "Pengaturan Server");

        // Password row with random generator button
        TextView pwLbl = new TextView(this);
        pwLbl.setText("Password Akses Client");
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
        passwordInput.setHint("Masukkan password");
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

        Button genPwBtn = createSmallButton("Acak", Color.parseColor("#334155"));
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
        tmLbl.setText("Mode Koneksi / Tunnel");
        tmLbl.setTextColor(TEXT_MUTED);
        tmLbl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        LinearLayout.LayoutParams tmLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        tmLp.topMargin = dp(4);
        tmLp.bottomMargin = dp(4);
        cfgCard.addView(tmLbl, tmLp);

        tunnelSpinner = new Spinner(this);
        String[] tunnelOptions = new String[] {
                "Cloudflare Quick Tunnel (Otomatis, Gratis)",
                "Cloudflare Named Tunnel (Token Zero Trust)",
                "Tailscale Direct P2P (WireGuard VPN)",
                "Wi-Fi / LAN Lokal Saja (Tanpa Tunnel)"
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
                "Domain Publik (opsional, untuk ditampilkan di status)",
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
                "Port WebSocket Lokal",
                "8443",
                InputType.TYPE_CLASS_NUMBER);

        // Big Start / Stop button
        startStopBtn = new Button(this);
        startStopBtn.setText("Mulai Server");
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

        // Quick guide footer
        TextView tips = new TextView(this);
        tips.setText("Tips Kontrol dari Client (Windows / macOS / Ubuntu / Android):\n"
                + "• Klik Kiri / Geser = Sentuh & Geser layar\n"
                + "• Tahan Klik Kiri = Long-press\n"
                + "• Klik Kanan atau Esc = Tombol Back Android\n"
                + "• Klik Tengah atau Super/Home = Tombol Home Android\n"
                + "• Scroll Mouse = Geser halaman atas/bawah");
        tips.setTextColor(TEXT_MUTED);
        tips.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        tips.setLineSpacing(dp(2), 1.0f);
        root.addView(tips);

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
        tunnelSpinner.setSelection(prefs.getInt("tunnel_idx", 0));
        tokenInput.setText(prefs.getString("tunnel_token", ""));
        publicUrlInput.setText(prefs.getString("public_url", ""));
    }

    private void saveSettings() {
        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        prefs.edit()
                .putString("password", passwordInput.getText().toString().trim())
                .putInt("port", parsePort())
                .putInt("tunnel_idx", tunnelSpinner.getSelectedItemPosition())
                .putString("tunnel_token", tokenInput.getText().toString().trim())
                .putString("public_url", publicUrlInput.getText().toString().trim())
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
            a11yStatusText.setText("●  AKTIF — Klien dapat mengontrol sentuhan, geser, scroll & ketik.");
            a11yStatusText.setTextColor(ACCENT_GREEN);
            openA11yBtn.setText("Pengaturan Accessibility");
            openA11yBtn.setBackground(roundedBox(Color.parseColor("#334155"), 0, 8));
        } else {
            a11yStatusText.setText("●  BELUM AKTIF — Aktifkan \"CFRD Remote Control\" agar klien bisa mengklik & mengetik (tanpa ini hanya tampil layar).");
            a11yStatusText.setTextColor(ACCENT_AMBER);
            openA11yBtn.setText("Aktifkan Kontrol Sentuh (Accessibility)");
            openA11yBtn.setBackground(roundedBox(ACCENT_AMBER, 0, 8));
        }
    }

    private void beginStartFlow() {
        String pw = passwordInput.getText().toString().trim();
        if (pw.isEmpty()) {
            Toast.makeText(this, "Password tidak boleh kosong", Toast.LENGTH_SHORT).show();
            return;
        }
        if ("named".equals(selectedTunnelMode()) && tokenInput.getText().toString().trim().isEmpty()) {
            Toast.makeText(this, "Masukkan Cloudflare Tunnel Token terlebih dahulu", Toast.LENGTH_SHORT).show();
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
            Toast.makeText(this, "MediaProjection tidak didukung perangkat ini", Toast.LENGTH_LONG).show();
            return;
        }
        startActivityForResult(mpm.createScreenCaptureIntent(), REQ_MEDIA_PROJECTION);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_POST_NOTIFICATIONS) {
            // Proceed to screen capture consent even if notification permission was declined
            requestMediaProjectionConsent();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_MEDIA_PROJECTION) {
            if (resultCode != RESULT_OK || data == null) {
                Toast.makeText(this, "Izin berbagi layar dibatalkan", Toast.LENGTH_SHORT).show();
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
        currentWsUrl = (wsUrl != null) ? wsUrl : "";
        String liveTsIp = ScreenCaptureService.getTailscaleIpv4Address();
        currentTsUrl = (tailscaleUrl != null && !tailscaleUrl.isEmpty())
                ? tailscaleUrl
                : (liveTsIp.isEmpty() ? "" : ("ws://" + liveTsIp + ":" + parsePort() + "/ws"));
        currentLanUrl = (lanUrl != null && !lanUrl.isEmpty())
                ? lanUrl
                : ("ws://" + ScreenCaptureService.getLocalIpv4Address() + ":" + parsePort() + "/ws");

        if (running) {
            statusBadge.setText("●  ONLINE");
            statusBadge.setTextColor(ACCENT_GREEN);
            startStopBtn.setText("Hentikan Server");
            startStopBtn.setBackground(roundedBox(ACCENT_RED, 0, 12));
        } else {
            statusBadge.setText("●  OFFLINE");
            statusBadge.setTextColor(TEXT_MUTED);
            startStopBtn.setText("Mulai Server");
            startStopBtn.setBackground(roundedBox(ACCENT_GREEN, 0, 12));
        }

        statusDetail.setText(statusText != null ? statusText : "");
        if (!currentWsUrl.isEmpty()) {
            cfUrlText.setText("Cloudflare: " + currentWsUrl);
            cfUrlText.setTextColor(ACCENT_GREEN);
            copyCfBtn.setEnabled(true);
            copyCfBtn.setBackground(roundedBox(ACCENT_BLUE, 0, 8));
        } else {
            cfUrlText.setText("Cloudflare: (tidak aktif / mode Tailscale & LAN)");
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
            tsUrlText.setText("Tailscale: (VPN Tailscale belum aktif)");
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
            Toast.makeText(this, "Disalin: " + text, Toast.LENGTH_SHORT).show();
        }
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
