use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tokio::fs;
use uuid::Uuid;

/// Content-addressed SHA-256 local filesystem Blobstore with MinHash fingerprinting
/// for Police contraband detection.
#[derive(Clone)]
pub struct BlobStore {
    root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct StoredBlob {
    pub sha256: String,
    pub size_bytes: u64,
    pub fingerprint_minhash: String,
}

impl BlobStore {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    pub fn root_path(&self) -> &Path {
        &self.root
    }

    fn blob_path(&self, sha256: &str) -> Result<PathBuf> {
        if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(anyhow!("Invalid SHA-256 hex digest"));
        }
        Ok(self
            .root
            .join("sha256")
            .join(&sha256[0..2])
            .join(&sha256[2..4])
            .join(sha256))
    }

    /// Atomic write into content-addressed SHA-256 store + compute normalized shingle fingerprint.
    pub async fn put(&self, data: &[u8]) -> Result<StoredBlob> {
        let mut hasher = Sha256::new();
        hasher.update(data);
        let sha256 = hex::encode(hasher.finalize());
        let target = self.blob_path(&sha256)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).await?;
        }
        if !target.exists() {
            let tmp = target.with_extension(format!("tmp-{}", Uuid::new_v4()));
            fs::write(&tmp, data).await?;
            fs::rename(&tmp, &target).await?;
        }
        let fingerprint_minhash = compute_fingerprint(data);
        Ok(StoredBlob {
            sha256,
            size_bytes: data.len() as u64,
            fingerprint_minhash,
        })
    }

    pub async fn get(&self, sha256: &str) -> Result<Vec<u8>> {
        let target = self.blob_path(sha256)?;
        fs::read(&target)
            .await
            .with_context(|| format!("Blob {sha256} not found in store"))
    }

    /// Quarantine / seize contraband blob copy from a citizen workspace directory.
    pub async fn quarantine_citizen_copy(&self, citizen_id: &str, sha256: &str) -> Result<bool> {
        let link = self
            .root
            .join("citizens")
            .join(citizen_id)
            .join(sha256);
        if link.exists() {
            fs::remove_file(&link).await?;
            return Ok(true);
        }
        Ok(false)
    }
}

/// Deterministic normalized-shingle fingerprint (used by Police to detect repackaged contraband).
pub fn compute_fingerprint(data: &[u8]) -> String {
    let text = String::from_utf8_lossy(data);
    let normalized: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.len() < 3 {
        let mut h = Sha256::new();
        h.update(normalized.as_bytes());
        return format!("fp-{}", &hex::encode(h.finalize())[0..24]);
    }
    let mut shingles = BTreeSet::new();
    for win in tokens.windows(3) {
        let mut h = Sha256::new();
        h.update(win.join(" ").as_bytes());
        shingles.insert(hex::encode(&h.finalize()[0..6]));
    }
    let top: Vec<String> = shingles.into_iter().take(4).collect();
    format!("mh-{}", top.join("-"))
}
