//! Content-addressed cache compatible with the original resolver's disk layout.
//! Untrusted cache entries are never used as a substitute for signed data.
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::PathBuf,
};

use anyhow::{Result, ensure};
use axum::body::Bytes;
use tokio::{sync::Mutex, task};

use super::{Site, pages};
use crate::{Event, FileEntry, blossom, files, manifest, relay, resolve, ui};

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const EXPANSION_LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Encoding {
    Raw,
    Brotli,
    Gzip,
}

impl Encoding {
    pub(super) fn suffix(self) -> &'static str {
        match self {
            Self::Raw => "",
            Self::Brotli => ".br",
            Self::Gzip => ".gz",
        }
    }

    fn decode(self, raw: &[u8], limit: u64) -> Result<Bytes> {
        let reader: Box<dyn Read + '_> = match self {
            Self::Brotli => Box::new(brotli::Decompressor::new(raw, 4096)),
            Self::Gzip => Box::new(flate2::read::MultiGzDecoder::new(raw)),
            Self::Raw => return Ok(Bytes::copy_from_slice(raw)),
        };
        let mut bytes = vec![];
        reader.take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= limit,
            "Expanded file exceeds size limit"
        );
        Ok(bytes.into())
    }
}

#[derive(Default)]
struct Memory {
    entries: HashMap<(String, Encoding), Bytes>,
    size: usize,
}

impl Memory {
    fn insert(&mut self, hash: String, encoding: Encoding, bytes: Bytes, capacity: usize) {
        if bytes.len() > capacity {
            return;
        }
        // Keep a hard cap on both the byte count and zero-length entries.
        if self.size + bytes.len() > capacity || self.entries.len() >= 4096 {
            self.entries.clear();
            self.size = 0;
        }
        self.size += bytes.len();
        if let Some(old) = self.entries.insert((hash, encoding), bytes) {
            self.size -= old.len();
        }
    }
}

pub(super) struct Cache {
    root: Option<PathBuf>,
    memory: Mutex<Memory>,
    // Concurrent requests for the same digest share one fetch and expansion.
    transfers: [Mutex<()>; 64],
}

