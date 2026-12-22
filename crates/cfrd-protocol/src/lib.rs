pub mod auth;
pub mod input;
pub mod message;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024; // 16 MiB safety cap

pub use auth::{compute_auth_response, generate_nonce, generate_password, verify_auth_response};
pub use input::{InputEvent, KeyCode, MouseButton};
pub use message::{
    ClientMessage, DirtyTile, FileEntry, FrameEncoding, ServerMessage, StreamSettings, VideoCodec,
};
