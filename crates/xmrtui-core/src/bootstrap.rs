//! P2P Node bootstrap: transfer a synced mainnet Cuprate chain (`fjall/` + `tapes/`)
//! directly between two `xmrtui` instances over QUIC/UDP using `iroh-blobs`.
//!
//! See `docs/adr/0009-p2p-node-bootstrap.md` for the design tradeoffs:
//! - Mainnet only, validated via an embedded `manifest.json`.
//! - Zero-copy sender import (`ImportMode::TryReference`) so 221 GB is not duplicated.
//! - Staged receiver download in `.incoming-mainnet/` with BLAKE3 chunk-verified resume
//!   and atomic swap into `~/.xmrtui/cuprate/` only at 100% completion.
//! - Clearnet QUIC/UDP transport (cannot traverse Tor; callers warn and confirm in
//!   `tor only` mode).

use std::{
    path::{Component, Path, PathBuf},
    str::FromStr,
};

use iroh::{endpoint::presets, protocol::Router, Endpoint};
use iroh_blobs::{
    api::{
        blobs::{AddPathOptions, ExportMode, ExportOptions, ImportMode},
        downloader::Shuffled,
        Store,
    },
    format::collection::Collection,
    store::fs::FsStore,
    ticket::BlobTicket,
    BlobFormat, BlobsProtocol, HashAndFormat,
};
use serde::{Deserialize, Serialize};

/// Current manifest schema version.
pub const FORMAT_VERSION: u32 = 1;

/// Only mainnet is supported for node bootstrap.
pub const NETWORK: &str = "mainnet";

/// File name of the compatibility manifest inside the transferred collection.
pub const MANIFEST_NAME: &str = "manifest.json";

/// Compatibility metadata bundled at the start of every bootstrap collection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapManifest {
    pub format_version: u32,
    pub network: String,
    pub height: u64,
    pub cuprated_version: String,
    pub total_bytes: u64,
    pub file_count: usize,
}

impl BootstrapManifest {
    /// Validate that this manifest is compatible with the local `xmrtui` mainnet node.
    pub fn validate(&self) -> Result<(), String> {
        if self.format_version != FORMAT_VERSION {
            return Err(format!(
                "unsupported bootstrap format version {} (expected {FORMAT_VERSION})",
                self.format_version
            ));
        }
        if !self.network.eq_ignore_ascii_case(NETWORK) {
            return Err(format!(
                "bootstrap only supports {NETWORK}, but ticket is for {:?}",
                self.network
            ));
        }
        if self.file_count == 0 {
            return Err("bootstrap manifest contains no chain files".to_string());
        }
        Ok(())
    }
}

/// Progress updates emitted while preparing or serving a bootstrap send.
#[derive(Clone, Debug)]
pub enum SendProgress {
    Indexing {
        files_done: usize,
        files_total: usize,
        bytes_done: u64,
        bytes_total: u64,
    },
    Ready {
        ticket: String,
        manifest: BootstrapManifest,
    },
}

/// Progress updates emitted while receiving a bootstrap chain.
#[derive(Clone, Debug)]
pub enum ReceiveProgress {
    Connecting,
    ManifestVerified(BootstrapManifest),
    Downloading {
        bytes_done: u64,
        bytes_total: u64,
    },
    Exporting {
        files_done: usize,
        files_total: usize,
    },
    Swapping,
    Done(BootstrapManifest),
}

/// Root directory where Cuprate stores mainnet `fjall/` and `tapes/`.
pub fn mainnet_data_dir() -> PathBuf {
    crate::local::data_dir()
}

/// Staging directory for resumable downloads.
pub fn staging_dir(data_root: &Path) -> PathBuf {
    data_root.join(".incoming-mainnet")
}

/// Temporary `iroh-blobs` store used by the sender (holds only BLAKE3 outboards
/// + redb index; chain files themselves are referenced in place).
pub fn sender_store_dir(data_root: &Path) -> PathBuf {
    data_root.join(".bootstrap-send-store")
}

/// Check whether `network` is allowed for node bootstrap (mainnet only).
pub fn ensure_mainnet(network: &str) -> Result<(), String> {
    if network.eq_ignore_ascii_case(NETWORK) || network.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "node bootstrap only supports mainnet (current network: {network})"
        ))
    }
}

