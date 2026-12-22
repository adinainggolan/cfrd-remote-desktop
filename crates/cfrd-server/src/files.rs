use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use cfrd_protocol::{FileEntry, ServerMessage};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

pub const FILE_CHUNK_SIZE: usize = 256 * 1024; // 256 KiB per WebSocket chunk
pub const MAX_TRANSFER_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB safety cap
const MAX_DIR_ENTRIES: usize = 2000;
const MAX_ACTIVE_UPLOADS: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct FilePolicy {
    /// Confine all file operations to this directory (defaults to `$HOME` / `CFRD_HOME_DIR`).
    pub root: Option<PathBuf>,
    /// When true, all file listing, upload, and download requests are rejected.
    pub disabled: bool,
}

impl FilePolicy {
    pub fn effective_root(&self) -> PathBuf {
        let base = self.root.clone().unwrap_or_else(default_home_dir);
        fs::canonicalize(&base).unwrap_or(base)
    }
}

fn default_home_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("CFRD_HOME_DIR") {
        let p = PathBuf::from(custom);
        if p.exists() {
            return p;
        }
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

pub fn resolve_directory_with_root(raw: &str, root: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return root.to_path_buf();
    }
    if trimmed == "~/Downloads" {
        if let Some(d) = dirs::download_dir() {
            if d.starts_with(root) {
                return d;
            }
        }
        let candidate = root.join("Downloads");
        if candidate.exists() {
            return candidate;
        }
        return root.to_path_buf();
    }
    if trimmed == "~/Desktop" {
        if let Some(d) = dirs::desktop_dir() {
            if d.starts_with(root) {
                return d;
            }
        }
        let candidate = root.join("Desktop");
        if candidate.exists() {
            return candidate;
        }
        return root.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return root.join(rest);
    }
    let p = PathBuf::from(trimmed);
    if p.is_relative() {
        root.join(p)
    } else {
        p
    }
}

pub fn resolve_directory(raw: &str) -> PathBuf {
    resolve_directory_with_root(raw, &default_home_dir())
}

/// Resolve and verify that `raw` stays strictly inside `policy.effective_root()`.
fn resolve_confined_path(
    raw: &str,
    policy: &FilePolicy,
    must_exist: bool,
) -> Result<(PathBuf, PathBuf), String> {
    if policy.disabled {
        return Err("Transfer file dinonaktifkan oleh konfigurasi server.".into());
    }
    let root = policy.effective_root();
    let candidate = resolve_directory_with_root(raw, &root);

    if must_exist {
        let canonical = fs::canonicalize(&candidate)
            .map_err(|err| format!("Path tidak ditemukan atau tidak dapat diakses: {err}"))?;
        if !canonical.starts_with(&root) {
            return Err("Akses ditolak: path berada di luar direktori yang diizinkan.".into());
        }
        return Ok((root, canonical));
    }

    // For upload target directories that may not exist yet, canonicalize nearest existing ancestor.
    let mut existing = candidate.as_path();
    let mut tail_components: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Err("Path tujuan tidak valid.".into());
        };
        if name == ".." || name == "." {
            return Err("Path tujuan tidak boleh mengandung komponen '..' atau '.'.".into());
        }
        tail_components.push(name.to_os_string());
        existing = existing
            .parent()
            .ok_or_else(|| "Path tujuan tidak valid.".to_string())?;
    }
    let mut resolved = fs::canonicalize(existing)
        .map_err(|err| format!("Direktori induk tidak dapat diakses: {err}"))?;
    if !resolved.starts_with(&root) {
        return Err("Akses ditolak: path tujuan berada di luar direktori yang diizinkan.".into());
    }
    for comp in tail_components.into_iter().rev() {
        resolved.push(comp);
    }
    Ok((root, resolved))
}

pub fn list_directory(raw_path: &str, policy: &FilePolicy) -> ServerMessage {
    let (root, canonical) = match resolve_confined_path(raw_path, policy, true) {
        Ok(pair) => pair,
        Err(err) => {
            return ServerMessage::FileListResult {
                path: raw_path.to_string(),
                parent_path: None,
                entries: Vec::new(),
                error: Some(err),
            };
        }
    };
    let display_path = canonical.to_string_lossy().to_string();
    let parent_path = if canonical == root {
        None
    } else {
        canonical
            .parent()
            .filter(|p| p.starts_with(&root))
            .map(|p| p.to_string_lossy().to_string())
            .filter(|p| !p.is_empty() && p != &display_path)
    };

    let read_dir = match fs::read_dir(&canonical) {
        Ok(rd) => rd,
        Err(err) => {
            return ServerMessage::FileListResult {
                path: display_path,
                parent_path,
                entries: Vec::new(),
                error: Some(format!("Gagal membaca folder: {err}")),
            };
        }
    };

    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        entries.push(FileEntry { name, is_dir, size });
        if entries.len() >= MAX_DIR_ENTRIES {
            break;
        }
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    ServerMessage::FileListResult {
        path: display_path,
        parent_path,
        entries,
        error: None,
    }
}

