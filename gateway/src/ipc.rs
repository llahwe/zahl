use anyhow::{anyhow, Context, Result};
use prost::Message;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use uuid::Uuid;
use zahl_proto::v1::{core_request, CoreRequest, CoreResponse};

/// Persistent length-prefixed Protobuf IPC client talking to OCaml `zahl-be-core`.
pub struct CoreClient {
    socket_path: PathBuf,
    conn: Mutex<Option<UnixStream>>,
}

impl CoreClient {
    pub fn new(socket_path: impl AsRef<Path>) -> Self {
        Self {
            socket_path: socket_path.as_ref().to_path_buf(),
            conn: Mutex::new(None),
        }
    }

    /// Clean single-attempt RPC with automatic one-shot reconnect on broken pipe.
    pub async fn request(
        &self,
        actor_id: impl Into<String>,
        payload: core_request::Payload,
    ) -> Result<CoreResponse> {
        let req = CoreRequest {
            request_id: Uuid::now_v7().to_string(),
            actor_id: actor_id.into(),
            payload: Some(payload),
        };
        let encoded = req.encode_to_vec();
        let len_prefix = (encoded.len() as u32).to_be_bytes();

        let mut guard = self.conn.lock().await;
        if let Some(stream) = guard.as_mut() {
            if let Ok(resp) = Self::send_and_recv(stream, &len_prefix, &encoded).await {
                return Ok(resp);
            }
            *guard = None;
        }

        let mut fresh = UnixStream::connect(&self.socket_path)
            .await
            .with_context(|| {
                format!(
                    "Failed to connect to zahl-be-core Unix socket at {}",
                    self.socket_path.display()
                )
            })?;
        let resp = Self::send_and_recv(&mut fresh, &len_prefix, &encoded).await?;
        *guard = Some(fresh);
        Ok(resp)
    }

    async fn send_and_recv(
        stream: &mut UnixStream,
        len_prefix: &[u8; 4],
        encoded: &[u8],
    ) -> Result<CoreResponse> {
        stream.write_all(len_prefix).await?;
        stream.write_all(encoded).await?;
        stream.flush().await?;

        let mut resp_hdr = [0u8; 4];
        stream.read_exact(&mut resp_hdr).await?;
        let resp_len = u32::from_be_bytes(resp_hdr) as usize;
        if resp_len == 0 || resp_len > 16 * 1024 * 1024 {
            return Err(anyhow!("Invalid CoreResponse frame length: {resp_len}"));
        }
        let mut resp_buf = vec![0u8; resp_len];
        stream.read_exact(&mut resp_buf).await?;
        let decoded = CoreResponse::decode(resp_buf.as_slice())?;
        Ok(decoded)
    }
}