/// Returns a human-readable warning when `tor only` is active, since QUIC/UDP
/// bypasses Tor. Returns `None` in `tor off`, or a lighter notice in `tor on`.
pub fn tor_warning(mode: crate::tor::Mode) -> Option<&'static str> {
    match mode {
        crate::tor::Mode::Only => Some(
            "WARNING: Tor-only mode is active, but node bootstrap uses direct clearnet QUIC/UDP (not Tor).",
        ),
        crate::tor::Mode::On => Some(
            "Note: node bootstrap transfers directly over clearnet QUIC/UDP (not routed through Tor).",
        ),
        crate::tor::Mode::Off => None,
    }
}

/// Parse a bootstrap ticket string.
pub fn parse_ticket(raw: &str) -> Result<BlobTicket, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty bootstrap ticket".to_string());
    }
    BlobTicket::from_str(trimmed).map_err(|e| format!("invalid bootstrap ticket: {e}"))
}

/// Guard that pauses the mainnet OS user service if active, and can restart it
/// once the transfer finishes.
pub struct ServiceGuard {
    was_active: bool,
}

impl ServiceGuard {
    /// Stop the managed mainnet OS service if it is currently running.
    pub fn pause_if_active() -> Result<Self, String> {
        let state = crate::local::service_state(NETWORK);
        if !state.active {
            return Ok(Self { was_active: false });
        }
        stop_os_service()?;
        Ok(Self { was_active: true })
    }

    pub fn was_active(&self) -> bool {
        self.was_active
    }

    /// Restart the OS service if it was active before we paused it.
    pub fn resume(mut self) -> Result<(), String> {
        if self.was_active {
            self.was_active = false;
            start_os_service()?;
        }
        Ok(())
    }
}

impl Drop for ServiceGuard {
    fn drop(&mut self) {
        if self.was_active {
            self.was_active = false;
            let _ = start_os_service();
        }
    }
}

fn stop_os_service() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        crate::os_unit::systemctl(&["stop", &crate::local::service_name(NETWORK)]).map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        let p = crate::local::launchd_plist_path(NETWORK)
            .display()
            .to_string();
        crate::os_unit::launchctl(&["unload", &p]).map(|_| ())
    }
    #[cfg(target_os = "windows")]
    {
        crate::os_unit::schtasks(&["/End", "/TN", &crate::local::windows_task_name(NETWORK)])
            .map(|_| ())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Ok(())
    }
}

fn start_os_service() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        crate::os_unit::systemctl(&["start", &crate::local::service_name(NETWORK)]).map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        let p = crate::local::launchd_plist_path(NETWORK)
            .display()
            .to_string();
        crate::os_unit::launchctl(&["load", "-w", &p]).map(|_| ())
    }
    #[cfg(target_os = "windows")]
    {
        crate::os_unit::schtasks(&["/Run", "/TN", &crate::local::windows_task_name(NETWORK)])
            .map(|_| ())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Ok(())
    }
}

/// Collect all regular files under `root/fjall` and `root/tapes` as sorted
/// `(posix_relative_path, abs_path, len)` tuples.
pub fn collect_chain_files(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, String> {
    let fjall = root.join("fjall");
    let tapes = root.join("tapes");
    if !fjall.is_dir() || !tapes.is_dir() {
        return Err(format!(
            "no synced mainnet chain found in {} (expected fjall/ and tapes/)",
            root.display()
        ));
    }
    let mut out = Vec::new();
    walk_dir(root, &fjall, &mut out)?;
    walk_dir(root, &tapes, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    if out.is_empty() {
        return Err(format!(
            "mainnet chain directories in {} are empty",
            root.display()
        ));
    }
    Ok(out)
}

fn walk_dir(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf, u64)>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("stat {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_dir(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("strip prefix {}: {e}", path.display()))?;
            let posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            // Skip fjall's empty advisory lock file; Cuprate recreates it on open.
            if posix == "fjall/lock" {
                continue;
            }
            out.push((posix, path, meta.len()));
        }
    }
    Ok(())
}