fn sanitize_filename(raw: &str) -> Option<String> {
    let base = Path::new(raw).file_name()?.to_string_lossy().trim().to_string();
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        None
    } else {
        Some(clean)
    }
}

fn unique_dest_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(file_name);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let ext = p.extension().and_then(|s| s.to_str());
    for i in 1..=999 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{file_name}.new"))
}

struct ActiveUpload {
    file: File,
    dest_path: PathBuf,
    total_size: u64,
    received: u64,
}

#[derive(Default)]
pub struct UploadManager {
    active: HashMap<u64, ActiveUpload>,
}

impl Drop for UploadManager {
    fn drop(&mut self) {
        for (_, up) in self.active.drain() {
            drop(up.file);
            let _ = fs::remove_file(up.dest_path);
        }
    }
}

impl UploadManager {
    pub fn start_upload(
        &mut self,
        transfer_id: u64,
        dir_path: &str,
        file_name: &str,
        total_size: u64,
        policy: &FilePolicy,
    ) -> ServerMessage {
        if policy.disabled {
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: None,
                error: Some("Transfer file dinonaktifkan oleh konfigurasi server.".into()),
            };
        }

        if self.active.len() >= MAX_ACTIVE_UPLOADS {
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: None,
                error: Some("Terlalu banyak upload aktif bersamaan.".into()),
            };
        }

        if total_size > MAX_TRANSFER_BYTES {
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: None,
                error: Some("Ukuran file melebihi batas 512 MiB.".into()),
            };
        }

        let Some(clean_name) = sanitize_filename(file_name) else {
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: None,
                error: Some("Nama file tidak valid.".into()),
            };
        };

        let raw_dir = if dir_path.trim().is_empty() {
            "~/Downloads"
        } else {
            dir_path
        };
        let target_dir = match resolve_confined_path(raw_dir, policy, false) {
            Ok((_root, dir)) => dir,
            Err(err) => {
                return ServerMessage::FileUploadAck {
                    transfer_id,
                    received_bytes: 0,
                    done: true,
                    saved_path: None,
                    error: Some(err),
                };
            }
        };
        if let Err(err) = fs::create_dir_all(&target_dir) {
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: None,
                error: Some(format!("Gagal menyiapkan folder tujuan: {err}")),
            };
        }

        let dest_path = unique_dest_path(&target_dir, &clean_name);
        let file = match File::create(&dest_path) {
            Ok(f) => f,
            Err(err) => {
                return ServerMessage::FileUploadAck {
                    transfer_id,
                    received_bytes: 0,
                    done: true,
                    saved_path: None,
                    error: Some(format!("Gagal membuat file di Ubuntu: {err}")),
                };
            }
        };

        if total_size == 0 {
            let saved = dest_path.to_string_lossy().to_string();
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: Some(saved),
                error: None,
            };
        }

        self.active.insert(
            transfer_id,
            ActiveUpload {
                file,
                dest_path,
                total_size,
                received: 0,
            },
        );

        ServerMessage::FileUploadAck {
            transfer_id,
            received_bytes: 0,
            done: false,
            saved_path: None,
            error: None,
        }
    }

    pub fn write_chunk(
        &mut self,
        transfer_id: u64,
        _offset: u64,
        data: &[u8],
        eof: bool,
    ) -> ServerMessage {
        let Some(up) = self.active.get_mut(&transfer_id) else {
            return ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: 0,
                done: true,
                saved_path: None,
                error: Some("Sesi upload tidak ditemukan.".into()),
            };
        };

        if !data.is_empty() {
            if up.received.saturating_add(data.len() as u64) > MAX_TRANSFER_BYTES {
                if let Some(removed) = self.active.remove(&transfer_id) {
                    let _ = fs::remove_file(removed.dest_path);
                }
                return ServerMessage::FileUploadAck {
                    transfer_id,
                    received_bytes: 0,
                    done: true,
                    saved_path: None,
                    error: Some("Upload melebihi batas 512 MiB.".into()),
                };
            }
            if let Err(err) = up.file.write_all(data) {
                if let Some(removed) = self.active.remove(&transfer_id) {
                    let _ = fs::remove_file(removed.dest_path);
                }
                return ServerMessage::FileUploadAck {
                    transfer_id,
                    received_bytes: 0,
                    done: true,
                    saved_path: None,
                    error: Some(format!("Gagal menulis file: {err}")),
                };
            }
            up.received += data.len() as u64;
        }

        let finished = eof || up.received >= up.total_size;
        if finished {
            let received = up.received;
            let _ = up.file.flush();
            let saved = up.dest_path.to_string_lossy().to_string();
            self.active.remove(&transfer_id);
            ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: received,
                done: true,
                saved_path: Some(saved),
                error: None,
            }
        } else {
            ServerMessage::FileUploadAck {
                transfer_id,
                received_bytes: up.received,
                done: false,
                saved_path: None,
                error: None,
            }
        }
    }
}

