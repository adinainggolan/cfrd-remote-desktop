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

fn default_home_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("CFRD_HOME_DIR") {
        let p = PathBuf::from(custom);
        if p.exists() {
            return p;
        }
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

pub fn resolve_directory(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return default_home_dir();
    }
    if trimmed == "~/Downloads" {
        if let Some(d) = dirs::download_dir() {
            return d;
        }
        let h = default_home_dir();
        let candidate = h.join("Downloads");
        if candidate.exists() {
            return candidate;
        }
        return h;
    }
    if trimmed == "~/Desktop" {
        if let Some(d) = dirs::desktop_dir() {
            return d;
        }
        let h = default_home_dir();
        let candidate = h.join("Desktop");
        if candidate.exists() {
            return candidate;
        }
        return h;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return default_home_dir().join(rest);
    }
    PathBuf::from(trimmed)
}

pub fn list_directory(raw_path: &str) -> ServerMessage {
    let target = resolve_directory(raw_path);
    let canonical = fs::canonicalize(&target).unwrap_or(target);
    let display_path = canonical.to_string_lossy().to_string();
    let parent_path = canonical
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|p| !p.is_empty() && p != &display_path);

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

impl UploadManager {
    pub fn start_upload(
        &mut self,
        transfer_id: u64,
        dir_path: &str,
        file_name: &str,
        total_size: u64,
    ) -> ServerMessage {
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

        let target_dir = if dir_path.trim().is_empty() {
            resolve_directory("~/Downloads")
        } else {
            resolve_directory(dir_path)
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
    out_tx: mpsc::UnboundedSender<ServerMessage>,
) {
    let path = resolve_directory(&remote_path);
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