/// Validate a relative path from an untrusted collection manifest before writing to disk.
pub fn safe_rel_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.contains('\\') || rel.starts_with('/') {
        return Err(format!("unsafe path in bootstrap collection: {rel:?}"));
    }
    if !rel.starts_with("fjall/") && !rel.starts_with("tapes/") {
        return Err(format!(
            "unexpected path outside fjall/ and tapes/: {rel:?}"
        ));
    }
    let path = Path::new(rel);
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            _ => return Err(format!("invalid path component in bootstrap: {rel:?}")),
        }
    }
    Ok(clean)
}

/// Atomically swap staged `fjall/` and `tapes/` into `data_root`, rolling back
/// if anything fails.
pub fn swap_staged_chain(data_root: &Path, staged_files: &Path) -> Result<(), String> {
    let staged_fjall = staged_files.join("fjall");
    let staged_tapes = staged_files.join("tapes");
    if !staged_fjall.is_dir() || !staged_tapes.is_dir() {
        return Err("staged bootstrap is missing fjall/ or tapes/".to_string());
    }
    std::fs::create_dir_all(data_root)
        .map_err(|e| format!("mkdir {}: {e}", data_root.display()))?;

    let backup = data_root.join(".old-mainnet-backup");
    if backup.exists() {
        std::fs::remove_dir_all(&backup)
            .map_err(|e| format!("remove stale {}: {e}", backup.display()))?;
    }
    std::fs::create_dir_all(&backup).map_err(|e| format!("mkdir {}: {e}", backup.display()))?;

    let dst_fjall = data_root.join("fjall");
    let dst_tapes = data_root.join("tapes");
    let had_fjall = dst_fjall.exists();
    let had_tapes = dst_tapes.exists();

    let move_result = (|| -> Result<(), String> {
        if had_fjall {
            std::fs::rename(&dst_fjall, backup.join("fjall"))
                .map_err(|e| format!("backup fjall: {e}"))?;
        }
        if had_tapes {
            std::fs::rename(&dst_tapes, backup.join("tapes"))
                .map_err(|e| format!("backup tapes: {e}"))?;
        }
        std::fs::rename(&staged_fjall, &dst_fjall).map_err(|e| format!("install fjall: {e}"))?;
        std::fs::rename(&staged_tapes, &dst_tapes).map_err(|e| format!("install tapes: {e}"))?;
        Ok(())
    })();

    if let Err(err) = move_result {
        // Best-effort rollback.
        if had_fjall && !dst_fjall.exists() && backup.join("fjall").exists() {
            let _ = std::fs::rename(backup.join("fjall"), &dst_fjall);
        }
        if had_tapes && !dst_tapes.exists() && backup.join("tapes").exists() {
            let _ = std::fs::rename(backup.join("tapes"), &dst_tapes);
        }
        return Err(err);
    }

    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

/// Active bootstrap sender serving a mainnet chain over `iroh-blobs`.
pub struct SendSession {
    pub ticket: String,
    pub manifest: BootstrapManifest,
    router: Router,
    store: FsStore,
    store_dir: PathBuf,
}

impl SendSession {
    /// Gracefully shut down the QUIC endpoint, close the store, and clean up
    /// the temporary sender index.
    pub async fn shutdown(self) {
        let _ = self.router.shutdown().await;
        let _ = self.store.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.store_dir);
    }
}

