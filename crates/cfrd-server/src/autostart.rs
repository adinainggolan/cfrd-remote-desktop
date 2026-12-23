use anyhow::{Context, Result};

use crate::config::{ServerConfig, TunnelMode};

fn build_server_args(cfg: &ServerConfig) -> Vec<String> {
    let mut args = Vec::new();
    let tunnel_str = match cfg.tunnel {
        TunnelMode::Quick => "quick",
        TunnelMode::Named => "named",
        TunnelMode::Tailscale => "tailscale",
        TunnelMode::None => "none",
    };
    args.push("--tunnel".into());
    args.push(tunnel_str.into());
    args.push("--bind".into());
    args.push(cfg.bind.clone());
    args.push("--port".into());
    args.push(cfg.port.to_string());
    if let Some(url) = cfg.public_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--public-url".into());
        args.push(url.into());
    }
    if cfg.tailscale_serve {
        args.push("--tailscale-serve".into());
    }
    if let Some(root) = &cfg.file_root {
        args.push("--file-root".into());
        args.push(root.to_string_lossy().to_string());
    }
    if cfg.disable_file_transfer {
        args.push("--disable-file-transfer".into());
    }
    if cfg.session_timeout_mins > 0 {
        args.push("--session-timeout".into());
        args.push(cfg.session_timeout_mins.to_string());
    }
    if cfg.idle_timeout_mins > 0 {
        args.push("--idle-timeout".into());
        args.push(cfg.idle_timeout_mins.to_string());
    }
    if cfg.max_sessions != 32 {
        args.push("--max-sessions".into());
        args.push(cfg.max_sessions.clamp(1, 64).to_string());
    }
    args
}

pub fn render_linux_systemd_unit(exe_path: &str, cfg: &ServerConfig, password: &str) -> String {
    let args = build_server_args(cfg)
        .into_iter()
        .map(|a| {
            if a.contains(' ') || a.contains('"') {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a
            }
        })
        .collect::<Vec<_>>()
        .join(" ");

    let mut env_lines = vec![
        "Environment=CFRD_HIDE_PASSWORD_LOG=1".to_string(),
        format!("Environment=CFRD_PASSWORD={}", password.replace('\n', "")),
    ];
    if let Some(tok) = cfg.tunnel_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        env_lines.push(format!("Environment=CF_TUNNEL_TOKEN={}", tok.replace('\n', "")));
    }

    format!(
        "[Unit]\n\
Description=CFRD Remote Desktop Server\n\
After=graphical-session.target network-online.target pipewire.service xdg-desktop-portal.service\n\
PartOf=graphical-session.target\n\
\n\
[Service]\n\
Type=simple\n\
{}\n\
ExecStart=\"{}\" {}\n\
Restart=on-failure\n\
RestartSec=3\n\
\n\
[Install]\n\
WantedBy=graphical-session.target\n",
        env_lines.join("\n"),
        exe_path,
        args
    )
}