pub async fn stream_download(
    transfer_id: u64,
    remote_path: String,
    policy: FilePolicy,
    out_tx: mpsc::UnboundedSender<ServerMessage>,
) {
    let path = match resolve_confined_path(&remote_path, &policy, true) {
        Ok((_root, p)) => p,
        Err(err) => {
            let _ = out_tx.send(ServerMessage::FileDownloadChunk {
                transfer_id,
                file_name: "download.bin".to_string(),
                total_size: 0,
                offset: 0,
                data: Vec::new(),
                eof: true,
                error: Some(err),
            });
            return;
        }
    };
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "download.bin".to_string());

    let meta = match tokio::fs::metadata(&path).await {
        Ok(m) => m,
        Err(err) => {
            let _ = out_tx.send(ServerMessage::FileDownloadChunk {
                transfer_id,
                file_name,
                total_size: 0,
                offset: 0,
                data: Vec::new(),
                eof: true,
                error: Some(format!("File tidak ditemukan: {err}")),
            });
            return;
        }
    };

    if !meta.is_file() {
        let _ = out_tx.send(ServerMessage::FileDownloadChunk {
            transfer_id,
            file_name,
            total_size: 0,
            offset: 0,
            data: Vec::new(),
            eof: true,
            error: Some("Path yang dipilih adalah folder, bukan file.".into()),
        });
        return;
    }

    let total_size = meta.len();
    if total_size > MAX_TRANSFER_BYTES {
        let _ = out_tx.send(ServerMessage::FileDownloadChunk {
            transfer_id,
            file_name,
            total_size,
            offset: 0,
            data: Vec::new(),
            eof: true,
            error: Some("Ukuran file melebihi batas 512 MiB.".into()),
        });
        return;
    }

    let mut file = match tokio::fs::File::open(&path).await {
        Ok(f) => f,
        Err(err) => {
            let _ = out_tx.send(ServerMessage::FileDownloadChunk {
                transfer_id,
                file_name,
                total_size,
                offset: 0,
                data: Vec::new(),
                eof: true,
                error: Some(format!("Gagal membuka file: {err}")),
            });
            return;
        }
    };

    if total_size == 0 {
        let _ = out_tx.send(ServerMessage::FileDownloadChunk {
            transfer_id,
            file_name,
            total_size: 0,
            offset: 0,
            data: Vec::new(),
            eof: true,
            error: None,
        });
        return;
    }

    let mut buf = vec![0u8; FILE_CHUNK_SIZE];
    let mut offset: u64 = 0;

    loop {
        match file.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let next_offset = offset + n as u64;
                let eof = next_offset >= total_size;
                let msg = ServerMessage::FileDownloadChunk {
                    transfer_id,
                    file_name: file_name.clone(),
                    total_size,
                    offset,
                    data: buf[..n].to_vec(),
                    eof,
                    error: None,
                };
                if out_tx.send(msg).is_err() {
                    break;
                }
                offset = next_offset;
                if eof {
                    break;
                }
                // Brief yield so real-time mouse/video traffic stays responsive during large downloads
                tokio::task::yield_now().await;
            }
            Err(err) => {
                let _ = out_tx.send(ServerMessage::FileDownloadChunk {
                    transfer_id,
                    file_name,
                    total_size,
                    offset,
                    data: Vec::new(),
                    eof: true,
                    error: Some(format!("Gagal membaca file: {err}")),
                });
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confines_file_access_to_root_and_blocks_traversal() {
        let root = std::env::temp_dir().join(format!("cfrd-sec-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        let policy = FilePolicy {
            root: Some(root.clone()),
            disabled: false,
        };

        // Valid relative & root listing
        match list_directory("", &policy) {
            ServerMessage::FileListResult { error: None, .. } => {}
            other => panic!("expected ok list_directory, got {other:?}"),
        }

        // Traversal outside root must fail
        match list_directory("../../../../etc", &policy) {
            ServerMessage::FileListResult { error: Some(_), .. } => {}
            other => panic!("expected traversal error, got {other:?}"),
        }

        // Upload outside root must fail
        let mut mgr = UploadManager::default();
        match mgr.start_upload(1, "/tmp", "evil.txt", 10, &policy) {
            ServerMessage::FileUploadAck {
                error: Some(_),
                done: true,
                ..
            } => {}
            other => panic!("expected confined upload rejection, got {other:?}"),
        }

        // Disabled policy must reject
        let disabled = FilePolicy {
            root: Some(root.clone()),
            disabled: true,
        };
        match list_directory("", &disabled) {
            ServerMessage::FileListResult { error: Some(_), .. } => {}
            other => panic!("expected disabled error, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }
}
