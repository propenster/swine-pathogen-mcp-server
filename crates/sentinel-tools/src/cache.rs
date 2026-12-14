//! Content-addressed result cache.
//!
//! Keyed on (tool, tool version, arguments, input digest). Including the tool
//! version is what keeps a MAFFT or IQ-TREE upgrade from silently serving
//! results produced by the old binary.

use serde::{de::DeserializeOwned, Serialize};
use std::path::{Path, PathBuf};

pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn key(tool: &str, version: &str, args: &[String], input_digest: &str) -> String {
        let mut h = blake3::Hasher::new();
        h.update(tool.as_bytes());
        h.update(b"\0");
        h.update(version.as_bytes());
        h.update(b"\0");
        for a in args {
            h.update(a.as_bytes());
            h.update(b"\0");
        }
        h.update(input_digest.as_bytes());
        h.finalize().to_hex().to_string()
    }

    fn path(&self, key: &str) -> PathBuf {
        // Two-level fan-out keeps directory sizes sane once a corpus-wide run
        // has produced tens of thousands of entries.
        self.root.join(&key[0..2]).join(&key[2..4]).join(key)
    }

    pub async fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let bytes = tokio::fs::read(self.path(key)).await.ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub async fn put<T: Serialize>(&self, key: &str, value: &T) -> std::io::Result<()> {
        let p = self.path(key);
        if let Some(parent) = p.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let bytes = serde_json::to_vec(value)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        // Write-then-rename so a crash mid-write cannot leave a truncated entry
        // that later deserialises into a plausible-looking wrong answer.
        let tmp = p.with_extension("tmp");
        tokio::fs::write(&tmp, &bytes).await?;
        tokio::fs::rename(&tmp, &p).await
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_version_participates_in_the_key() {
        let args = vec!["-nt".to_string()];
        let a = Cache::key("iqtree2", "2.2.0", &args, "abc");
        let b = Cache::key("iqtree2", "2.3.0", &args, "abc");
        assert_ne!(a, b, "upgrading the binary must invalidate cached results");
    }

    #[test]
    fn arguments_participate_in_the_key() {
        let a = Cache::key("mafft", "7.5", &["--auto".into()], "abc");
        let b = Cache::key("mafft", "7.5", &["--localpair".into()], "abc");
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let c = Cache::new(dir.path());
        let k = Cache::key("t", "1", &[], "d");
        assert!(c.get::<String>(&k).await.is_none());
        c.put(&k, &"hello".to_string()).await.unwrap();
        assert_eq!(c.get::<String>(&k).await.as_deref(), Some("hello"));
    }
}
