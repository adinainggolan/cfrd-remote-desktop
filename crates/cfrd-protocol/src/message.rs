use serde::{Deserialize, Serialize};

use crate::input::InputEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    /// H.264 inter-frame video codec (lowest bandwidth for smooth 30-60 FPS over Cloudflare Tunnel).
    H264,
    /// Dirty-Tile JPEG region delta (sends only changed 128x128 screen tiles; ultra-sharp text).
    DeltaTiles,
    /// Classic full-frame JPEG.
    Mjpeg,
}

impl Default for VideoCodec {
    fn default() -> Self {
        Self::H264
    }
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264 Video",
            VideoCodec::DeltaTiles => "Delta Tiles",
            VideoCodec::Mjpeg => "MJPEG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameEncoding {
    Jpeg,
    H264 { is_keyframe: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyTile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub jpeg_data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSettings {
    pub codec: VideoCodec,
    /// Quality from 20 to 95 (JPEG quality for DeltaTiles/MJPEG; bitrate level for H.264).
    pub quality: u8,
    /// Target maximum frames per second (5 to 60).
    pub max_fps: u8,
    /// Resolution scaling percentage (50, 75, or 100).
    pub scale_percent: u8,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            codec: VideoCodec::H264,
            quality: 68,
            max_fps: 60,
            scale_percent: 100,
        }
    }
}