/// Prepare and start serving a mainnet chain from `data_root`.
///
/// The caller must ensure no Cuprate node is writing to `data_root` while this
/// session is active.
pub async fn start_send(
    data_root: PathBuf,
    height: u64,
    cuprated_version: String,
    on_progress: impl Fn(SendProgress) + Send + Sync + 'static,
) -> Result<SendSession, String> {
    let files = collect_chain_files(&data_root)?;
    let total_bytes: u64 = files.iter().map(|(_, _, len)| *len).sum();
    let manifest = BootstrapManifest {
        format_version: FORMAT_VERSION,
        network: NETWORK.to_string(),
        height,
        cuprated_version,
        total_bytes,
        file_count: files.len(),
    };

    let store_dir = sender_store_dir(&data_root);
    if store_dir.exists() {
        let _ = std::fs::remove_dir_all(&store_dir);
    }
    std::fs::create_dir_all(&store_dir)
        .map_err(|e| format!("mkdir {}: {e}", store_dir.display()))?;

    let store = FsStore::load(&store_dir)
        .await
        .map_err(|e| format!("open iroh store: {e}"))?;

    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| format!("encode manifest: {e}"))?;
    let manifest_tag = store
        .blobs()
        .add_bytes(manifest_bytes)
        .await
        .map_err(|e| format!("add manifest blob: {e}"))?;

    let mut entries = Vec::with_capacity(files.len() + 1);
    entries.push((MANIFEST_NAME.to_string(), manifest_tag.hash));

    let files_total = files.len();
    let mut bytes_done = 0u64;
    for (idx, (rel, abs, len)) in files.into_iter().enumerate() {
        let tag = store
            .blobs()
            .add_path_with_opts(AddPathOptions {
                path: abs,
                format: BlobFormat::Raw,
                mode: ImportMode::TryReference,
            })
            .await
            .map_err(|e| format!("index {rel}: {e}"))?;
        entries.push((rel, tag.hash));
        bytes_done = bytes_done.saturating_add(len);
        on_progress(SendProgress::Indexing {
            files_done: idx + 1,
            files_total,
            bytes_done,
            bytes_total: total_bytes,
        });
    }

    let store_handle: Store = store.clone().into();
    let collection = Collection::from_iter(entries);
    let col_tag = collection
        .store(&store_handle)
        .await
        .map_err(|e| format!("store collection: {e}"))?;
    let col_hash = col_tag.hash();
    store_handle
        .tags()
        .create(col_tag.hash_and_format())
        .await
        .map_err(|e| format!("pin collection tag: {e}"))?;

    let endpoint = Endpoint::bind(presets::N0)
        .await
        .map_err(|e| format!("bind iroh endpoint: {e}"))?;
    let blobs_proto = BlobsProtocol::new(&store_handle, None);
    let router = Router::builder(endpoint)
        .accept(iroh_blobs::ALPN, blobs_proto)
        .spawn();

    router.endpoint().online().await;
    let addr = router.endpoint().addr();
    let ticket = BlobTicket::new(addr, col_hash, BlobFormat::HashSeq).to_string();

    on_progress(SendProgress::Ready {
        ticket: ticket.clone(),
        manifest: manifest.clone(),
    });

    Ok(SendSession {
        ticket,
        manifest,
        router,
        store,
        store_dir,
    })
}