pub fn install_autostart(cfg: &ServerConfig, password: &str) -> Result<String> {
    let exe = std::env::current_exe().context("Failed to locate current cfrd-server executable")?;
    let exe_str = exe.to_string_lossy().to_string();

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let home = dirs::home_dir().context("Cannot determine $HOME directory")?;
        let unit_dir = home.join(".config/systemd/user");
        std::fs::create_dir_all(&unit_dir)?;
        let unit_path = unit_dir.join("cfrd-server.service");
        let unit_content = render_linux_systemd_unit(&exe_str, cfg, password);
        std::fs::write(&unit_path, unit_content)?;
        let _ = std::fs::set_permissions(&unit_path, std::fs::Permissions::from_mode(0o600));

        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        let status = Command::new("systemctl")
            .args(["--user", "enable", "--now", "cfrd-server.service"])
            .status()
            .context("Failed to run `systemctl --user enable --now cfrd-server.service`")?;

        if !status.success() {
            anyhow::bail!("systemctl --user enable failed (exit {:?}). Pastikan dijalankan dari sesi desktop Ubuntu.", status.code());
        }

        Ok(format!(
            "Auto-start Ubuntu aktif! Service tersimpan di {}",
            unit_path.display()
        ))
    }

    #[cfg(target_os = "windows")]
    {
        use std::process::Command;

        let cfg_dir = dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("cfrd");
        std::fs::create_dir_all(&cfg_dir)?;
        let cmd_path = cfg_dir.join("start-cfrd-server.cmd");
        let vbs_path = cfg_dir.join("start-cfrd-server.vbs");

        let args = build_server_args(cfg)
            .into_iter()
            .map(|a| format!("\"{}\"", a.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ");

        let mut cmd_script = String::from("@echo off\r\nset CFRD_HIDE_PASSWORD_LOG=1\r\n");
        cmd_script.push_str(&format!("set \"CFRD_PASSWORD={}\"\r\n", password.replace('"', "")));
        if let Some(tok) = cfg.tunnel_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            cmd_script.push_str(&format!("set \"CF_TUNNEL_TOKEN={}\"\r\n", tok.replace('"', "")));
        }
        cmd_script.push_str(&format!("\"{}\" {}\r\n", exe_str, args));
        std::fs::write(&cmd_path, cmd_script)?;

        let vbs_script = format!(
            "Set WshShell = CreateObject(\"WScript.Shell\")\r\nWshShell.Run \"\"\"{}\"\"\", 0, False\r\n",
            cmd_path.display()
        );
        std::fs::write(&vbs_path, vbs_script)?;

        let reg_val = format!("wscript.exe \"{}\"", vbs_path.display());
        let status = Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "CFRDServer",
                "/t",
                "REG_SZ",
                "/d",
                &reg_val,
                "/f",
            ])
            .status()
            .context("Failed to register Windows startup entry via reg.exe")?;

        if !status.success() {
            anyhow::bail!("reg add failed with exit code {:?}", status.code());
        }

        Ok(format!(
            "Auto-start Windows aktif! Launcher: {} (Registry HKCU\\...\\Run\\CFRDServer)",
            vbs_path.display()
        ))
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let home = dirs::home_dir().context("Cannot determine $HOME directory")?;
        let agents_dir = home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents_dir)?;
        let plist_path = agents_dir.join("com.cfrd.server.plist");

        let mut prog_args = vec![exe_str];
        prog_args.extend(build_server_args(cfg));
        let args_xml = prog_args
            .iter()
            .map(|a| format!("        <string>{}</string>", xml_escape(a)))
            .collect::<Vec<_>>()
            .join("\n");

        let mut env_xml = format!(
            "        <key>CFRD_HIDE_PASSWORD_LOG</key>\n        <string>1</string>\n        <key>CFRD_PASSWORD</key>\n        <string>{}</string>",
            xml_escape(password)
        );
        if let Some(tok) = cfg.tunnel_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            env_xml.push_str(&format!(
                "\n        <key>CF_TUNNEL_TOKEN</key>\n        <string>{}</string>",
                xml_escape(tok)
            ));
        }

        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
    <key>Label</key>\n\
    <string>com.cfrd.server</string>\n\
    <key>ProgramArguments</key>\n\
    <array>\n\
{args_xml}\n\
    </array>\n\
    <key>EnvironmentVariables</key>\n\
    <dict>\n\
{env_xml}\n\
    </dict>\n\
    <key>RunAtLoad</key>\n\
    <true/>\n\
    <key>KeepAlive</key>\n\
    <true/>\n\
</dict>\n\
</plist>\n"
        );
        std::fs::write(&plist_path, plist)?;
        let _ = std::fs::set_permissions(&plist_path, std::fs::Permissions::from_mode(0o600));

        let _ = Command::new("launchctl")
            .args(["unload", "-w", &plist_path.to_string_lossy()])
            .status();
        let _ = Command::new("launchctl")
            .args(["load", "-w", &plist_path.to_string_lossy()])
            .status();

        Ok(format!(
            "Auto-start macOS aktif! LaunchAgent tersimpan di {}",
            plist_path.display()
        ))
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (exe_str, cfg, password);
        anyhow::bail!("Auto-start CLI tidak didukung pada OS ini (gunakan pengaturan aplikasi Android).")
    }
}

