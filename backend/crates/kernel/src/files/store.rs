//! The blob store under `THUIS_FILES_DIR`.
//!
//! ```text
//! <root>/tmp/<uuid>.part            uploads being written (removed on failure)
//! <root>/<aa>/<bb>/<sha256 hex>     blobs, by content: identical files are stored once
//! ```
//!
//! **Writing** ([`FileStore::stage`]) streams the body into a temp file on the
//! same filesystem while hashing, counting (the size limit) and sniffing it,
//! then fsyncs it. Nothing is in a blob path yet.
//!
//! **Placing** ([`FileStore::place`], only through `files::create`) happens
//! inside the database transaction that inserts the `core.files` row, after
//! that transaction took the content's advisory lock ([`lock`]): if the blob
//! is already there the temp file is dropped, else the temp file is renamed
//! into place and the directory fsynced. The lock is held until commit.
//!
//! **Garbage collection** (`files::gc`) takes the same lock (without waiting,
//! [`try_lock`]) before it re-checks that no row references a blob and
//! deletes it. So the two never interleave for one hash: either GC deleted
//! the blob before the upload took the lock (and the upload puts it back from
//! its own temp file), or the upload's row is committed before GC looks.

use std::convert::Infallible;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use tokio::io::{AsyncWriteExt, BufWriter};
use uuid::Uuid;

use super::sniff::{self, FileType, SNIFF_LEN, Sniff, TextCheck};
use crate::error::{Error, Result};

/// Directory for uploads in progress, inside the root (same filesystem, so
/// the final rename is atomic).
pub const TMP_DIR: &str = "tmp";
/// How much of the start of a file is kept in memory to read image sizes.
const HEAD_KEEP: usize = 64 * 1024;
/// Advisory-lock class (the first of the two `int4` keys) for blob
/// placement and garbage collection. ASCII "tfil".
pub const LOCK_CLASS: i32 = 0x7466_696c;

/// SHA-256 of a blob's content.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// SHA-256 of `data`.
    pub fn of(data: &[u8]) -> Self {
        Self::from_digest(&Sha256::digest(data))
    }

    fn from_digest(digest: &[u8]) -> Self {
        let mut out = [0u8; 32];
        out.copy_from_slice(digest);
        Self(out)
    }

    /// From the 32 bytes stored in `core.files.sha256`.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        bytes.try_into().ok().map(Self)
    }

    /// From 64 lowercase or uppercase hex characters.
    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some(Self(out))
    }

    /// The 32 bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// 64 lowercase hex characters (also the download's `ETag`).
    pub fn to_hex(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({self})")
    }
}

/// The two `int4` keys of the advisory lock for `hash`. Different hashes may
/// share a key; that only makes them wait for each other.
pub fn lock_key(hash: &ContentHash) -> (i32, i32) {
    let b = hash.as_bytes();
    (LOCK_CLASS, i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Takes the content's advisory lock until the end of the transaction,
/// waiting for garbage collection if it holds it.
pub async fn lock(conn: &mut PgConnection, hash: &ContentHash) -> Result<()> {
    let (class, key) = lock_key(hash);
    // Runtime API: the macros cannot describe a void result.
    sqlx::query("SELECT pg_advisory_xact_lock($1, $2)")
        .bind(class)
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

/// Takes the content's advisory lock until the end of the transaction if
/// nobody holds it; `false` when an upload holds it right now.
pub async fn try_lock(conn: &mut PgConnection, hash: &ContentHash) -> Result<bool> {
    let (class, key) = lock_key(hash);
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1, $2)")
        .bind(class)
        .bind(key)
        .fetch_one(conn)
        .await?;
    Ok(got)
}

/// A temp file that is removed when dropped, unless kept.
#[derive(Debug)]
struct TempPath(Option<PathBuf>);

impl TempPath {
    fn take(&mut self) -> Option<PathBuf> {
        self.0.take()
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if let Some(path) = self.0.take()
            && let Err(err) = std::fs::remove_file(&path)
            && err.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), error = %err, "could not remove a temp upload");
        }
    }
}

/// An upload written to a temp file, hashed, measured and sniffed, but not
/// stored yet. Pass it to `files::create`; dropping it deletes the temp file.
#[derive(Debug)]
pub struct StagedBlob {
    temp: TempPath,
    hash: ContentHash,
    size: u64,
    file_type: FileType,
    dimensions: Option<(u32, u32)>,
}