/// Receive a mainnet chain from `ticket_str` into `data_root`, staging in
/// `.incoming-mainnet/` for resumability and swapping atomically on completion.
///
/// `confirm` is called after fetching and validating `manifest.json` (before
/// downloading the bulk chain). Returning `Err(_)` aborts cleanly.
pub async fn receive_chain<F, P>(
    ticket_str: &str,
    data_root: PathBuf,
    replace_existing: bool,
    confirm: F,
    on_progress: P,
) -> Result<BootstrapManifest, String>
where
    F: FnOnce(&BootstrapManifest) -> Result<(), String>,
    P: Fn(ReceiveProgress) + Send + Sync + 'static,
{
    let ticket = parse_ticket(ticket_str)?;
    if ticket.format() != BlobFormat::HashSeq {
        return Err("ticket is not a bootstrap collection (expected HashSeq)".to_string());
    }

    on_progress(ReceiveProgress::Connecting);

    let stage = staging_dir(&data_root);
    let store_dir = stage.join("iroh-store");
    std::fs::create_dir_all(&store_dir)
        .map_err(|e| format!("mkdir {}: {e}", store_dir.display()))?;

    let store = FsStore::load(&store_dir)
        .await
        .map_err(|e| format!("open staging store: {e}"))?;
    let endpoint = Endpoint::bind(presets::N0)
        .await
        .map_err(|e| format!("bind iroh endpoint: {e}"))?;

    let provider_addr = ticket.addr().clone();
    let provider_id = provider_addr.id;
    // Register the provider's address hints so the downloader can dial directly.
    let mem_lookup = iroh::address_lookup::MemoryLookup::new();
    mem_lookup.add_endpoint_info(provider_addr);
    endpoint
        .address_lookup()
        .map_err(|e| format!("address lookup: {e}"))?
        .add(mem_lookup);

    let store_handle: Store = store.clone().into();
    let downloader = store.downloader(&endpoint);

    // 1. Download the collection metadata + manifest.json first (tiny).
    // Downloading HashAndFormat::hash_seq downloads the whole sequence, so we
    // first fetch the raw HashSeq blob + its first child (CollectionMeta) + manifest.
    let col_hash = ticket.hash();
    downloader
        .download(
            HashAndFormat::raw(col_hash),
            Shuffled::new(vec![provider_id]),
        )
        .await
        .map_err(|e| format!("fetch collection header: {e}"))?;
    let hs_bytes = store
        .blobs()
        .get_bytes(col_hash)
        .await
        .map_err(|e| format!("read hashseq: {e}"))?;
    let hs = iroh_blobs::hashseq::HashSeq::try_from(hs_bytes)
        .map_err(|e| format!("parse hashseq: {e}"))?;
    let meta_hash = hs
        .iter()
        .next()
        .ok_or_else(|| "empty bootstrap collection".to_string())?;
    downloader
        .download(
            HashAndFormat::raw(meta_hash),
            Shuffled::new(vec![provider_id]),
        )
        .await
        .map_err(|e| format!("fetch collection metadata: {e}"))?;

    let collection = Collection::load(col_hash, &store_handle)
        .await
        .map_err(|e| format!("load collection: {e}"))?;
    let manifest_hash = collection
        .iter()
        .find(|(name, _)| name == MANIFEST_NAME)
        .map(|(_, hash)| *hash)
        .ok_or_else(|| "bootstrap collection is missing manifest.json".to_string())?;
    downloader
        .download(
            HashAndFormat::raw(manifest_hash),
            Shuffled::new(vec![provider_id]),
        )
        .await
        .map_err(|e| format!("fetch manifest.json: {e}"))?;
    let manifest_bytes = store
        .blobs()
        .get_bytes(manifest_hash)
        .await
        .map_err(|e| format!("read manifest.json: {e}"))?;
    let manifest: BootstrapManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("parse manifest.json: {e}"))?;
    manifest.validate()?;

    on_progress(ReceiveProgress::ManifestVerified(manifest.clone()));
    confirm(&manifest)?;

    // Optional --replace: clear existing chain before bulk download to free disk space.
    if replace_existing {
        let fjall = data_root.join("fjall");
        let tapes = data_root.join("tapes");
        if fjall.exists() {
            std::fs::remove_dir_all(&fjall).map_err(|e| format!("remove existing fjall/: {e}"))?;
        }
        if tapes.exists() {
            std::fs::remove_dir_all(&tapes).map_err(|e| format!("remove existing tapes/: {e}"))?;
        }
    }

    // 2. Download the full collection (resumes any chunks already in FsStore).
    on_progress(ReceiveProgress::Downloading {
        bytes_done: 0,
        bytes_total: manifest.total_bytes,
    });
    downloader
        .download(
            HashAndFormat::hash_seq(col_hash),
            Shuffled::new(vec![provider_id]),
        )
        .await
        .map_err(|e| format!("download chain: {e}"))?;
    on_progress(ReceiveProgress::Downloading {
        bytes_done: manifest.total_bytes,
        bytes_total: manifest.total_bytes,
    });

    // 3. Export verified blobs into staged files directory.
    let staged_files = stage.join("files");
    if staged_files.exists() {
        let _ = std::fs::remove_dir_all(&staged_files);
    }
    let file_items: Vec<(String, iroh_blobs::Hash)> = collection
        .iter()
        .filter(|(name, _)| name != MANIFEST_NAME)
        .map(|(name, hash)| (name.clone(), *hash))
        .collect();
    let files_total = file_items.len();

    for (idx, (rel, hash)) in file_items.into_iter().enumerate() {
        let safe = safe_rel_path(&rel)?;
        let dst = staged_files.join(safe);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        store
            .blobs()
            .export_with_opts(ExportOptions {
                hash,
                target: dst,
                mode: ExportMode::Copy,
            })
            .await
            .map_err(|e| format!("export {rel}: {e}"))?;
        on_progress(ReceiveProgress::Exporting {
            files_done: idx + 1,
            files_total,
        });
    }

    // Close iroh resources before swapping directories.
    endpoint.close().await;
    let _ = store.shutdown().await;

    // 4. Atomically swap into place and clean up staging.
    on_progress(ReceiveProgress::Swapping);
    swap_staged_chain(&data_root, &staged_files)?;
    let _ = std::fs::remove_dir_all(&stage);

    on_progress(ReceiveProgress::Done(manifest.clone()));
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_validation_rejects_non_mainnet_and_bad_version() {
        let ok = BootstrapManifest {
            format_version: FORMAT_VERSION,
            network: "mainnet".to_string(),
            height: 3_500_000,
            cuprated_version: "0.1.0-preview".to_string(),
            total_bytes: 1024,
            file_count: 2,
        };
        assert!(ok.validate().is_ok());

        let bad_net = BootstrapManifest {
            network: "stagenet".to_string(),
            ..ok.clone()
        };
        assert!(bad_net.validate().is_err());

        let bad_ver = BootstrapManifest {
            format_version: 99,
            ..ok
        };
        assert!(bad_ver.validate().is_err());
    }

    #[test]
    fn safe_rel_path_blocks_traversal_and_outside_dirs() {
        assert!(safe_rel_path("fjall/keyspaces/0").is_ok());
        assert!(safe_rel_path("tapes/prunable1").is_ok());
        assert!(safe_rel_path("../etc/passwd").is_err());
        assert!(safe_rel_path("fjall/../secrets").is_err());
        assert!(safe_rel_path("/abs/path").is_err());
        assert!(safe_rel_path("logs/cuprate.log").is_err());
    }

    #[test]
    fn collect_and_swap_roundtrip() {
        let base =
            std::env::temp_dir().join(format!("xmrtui-bootstrap-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(src.join("fjall/keyspaces")).unwrap();
        std::fs::create_dir_all(src.join("tapes")).unwrap();
        std::fs::write(src.join("fjall/version"), b"v1").unwrap();
        std::fs::write(src.join("fjall/lock"), b"").unwrap();
        std::fs::write(src.join("tapes/block_infos"), b"blocks").unwrap();

        let files = collect_chain_files(&src).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|(rel, _, _)| rel != "fjall/lock"));

        let dst = base.join("dst");
        std::fs::create_dir_all(dst.join("fjall")).unwrap();
        std::fs::write(dst.join("fjall/old"), b"stale").unwrap();

        swap_staged_chain(&dst, &src).unwrap();
        assert!(dst.join("fjall/version").is_file());
        assert!(!dst.join("fjall/old").exists());
        assert!(dst.join("tapes/block_infos").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn iroh_bootstrap_end_to_end_roundtrip() {
        let base =
            std::env::temp_dir().join(format!("xmrtui-bootstrap-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sender_dir = base.join("sender");
        let receiver_dir = base.join("receiver");
        std::fs::create_dir_all(sender_dir.join("fjall/keyspaces")).unwrap();
        std::fs::create_dir_all(sender_dir.join("tapes")).unwrap();
        std::fs::write(sender_dir.join("fjall/version"), b"fjall-v1").unwrap();
        std::fs::write(
            sender_dir.join("tapes/block_infos"),
            b"monero-blocks-payload",
        )
        .unwrap();

        let session = start_send(
            sender_dir.clone(),
            3_600_000,
            "0.1.0-preview".to_string(),
            |_| {},
        )
        .await
        .expect("start_send");

        let ticket = session.ticket.clone();
        let manifest = receive_chain(
            &ticket,
            receiver_dir.clone(),
            false,
            |m| {
                assert_eq!(m.height, 3_600_000);
                assert_eq!(m.network, "mainnet");
                Ok(())
            },
            |_| {},
        )
        .await
        .expect("receive_chain");

        assert_eq!(manifest.file_count, 2);
        assert_eq!(
            std::fs::read(receiver_dir.join("fjall/version")).unwrap(),
            b"fjall-v1"
        );
        assert_eq!(
            std::fs::read(receiver_dir.join("tapes/block_infos")).unwrap(),
            b"monero-blocks-payload"
        );

        session.shutdown().await;
        let _ = std::fs::remove_dir_all(&base);
    }
}