impl StreamSettings {
    pub fn clamped(self) -> Self {
        Self {
            codec: self.codec,
            quality: self.quality.clamp(20, 95),
            max_fps: self.max_fps.clamp(5, 60),
            scale_percent: self.scale_percent.clamp(25, 100),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerMessage {
    AuthChallenge {
        protocol_version: u32,
        nonce: [u8; 32],
    },
    AuthResult {
        ok: bool,
        width: u32,
        height: u32,
        hostname: String,
        display_backend: String,
        message: String,
    },
    VideoFrame {
        frame_id: u64,
        width: u32,
        height: u32,
        encoding: FrameEncoding,
        data: Vec<u8>,
    },
    TileFrame {
        frame_id: u64,
        screen_width: u32,
        screen_height: u32,
        is_full: bool,
        tiles: Vec<DirtyTile>,
    },
    Pong {
        timestamp_ms: u64,
    },
    ServerNotice {
        message: String,
    },
    /// Reports whether the remote desktop session is currently locked (e.g. GNOME Wayland lock screen).
    SessionState {
        locked: bool,
        message: String,
    },
    /// Response to `ClientMessage::UnlockSession`.
    UnlockResult {
        ok: bool,
        message: String,
    },
    /// Pushed when Ubuntu server clipboard changes (or in response to `ClientMessage::ClipboardGet`).
    ClipboardText {
        text: String,
    },
    /// Response to `ClientMessage::FileList`.
    FileListResult {
        path: String,
        parent_path: Option<String>,
        entries: Vec<FileEntry>,
        error: Option<String>,
    },
    /// Progress/completion ack for chunked client -> server file upload.
    FileUploadAck {
        transfer_id: u64,
        received_bytes: u64,
        done: bool,
        saved_path: Option<String>,
        error: Option<String>,
    },
    /// Chunked server -> client file download payload.
    FileDownloadChunk {
        transfer_id: u64,
        file_name: String,
        total_size: u64,
        offset: u64,
        data: Vec<u8>,
        eof: bool,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientMessage {
    AuthResponse {
        protocol_version: u32,
        response: [u8; 32],
        client_name: String,
    },
    Input(InputEvent),
    FrameAck {
        frame_id: u64,
    },
    UpdateSettings(StreamSettings),
    Ping {
        timestamp_ms: u64,
    },
    RequestKeyFrame,
    /// Request to lock the remote desktop screen.
    LockSession,
    /// Request to unlock the remote Ubuntu session using the user's real OS login password (verified via PAM/sudo).
    UnlockSession {
        os_password: String,
    },
    /// Push text to Ubuntu server clipboard.
    ClipboardSet {
        text: String,
    },
    /// Request current Ubuntu server clipboard text.
    ClipboardGet,
    /// List files in a directory on Ubuntu server (`""` = `$HOME`).
    FileList {
        path: String,
    },
    /// Begin uploading a file from client to Ubuntu server (`dir_path == ""` -> `~/Downloads`).
    FileUploadStart {
        transfer_id: u64,
        dir_path: String,
        file_name: String,
        total_size: u64,
    },
    /// Upload next chunk of file data.
    FileUploadChunk {
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
        eof: bool,
    },
    /// Request server to stream a remote file back in chunks.
    FileDownloadRequest {
        transfer_id: u64,
        remote_path: String,
    },
    /// Inform server of the client viewport pixel size so stream resolution adapts dynamically
    /// (`width == 0 || height == 0` disables viewport cap and restores full scale).
    SetClientViewport {
        width: u32,
        height: u32,
    },
}

fn bincode_decode_options() -> impl bincode::Options {
    use bincode::Options;
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(crate::MAX_MESSAGE_BYTES as u64)
}

impl ServerMessage {
    pub fn to_bytes(&self) -> Result<Vec<u8>, bincode::Error> {
        bincode::serialize(self)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, bincode::Error> {
        use bincode::Options;
        if bytes.len() > crate::MAX_MESSAGE_BYTES {
            return Err(Box::new(bincode::ErrorKind::SizeLimit));
        }
        bincode_decode_options().deserialize(bytes)
    }
}

impl ClientMessage {
    pub fn to_bytes(&self) -> Result<Vec<u8>, bincode::Error> {
        bincode::serialize(self)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, bincode::Error> {
        use bincode::Options;
        if bytes.len() > crate::MAX_MESSAGE_BYTES {
            return Err(Box::new(bincode::ErrorKind::SizeLimit));
        }
        bincode_decode_options().deserialize(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{KeyCode, MouseButton};

    #[test]
    fn roundtrip_server_and_client_messages() {
        let frame = ServerMessage::VideoFrame {
            frame_id: 42,
            width: 1920,
            height: 1080,
            encoding: FrameEncoding::H264 { is_keyframe: true },
            data: vec![0, 0, 0, 1, 0x67],
        };
        let bytes = frame.to_bytes().unwrap();
        let decoded = ServerMessage::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, frame);

        let tiles = ServerMessage::TileFrame {
            frame_id: 43,
            screen_width: 1920,
            screen_height: 1080,
            is_full: false,
            tiles: vec![DirtyTile {
                x: 128,
                y: 256,
                width: 128,
                height: 128,
                jpeg_data: vec![0xFF, 0xD8, 0xFF, 0xD9],
            }],
        };
        let tbytes = tiles.to_bytes().unwrap();
        assert_eq!(ServerMessage::from_bytes(&tbytes).unwrap(), tiles);

        let input = ClientMessage::Input(InputEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
        });
        let ibytes = input.to_bytes().unwrap();
        assert_eq!(ClientMessage::from_bytes(&ibytes).unwrap(), input);

        let key = ClientMessage::Input(InputEvent::Key {
            code: KeyCode::C,
            pressed: true,
        });
        let kbytes = key.to_bytes().unwrap();
        assert_eq!(ClientMessage::from_bytes(&kbytes).unwrap(), key);

        let clip = ServerMessage::ClipboardText {
            text: "Halo dari Ubuntu!".into(),
        };
        assert_eq!(
            ServerMessage::from_bytes(&clip.to_bytes().unwrap()).unwrap(),
            clip
        );

        let flist = ServerMessage::FileListResult {
            path: "/home/user".into(),
            parent_path: Some("/home".into()),
            entries: vec![FileEntry {
                name: "report.pdf".into(),
                is_dir: false,
                size: 4096,
            }],
            error: None,
        };
        assert_eq!(
            ServerMessage::from_bytes(&flist.to_bytes().unwrap()).unwrap(),
            flist
        );

        let up = ClientMessage::FileUploadChunk {
            transfer_id: 7,
            offset: 0,
            data: vec![1, 2, 3, 4],
            eof: true,
        };
        assert_eq!(
            ClientMessage::from_bytes(&up.to_bytes().unwrap()).unwrap(),
            up
        );
    }
}