impl StagedBlob {
    /// SHA-256 of the content.
    pub fn hash(&self) -> &ContentHash {
        &self.hash
    }

    /// Size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// What the content is.
    pub fn file_type(&self) -> FileType {
        self.file_type
    }

    /// Width and height, for images whose header says so.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        self.dimensions
    }
}

/// The content-addressed store. Registered as a service at start-up
/// (`services.require::<FileStore>()`).
#[derive(Debug, Clone)]
pub struct FileStore {
    root: PathBuf,
    max_bytes: u64,
}

impl FileStore {
    /// A store at `root` accepting files up to `max_bytes`.
    pub fn new(root: PathBuf, max_bytes: u64) -> Self {
        Self { root, max_bytes }
    }

    /// The root directory (`THUIS_FILES_DIR`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The per-file size limit.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Where a blob lives: `<root>/<aa>/<bb>/<hex>`.
    pub fn blob_path(&self, hash: &ContentHash) -> PathBuf {
        let hex = hash.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..4]).join(hex)
    }

    /// The temp directory.
    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join(TMP_DIR)
    }

    /// Creates the root and temp directories and checks they are writable.
    pub async fn prepare(&self) -> Result<()> {
        let tmp = self.tmp_dir();
        let fail = |what: &str, e: io::Error| {
            Error::internal(format!(
                "THUIS_FILES_DIR {}: {what}: {e}",
                self.root.display()
            ))
        };
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| fail("cannot create it", e))?;
        let probe = tmp.join(format!(".probe-{}", Uuid::now_v7()));
        tokio::fs::write(&probe, b"ok")
            .await
            .map_err(|e| fail("is not writable", e))?;
        tokio::fs::remove_file(&probe)
            .await
            .map_err(|e| fail("cannot remove files in it", e))?;
        Ok(())
    }

    fn too_large(&self) -> Error {
        Error::PayloadTooLarge(format!(
            "files can be at most {} MB",
            self.max_bytes / (1024 * 1024)
        ))
    }

    /// Streams `body` into a temp file: hashes it, enforces the size limit
    /// (`declared_len`, from `Content-Length`, is checked first) and accepts
    /// only the allowed types. Never holds the whole file in memory.
    ///
    /// Errors: 413 over the limit, 415 for a type that is not allowed, 422
    /// for an empty or interrupted upload.
    pub async fn stage<S, B, E>(&self, body: S, declared_len: Option<u64>) -> Result<StagedBlob>
    where
        S: Stream<Item = std::result::Result<B, E>>,
        B: AsRef<[u8]>,
        E: fmt::Display,
    {
        if declared_len.is_some_and(|n| n > self.max_bytes) {
            return Err(self.too_large());
        }
        let path = self.tmp_dir().join(format!("{}.part", Uuid::now_v7()));
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .map_err(|e| io_error("create a temp file", &e))?;
        let temp = TempPath(Some(path));
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let mut hasher = Sha256::new();
        let mut size: u64 = 0;
        let mut head: Vec<u8> = Vec::new();
        let mut kind: Option<Sniff> = None;
        let mut text = TextCheck::default();
        let mut text_ok = true;

        let mut body = std::pin::pin!(body);
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| {
                tracing::debug!(error = %e, "upload stream failed");
                Error::invalid("the upload was interrupted")
            })?;
            let bytes = chunk.as_ref();
            if bytes.is_empty() {
                continue;
            }
            size = size.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
            if size > self.max_bytes {
                return Err(self.too_large());
            }
            hasher.update(bytes);
            if head.len() < HEAD_KEEP {
                let take = (HEAD_KEEP - head.len()).min(bytes.len());
                head.extend_from_slice(&bytes[..take]);
            }
            if text_ok && !matches!(kind, Some(Sniff::Binary(_))) {
                text_ok = text.feed(bytes);
            }
            if kind.is_none() && head.len() >= SNIFF_LEN {
                kind = Some(sniff::sniff(&head));
            }
            if kind == Some(Sniff::MaybeText) && !text_ok {
                return Err(unsupported());
            }
            writer
                .write_all(bytes)
                .await
                .map_err(|e| io_error("write an upload", &e))?;
        }
        if size == 0 {
            return Err(Error::invalid("the file is empty"));
        }
        let file_type = match kind.unwrap_or_else(|| sniff::sniff(&head)) {
            Sniff::Binary(t) => t,
            Sniff::MaybeText if text_ok && text.finish() => FileType::Text,
            Sniff::MaybeText => return Err(unsupported()),
        };
        writer
            .flush()
            .await
            .map_err(|e| io_error("write an upload", &e))?;
        writer
            .into_inner()
            .sync_all()
            .await
            .map_err(|e| io_error("fsync an upload", &e))?;
        Ok(StagedBlob {
            temp,
            hash: ContentHash::from_digest(&hasher.finalize()),
            size,
            file_type,
            dimensions: sniff::dimensions(file_type, &head),
        })
    }

    /// [`FileStore::stage`] for content already in memory (a rendered label).
    pub async fn stage_bytes(&self, data: &[u8]) -> Result<StagedBlob> {
        let len = u64::try_from(data.len()).ok();
        self.stage(futures_util::stream::iter([Ok::<_, Infallible>(data)]), len)
            .await
    }

    /// Moves a staged blob into its place, or drops it when the same content
    /// is already stored. Call only while holding the content's [`lock`]
    /// (`files::create` does).
    pub(crate) async fn place(&self, mut staged: StagedBlob) -> Result<()> {
        let target = self.blob_path(&staged.hash);
        match tokio::fs::metadata(&target).await {
            Ok(meta) if meta.is_file() && meta.len() == staged.size => return Ok(()),
            Ok(_) => {
                tracing::warn!(blob = %staged.hash, "a stored blob has the wrong size; replacing it");
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error("inspect a blob", &e)),
        }
        let dir = target
            .parent()
            .ok_or_else(|| Error::internal("a blob path has no parent"))?
            .to_path_buf();
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| io_error("create a blob directory", &e))?;
        let Some(temp) = staged.temp.take() else {
            return Err(Error::internal("a staged blob was placed twice"));
        };
        if let Err(e) = tokio::fs::rename(&temp, &target).await {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(io_error("move a blob into place", &e));
        }
        // Make the new directory entries durable: bb, aa and the root.
        let mut dirs = vec![dir.clone()];
        dirs.extend(dir.parent().map(Path::to_path_buf));
        dirs.push(self.root.clone());
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            for d in dirs {
                std::fs::File::open(&d)?.sync_all()?;
            }
            Ok(())
        })
        .await
        .map_err(|e| Error::internal(format!("fsync task: {e}")))?
        .map_err(|e| io_error("fsync a blob directory", &e))?;
        Ok(())
    }

    /// Opens a stored blob for reading.
    pub async fn open(&self, hash: &ContentHash) -> Result<tokio::fs::File> {
        tokio::fs::File::open(self.blob_path(hash))
            .await
            .map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    Error::internal(format!("blob {hash} is missing from the file store"))
                } else {
                    io_error("open a blob", &e)
                }
            })
    }

    /// Every blob on disk with its size (blocking: run it on a blocking
    /// thread). Files that do not look like blobs are skipped.
    pub(crate) fn list_blobs(&self) -> io::Result<Vec<(ContentHash, u64)>> {
        let mut out = Vec::new();
        for aa in read_dir_names(&self.root)? {
            if !is_hex_pair(&aa) {
                continue;
            }
            let aa_dir = self.root.join(&aa);
            for bb in read_dir_names(&aa_dir)? {
                if !is_hex_pair(&bb) {
                    continue;
                }
                let bb_dir = aa_dir.join(&bb);
                for name in read_dir_names(&bb_dir)? {
                    let Some(hash) = ContentHash::from_hex(&name) else {
                        continue;
                    };
                    let hex = hash.to_hex();
                    if hex != name || hex[..2] != aa || hex[2..4] != bb {
                        continue;
                    }
                    match std::fs::symlink_metadata(bb_dir.join(&name)) {
                        Ok(meta) if meta.is_file() => out.push((hash, meta.len())),
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(out)
    }

    /// Removes temp files last written before `cutoff` (uploads that crashed).
    /// Blocking. Returns how many were removed.
    pub(crate) fn remove_stale_temp_files(&self, cutoff: SystemTime) -> io::Result<u64> {
        let mut removed = 0;
        let tmp = self.tmp_dir();
        for name in read_dir_names(&tmp)? {
            let path = tmp.join(&name);
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if meta.is_file() && meta.modified()? < cutoff {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(removed)
    }

    /// Deletes a blob (blocking). Missing is fine. Only garbage collection
    /// calls this, holding the content's lock.
    pub(crate) fn remove_blob(&self, hash: &ContentHash) -> io::Result<bool> {
        match std::fs::remove_file(self.blob_path(hash)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

fn unsupported() -> Error {
    Error::UnsupportedMediaType(
        "this kind of file is not supported; use a PDF, a photo (JPEG, HEIC, PNG, WebP) or plain text"
            .to_owned(),
    )
}

fn io_error(what: &str, err: &io::Error) -> Error {
    Error::internal(format!("file store: could not {what}: {err}"))
}

fn is_hex_pair(name: &str) -> bool {
    name.len() == 2
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn read_dir_names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        if let Some(name) = entry?.file_name().to_str() {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::sniff::tests::png;

    fn store(max: u64) -> FileStore {
        let root = std::env::temp_dir().join(format!("thuis-store-{}", Uuid::now_v7()));
        FileStore::new(root, max)
    }

    fn chunks(parts: Vec<Vec<u8>>) -> impl Stream<Item = std::result::Result<Vec<u8>, String>> {
        futures_util::stream::iter(parts.into_iter().map(Ok))
    }

    #[test]
    fn hashes_round_trip_through_hex() {
        let h = ContentHash::of(b"abc");
        assert_eq!(
            h.to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(ContentHash::from_hex(&h.to_hex()), Some(h));
        assert_eq!(ContentHash::from_slice(h.as_bytes()), Some(h));
        assert_eq!(ContentHash::from_hex("xyz"), None);
        assert_eq!(
            lock_key(&h),
            (LOCK_CLASS, i32::from_be_bytes([0xba, 0x78, 0x16, 0xbf]))
        );
    }

    #[tokio::test]
    async fn stages_places_and_dedupes() {
        let store = store(1024 * 1024);
        store.prepare().await.unwrap();
        let mut image = png(812, 1218);
        image.extend_from_slice(&[0; 100]);

        let staged = store
            .stage(
                chunks(vec![image[..10].to_vec(), image[10..].to_vec()]),
                None,
            )
            .await
            .unwrap();
        assert_eq!(staged.file_type(), FileType::Png);
        assert_eq!(staged.dimensions(), Some((812, 1218)));
        assert_eq!(staged.size(), u64::try_from(image.len()).unwrap());
        assert_eq!(*staged.hash(), ContentHash::of(&image));
        let hash = *staged.hash();
        store.place(staged).await.unwrap();
        let path = store.blob_path(&hash);
        assert_eq!(std::fs::read(&path).unwrap(), image);
        assert!(path.starts_with(store.root()));

        // The same content again: one blob, no temp file left behind.
        let again = store.stage_bytes(&image).await.unwrap();
        store.place(again).await.unwrap();
        assert_eq!(
            store.list_blobs().unwrap(),
            vec![(hash, u64::try_from(image.len()).unwrap())]
        );
        assert_eq!(std::fs::read_dir(store.tmp_dir()).unwrap().count(), 0);

        std::fs::remove_dir_all(store.root()).unwrap();
    }

    #[tokio::test]
    async fn rejects_large_empty_and_unknown_content_without_leftovers() {
        let store = store(100);
        store.prepare().await.unwrap();
        let big = store
            .stage(chunks(vec![b"%PDF-".to_vec(), vec![b'a'; 200]]), None)
            .await
            .unwrap_err();
        assert!(matches!(big, Error::PayloadTooLarge(_)), "{big}");
        let declared = store.stage(chunks(vec![]), Some(101)).await.unwrap_err();
        assert!(matches!(declared, Error::PayloadTooLarge(_)));
        let empty = store.stage(chunks(vec![]), None).await.unwrap_err();
        assert!(matches!(empty, Error::Invalid(_)));
        let zip = store
            .stage(chunks(vec![b"PK\x03\x04\x14\0\x08\0".to_vec()]), None)
            .await
            .unwrap_err();
        assert!(matches!(zip, Error::UnsupportedMediaType(_)));
        let html = store.stage_bytes(b"<html>\0</html>").await.unwrap_err();
        assert!(matches!(html, Error::UnsupportedMediaType(_)));
        let text = store.stage_bytes("Bon: €3\n".as_bytes()).await.unwrap();
        assert_eq!(text.file_type(), FileType::Text);
        drop(text);
        let interrupted = store
            .stage(
                futures_util::stream::iter([Ok(b"%PDF-1.7".to_vec()), Err("reset".to_owned())]),
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(interrupted, Error::Invalid(_)));
        assert_eq!(std::fs::read_dir(store.tmp_dir()).unwrap().count(), 0);
        std::fs::remove_dir_all(store.root()).unwrap();
    }
}