impl Cache {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            memory: Mutex::default(),
            transfers: std::array::from_fn(|_| Mutex::new(())),
        }
    }

    fn path(&self, site: &Site, key: &str) -> Option<PathBuf> {
        files::safe_path(
            self.root.as_deref()?,
            &format!("{}/{key}", site.cache_path()),
        )
        .ok()
    }

    async fn read(&self, site: &Site, key: &str) -> Option<Vec<u8>> {
        let path = self.path(site, key)?;
        let meta = tokio::fs::symlink_metadata(&path).await.ok()?;
        if !meta.is_file() {
            return None;
        }
        tokio::fs::read(path).await.ok()
    }

    async fn save(&self, site: &Site, key: &str, data: Bytes) {
        let Some(path) = self.path(site, key) else {
            return;
        };
        // Atomic replacement prevents a second resolver seeing a partial blob
        // or a truncated manifest if this process exits during a write.
        let result = task::spawn_blocking(move || -> std::io::Result<()> {
            let parent = path.parent().unwrap();
            std::fs::create_dir_all(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.write_all(&data)?;
            temp.persist(path)?;
            Ok(())
        })
        .await;
        if let Ok(Err(err)) = result {
            ui::Logger::new("gateway").debug(format!("Cache write failed: {err}"));
        }
    }

    pub(super) async fn save_manifest(&self, site: &Site, event: &Event) {
        if self.root.is_some() {
            let json = serde_json::to_vec_pretty(event).expect("serializable Nostr event");
            self.save(site, "manifest.json", json.into()).await;
        }
    }

    pub(super) async fn load_manifest(&self, site: &Site) -> Option<Event> {
        let bytes = self.read(site, "manifest.json").await?;
        let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        if json["files"].is_array() {
            println!(
                "{}",
                ui::gray("  → Old cache format detected, will refresh")
            );
            return None;
        }
        let event: Event = serde_json::from_value(json).ok()?;
        if manifest::address(&event).ok()? != site.address() || !relay::verify(&event) {
            println!(
                "{}",
                ui::gray("  → Invalid manifest event format, will refresh")
            );
            return None;
        }
        Some(event)
    }

    async fn raw(
        &self,
        site: &Site,
        file: &FileEntry,
        servers: &[String],
        configured: &[String],
    ) -> Option<Bytes> {
        let hash = &file.sha256;
        if let Some(data) = self
            .memory
            .lock()
            .await
            .entries
            .get(&(hash.clone(), Encoding::Raw))
        {
            return Some(data.clone());
        }
        if let Some(raw) = self.read(site, hash).await
            && files::hash(&raw) == *hash
        {
            return Some(raw.into());
        }
        println!(
            "{}",
            ui::gray(format!(
                "  → Downloading {} {}...",
                ui::cyan(ui::safe_text(&file.path)),
                &hash[..10]
            ))
        );
        // A verified cache hit must not wait on metadata discovery. Consult
        // kind 10063 only when downloading a blob with no manifest origins.
        let discovered;
        let servers = if servers.is_empty() {
            discovered = resolve::user_servers(&site.pubkey).await;
            if discovered.is_empty() {
                println!("{}", ui::gray("  → No server list found"));
                configured
            } else {
                println!(
                    "{}",
                    ui::gray(format!(
                        "  → Found server list with {} servers",
                        discovered.len()
                    ))
                );
                &discovered
            }
        } else {
            servers
        };
        for server in servers {
            match blossom::download_from(server, hash).await {
                Ok(Some(data)) => {
                    let bytes = Bytes::from(data);
                    self.save(site, hash, bytes.clone()).await;
                    println!(
                        "{}",
                        ui::gray(format!("  → Downloaded from {}", ui::display_url(server)))
                    );
                    return Some(bytes);
                }
                Ok(None) => {}
                Err(err) => ui::Logger::new("gateway").debug(format!("Download failed: {err}")),
            }
        }
        println!(
            "{}",
            ui::gray(format!(
                "  → Could not download {} from {} servers, trying alternative formats...",
                ui::safe_text(&file.path),
                servers.len()
            ))
        );
        None
    }

    pub(super) async fn blob(
        &self,
        site: &Site,
        file: &FileEntry,
        encoding: Encoding,
        servers: &[String],
        configured: &[String],
    ) -> Option<Bytes> {
        let hash = &file.sha256;
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            ui::Logger::new("gateway").warn("Invalid sha256 in manifest");
            return None;
        }
        let slot = usize::from_str_radix(&hash[..2], 16).unwrap() % self.transfers.len();
        let _fetch = self.transfers[slot].lock().await;
        if let Some(bytes) = self
            .memory
            .lock()
            .await
            .entries
            .get(&(hash.clone(), encoding))
        {
            return Some(bytes.clone());
        }
        let raw = self.raw(site, file, servers, configured).await?;
        self.memory
            .lock()
            .await
            .insert(hash.clone(), Encoding::Raw, raw.clone(), MEMORY_LIMIT);
        if encoding == Encoding::Raw {
            return Some(raw);
        }
        // A manifest signs the compressed digest. Regenerate the expanded
        // bytes on a cold start instead of trusting an unsigned sidecar.
        let expanded = task::spawn_blocking(move || encoding.decode(&raw, EXPANSION_LIMIT)).await;
        let Ok(Ok(bytes)) = expanded else {
            let mut memory = self.memory.lock().await;
            if let Some(old) = memory.entries.remove(&(hash.clone(), Encoding::Raw)) {
                memory.size -= old.len();
            }
            println!(
                "{}",
                ui::gray(format!(
                    "  → {encoding:?} version corrupted, trying alternative formats..."
                ))
            );
            return None;
        };
        println!(
            "{}",
            ui::gray(format!(
                "  → Decompressed {encoding:?} data: {}",
                pages::size(bytes.len() as u64)
            ))
        );
        self.save(site, &format!("{hash}-decompressed"), bytes.clone())
            .await;
        self.memory
            .lock()
            .await
            .insert(hash.clone(), encoding, bytes.clone(), MEMORY_LIMIT);
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn memory_bounds_and_expansion_guard() {
        let mut memory = Memory::default();
        for (hash, text) in [
            ("a", "1234"),
            ("a", "1"),
            ("b", "234"),
            ("c", "5"),
            ("d", "12345"),
        ] {
            memory.insert(
                hash.into(),
                Encoding::Raw,
                Bytes::from_static(text.as_bytes()),
                4,
            );
            assert!(memory.size <= 4);
        }
        assert_eq!(memory.size, 1);
        assert!(memory.entries.contains_key(&("c".into(), Encoding::Raw)));
        let mut writer = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        writer.write_all(b"12345").unwrap();
        let data = writer.finish().unwrap();
        assert!(Encoding::Gzip.decode(&data, 4).is_err());
        assert_eq!(
            Encoding::Gzip.decode(&data, 5).unwrap(),
            b"12345".as_slice()
        );
        assert_eq!(Encoding::Raw.decode(&data, 5).unwrap(), data);
    }

    #[test]
    fn small_blobs_are_bounded_by_entry_count_even_under_the_byte_limit() {
        let mut memory = Memory::default();
        for index in 0..4096u16 {
            let bytes = Bytes::copy_from_slice(&index.to_be_bytes());
            memory.insert(files::hash(&bytes), Encoding::Raw, bytes, MEMORY_LIMIT);
        }
        assert_eq!(memory.entries.len(), 4096);
        assert_eq!(memory.size, 8192);
        let empty = files::hash(b"");
        memory.insert(empty.clone(), Encoding::Raw, Bytes::new(), MEMORY_LIMIT);
        assert_eq!(memory.size, 0);
        assert_eq!(memory.entries.len(), 1);
        assert!(memory.entries.contains_key(&(empty, Encoding::Raw)));
    }

    #[test]
    fn failed_decode_preserves_new_entries_after_cache_eviction() {
        crate::gateway::tests::with_paused_worker(|release| async move {
            let site = Site::target(None, &crate::Config::default()).unwrap();
            let cache = Cache::new(None);
            let raw = Bytes::from_static(b"bad gzip");
            let file = crate::gateway::tests::entry("index.html.gz", &raw);
            cache
                .memory
                .lock()
                .await
                .insert(file.sha256.clone(), Encoding::Raw, raw, MEMORY_LIMIT);
            let decode = cache.blob(&site, &file, Encoding::Gzip, &[], &[]);
            tokio::pin!(decode);
            assert!(futures_util::poll!(&mut decode).is_pending());

            let replacement = Bytes::from_static(b"new entry");
            let replacement_hash = files::hash(&replacement);
            cache.memory.lock().await.insert(
                replacement_hash.clone(),
                Encoding::Raw,
                replacement.clone(),
                replacement.len(),
            );
            release.send(()).unwrap();
            assert!(decode.await.is_none());
            let memory = cache.memory.lock().await;
            assert_eq!(memory.size, replacement.len());
            assert_eq!(memory.entries.len(), 1);
            assert_eq!(
                memory.entries[&(replacement_hash, Encoding::Raw)],
                replacement
            );
        });
    }

    #[tokio::test]
    async fn cache_handles_non_files_and_write_failures() {
        let dir = tempfile::tempdir().unwrap();
        let site = Site::target(None, &crate::Config::default()).unwrap();
        let cache = Cache::new(Some(dir.path().into()));
        let path = cache.path(&site, "manifest.json").unwrap();
        tokio::fs::create_dir_all(&path).await.unwrap();
        assert!(cache.load_manifest(&site).await.is_none());
        cache
            .save(&site, "manifest.json", Bytes::from_static(b"content"))
            .await;
        assert!(path.is_dir());
        assert!(cache.path(&site, "../outside").is_none());
    }
}