pub fn uninstall_autostart() -> Result<String> {
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;

        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", "cfrd-server.service"])
            .status();
        if let Some(home) = dirs::home_dir() {
            let unit_path = home.join(".config/systemd/user/cfrd-server.service");
            if unit_path.exists() {
                let _ = std::fs::remove_file(&unit_path);
            }
        }
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        Ok("Auto-start Ubuntu (cfrd-server.service) telah dinonaktifkan dan dihapus.".into())
    }

    #[cfg(target_os = "windows")]
    {
        use std::process::Command;

        let _ = Command::new("reg")
            .args([
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "CFRDServer",
                "/f",
            ])
            .status();
        if let Some(dir) = dirs::config_dir() {
            let _ = std::fs::remove_file(dir.join("cfrd/start-cfrd-server.cmd"));
            let _ = std::fs::remove_file(dir.join("cfrd/start-cfrd-server.vbs"));
        }
        Ok("Auto-start Windows (HKCU\\...\\Run\\CFRDServer) telah dihapus.".into())
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;

        if let Some(home) = dirs::home_dir() {
            let plist_path = home.join("Library/LaunchAgents/com.cfrd.server.plist");
            let _ = Command::new("launchctl")
                .args(["unload", "-w", &plist_path.to_string_lossy()])
                .status();
            if plist_path.exists() {
                let _ = std::fs::remove_file(&plist_path);
            }
        }
        Ok("Auto-start macOS (com.cfrd.server.plist) telah dihapus.".into())
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        anyhow::bail!("Auto-start CLI tidak didukung pada OS ini.")
    }
}

pub fn autostart_status() -> String {
    #[cfg(target_os = "linux")]
    {
        let exists = dirs::home_dir()
            .map(|h| h.join(".config/systemd/user/cfrd-server.service").exists())
            .unwrap_or(false);
        if exists {
            "Auto-start Ubuntu: TERPASANG (~/.config/systemd/user/cfrd-server.service)".into()
        } else {
            "Auto-start Ubuntu: BELUM TERPASANG".into()
        }
    }

    #[cfg(target_os = "windows")]
    {
        let out = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "CFRDServer",
            ])
            .output();
        if out.map(|o| o.status.success()).unwrap_or(false) {
            "Auto-start Windows: TERPASANG (HKCU\\...\\Run\\CFRDServer)".into()
        } else {
            "Auto-start Windows: BELUM TERPASANG".into()
        }
    }

    #[cfg(target_os = "macos")]
    {
        let exists = dirs::home_dir()
            .map(|h| h.join("Library/LaunchAgents/com.cfrd.server.plist").exists())
            .unwrap_or(false);
        if exists {
            "Auto-start macOS: TERPASANG (~/Library/LaunchAgents/com.cfrd.server.plist)".into()
        } else {
            "Auto-start macOS: BELUM TERPASANG".into()
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        "Auto-start CLI: tidak berlaku di platform ini".into()
    }
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BackendChoice, CodecChoice};

    #[test]
    fn renders_clean_systemd_unit_with_hidden_password_log() {
        let cfg = ServerConfig {
            bind: "127.0.0.1".into(),
            port: 8443,
            password: None,
            tunnel: TunnelMode::Tailscale,
            tunnel_token: None,
            public_url: None,
            cloudflared_bin: "cloudflared".into(),
            tailscale_bin: "tailscale".into(),
            tailscale_serve: false,
            backend: BackendChoice::Auto,
            codec: CodecChoice::H264,
            quality: 68,
            fps: 60,
            scale: 100,
            file_root: None,
            disable_file_transfer: false,
            session_timeout_mins: 0,
            idle_timeout_mins: 0,
            max_sessions: 32,
            install_autostart: false,
            uninstall_autostart: false,
            autostart_status: false,
        };
        let unit = render_linux_systemd_unit("/usr/local/bin/cfrd-server", &cfg, "SecretPass!");
        assert!(unit.contains("[Unit]"));
        assert!(unit.contains("Environment=CFRD_HIDE_PASSWORD_LOG=1"));
        assert!(unit.contains("Environment=CFRD_PASSWORD=SecretPass!"));
        assert!(unit.contains("--tunnel tailscale"));
        assert!(unit.contains("WantedBy=graphical-session.target"));
    }
}
