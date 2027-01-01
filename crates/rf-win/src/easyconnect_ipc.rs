//! Read-only named-pipe client adapter for the optional EasyConnect background
//! agent (`connect-agent`), matching the EasySystem contract in `connect-ipc`
//! and `EasyShell/crates/easydock/src/easyconnect_ipc.rs` (CN-01..CN-03).
//!
//! Uses pure `std::fs::OpenOptions` with zero new dependencies and zero `unsafe`:
//! - Pipe: `\\.\pipe\easyconnect-<lowercase-user>-<session_id>`
//! - Framing: `u32` big-endian length prefix (`1..=1 MiB`) + UTF-8 JSON
//! - Never runs on the UI thread; returns `IpcError::Unavailable` cleanly when
//!   `connect-agent` is absent so EasyFiles remains fully functional locally.

use std::fmt;
use std::fs::OpenOptions;
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

pub const IPC_VERSION: u32 = 1;
pub const MAX_IPC_MESSAGE: usize = 1 << 20;
pub const MAX_PREVIEW_BYTES: u32 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcError {
    Unavailable,
    EmptyFrame,
    FrameTooLarge(usize),
    Io(String),
    Codec(String),
    RemoteError(String),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => write!(f, "easyconnect agent unavailable"),
            Self::EmptyFrame => write!(f, "empty IPC frame"),
            Self::FrameTooLarge(n) => write!(f, "IPC frame too large: {n} bytes"),
            Self::Io(s) => write!(f, "IPC io error: {s}"),
            Self::Codec(s) => write!(f, "IPC codec error: {s}"),
            Self::RemoteError(s) => write!(f, "easyconnect error: {s}"),
        }
    }
}

impl std::error::Error for IpcError {}

/// Formats the per-user, per-session Windows named pipe path identically to `connect-ipc`.
pub fn pipe_name_for(user: &str, session_id: u32) -> String {
    let safe_user: String = user
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    format!(r"\\.\pipe\easyconnect-{safe_user}-{session_id}")
}

/// Encodes one framed IPC message (`u32` big-endian length + JSON body).
pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, IpcError> {
    if payload.is_empty() {
        return Err(IpcError::EmptyFrame);
    }
    if payload.len() > MAX_IPC_MESSAGE {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decodes and validates a big-endian frame length header.
pub fn decode_frame_len(header: [u8; 4]) -> Result<usize, IpcError> {
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(IpcError::EmptyFrame);
    }
    if len > MAX_IPC_MESSAGE {
        return Err(IpcError::FrameTooLarge(len));
    }
    Ok(len)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDto {
    pub device_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRootDto {
    pub root_id: String,
    pub label: String,
    pub writable: bool,
    pub deletable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntryDto {
    pub item_id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: Option<i64>,
}

/// Read-only request subset allowed for EasyFiles browsing client (CN-01..CN-03).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ReadOnlyRequest<'a> {
    Ping,
    Status,
    ListPeers,
    ListRemoteRoots {
        device_id: &'a str,
    },
    ListRemotePage {
        device_id: &'a str,
        root_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        parent_id: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<&'a str>,
        limit: u32,
    },
    StatRemoteItem {
        device_id: &'a str,
        root_id: &'a str,
        item_id: &'a str,
    },
    PreviewRemoteItem {
        device_id: &'a str,
        root_id: &'a str,
        item_id: &'a str,
        max_bytes: u32,
    },
}

/// Matching response subset from `connect-agent`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReadOnlyResponse {
    Pong {
        version: u32,
    },
    Status {
        version: u32,
        device_id: String,
        device_name: String,
        trusted_count: usize,
        active_sessions: usize,
        pending_clipboard: usize,
        listening_port: Option<u16>,
    },
    Peers {
        peers: Vec<PeerDto>,
    },
    RemoteRoots {
        device_id: String,
        roots: Vec<RemoteRootDto>,
    },
    RemotePage {
        device_id: String,
        root_id: String,
        entries: Vec<RemoteEntryDto>,
        next_cursor: Option<String>,
    },
    RemoteStat {
        device_id: String,
        root_id: String,
        entry: RemoteEntryDto,
    },
    RemotePreview {
        device_id: String,
        root_id: String,
        item_id: String,
        mime_type: String,
        data_base64: String,
        truncated: bool,
    },
    Error {
        message: String,
    },
}

/// Sends one read-only request to `pipe_path`. Returns `IpcError::Unavailable`
/// cleanly if `connect-agent` is not running. Blocking — call off the UI thread.
pub fn send_request(pipe_path: &str, req: &ReadOnlyRequest<'_>) -> Result<ReadOnlyResponse, IpcError> {
    let body = serde_json::to_vec(req).map_err(|e| IpcError::Codec(e.to_string()))?;
    let frame = encode_frame(&body)?;
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => IpcError::Unavailable,
            _ => IpcError::Io(e.to_string()),
        })?;
    pipe.write_all(&frame).map_err(|e| IpcError::Io(e.to_string()))?;
    pipe.flush().map_err(|e| IpcError::Io(e.to_string()))?;

    let mut header = [0u8; 4];
    pipe.read_exact(&mut header).map_err(|e| IpcError::Io(e.to_string()))?;
    let len = decode_frame_len(header)?;
    let mut resp_buf = vec![0u8; len];
    pipe.read_exact(&mut resp_buf).map_err(|e| IpcError::Io(e.to_string()))?;
    let parsed: ReadOnlyResponse = serde_json::from_slice(&resp_buf).map_err(|e| IpcError::Codec(e.to_string()))?;
    if let ReadOnlyResponse::Error { message } = parsed {
        return Err(IpcError::RemoteError(message));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_sanitizes_user_and_framing_enforces_limits() {
        assert_eq!(pipe_name_for("Ali User!", 2), r"\\.\pipe\easyconnect-aliuser-2");
        assert_eq!(decode_frame_len(12u32.to_be_bytes()), Ok(12));
        assert_eq!(decode_frame_len(0u32.to_be_bytes()), Err(IpcError::EmptyFrame));
        assert!(matches!(decode_frame_len(((MAX_IPC_MESSAGE + 1) as u32).to_be_bytes()), Err(IpcError::FrameTooLarge(_))));

        let frame = encode_frame(br#"{"cmd":"ping"}"#).unwrap();
        assert_eq!(u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize, frame.len() - 4);
    }

    #[test]
    fn missing_agent_pipe_reports_unavailable_cleanly() {
        let missing = pipe_name_for("nonexistent-rf-test", 999999);
        assert_eq!(send_request(&missing, &ReadOnlyRequest::Ping), Err(IpcError::Unavailable));
    }
}
