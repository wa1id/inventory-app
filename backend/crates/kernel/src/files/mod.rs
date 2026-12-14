//! Files: content-addressed blobs on disk (`THUIS_FILES_DIR`) with metadata
//! in `core.files`.
//!
//! **Owner: platform workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! * [`store`]: the blob store. Uploads stream into a temp file (hashed,
//!   size-limited, sniffed), then move to `<root>/<aa>/<bb>/<sha256>` inside
//!   the transaction that inserts the row. Identical content is stored once.
//! * [`sniff`]: the allow-list (PDF, PNG, JPEG, HEIC/HEIF, WebP, plain text),
//!   decided from the bytes, and image sizes.
//! * [`name`]: names are metadata only, cleaned of paths and control
//!   characters; `Content-Disposition` for downloads.
//! * [`gc`]: hourly, as the system identity: purges rows soft-deleted more
//!   than 30 days ago, then deletes blobs no row references any more (rows
//!   still inside their 30 days count). Safe against a concurrent upload of
//!   the same content (see [`store`]).
//!
//! Using files from kernel or module code (the returns module storing a
//! label, printing storing a rendered image):
//!
//! ```ignore
//! let store = state.services().require::<FileStore>()?;
//! let staged = store.stage_bytes(&png).await?;          // or store.stage(stream, len)
//! let mut tx = db.begin().await?;                        // ScopedDb of the person
//! let file = files::create(&mut tx, &store, staged, NewFile { space_id, name: Some("label.png") }).await?;
//! // ... module rows referencing (space_id, file.id), audit, event ...
//! tx.commit().await?;
//! ```
//!
//! Row-level security decides who sees a file: `core.files` is space-scoped
//! and has no system policy, so always act as a person (or the system
//! identity, `acting::system()`).
//!
//! **Files that belong to a module** (a return label, its rendered picture,
//! a drop-off receipt, an item photo) name their record kind in
//! `owner_kind` (migration 1401): pass it as [`NewFile::owner`], or adopt an
//! upload with [`adopt`]. The API's `/files` routes then ask for that kind's
//! `read_permission` (`returns.read`) to list or download the file and its
//! `write_permission` to rename or delete it, on top of the space role
//! ([`get_visible`], [`list`], [`rename`], [`delete`]). Module code reads
//! its own files with [`get`] after its own checks.
//!
//! Settings: `THUIS_FILES_DIR` (required, see `config`) and
//! `THUIS_FILES_MAX_MB` (per-file limit in MiB, 1-1024, default 50).

pub mod gc;
pub mod name;
pub mod sniff;
pub mod store;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::ScopedTx;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use self::sniff::FileType;
pub use self::store::{ContentHash, FileStore, StagedBlob};
use crate::access::{Access, Decision};
use crate::actor::Actor;
use crate::audit::{self, AuditEntry};
use crate::authz;
use crate::boot::Boot;
use crate::config::{ConfigError, Source};
use crate::error::{Error, Result};
use crate::page::{Page, PageQuery};
use crate::scope::SpaceScope;

/// The kind entity links and audit rows use for files.
pub const ENTITY: &str = "core.file";

/// Default per-file limit, in MiB.
pub const DEFAULT_MAX_MB: u64 = 50;

/// The files area's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilesConfig {
    /// Largest accepted file, in bytes.
    pub max_bytes: u64,
}

impl FilesConfig {
    /// Loads `THUIS_FILES_MAX_MB` (1-1024, default 50).
    pub fn load(src: &dyn Source) -> std::result::Result<Self, ConfigError> {
        const VAR: &str = "THUIS_FILES_MAX_MB";
        let mb = match src.get(VAR) {
            None => DEFAULT_MAX_MB,
            Some(raw) => {
                let n: u64 = raw.trim().parse().map_err(|_| ConfigError::Invalid {
                    var: VAR,
                    reason: format!("{raw:?} is not a number of megabytes"),
                })?;
                if !(1..=1024).contains(&n) {
                    return Err(ConfigError::Invalid {
                        var: VAR,
                        reason: "must be between 1 and 1024".into(),
                    });
                }
                n
            }
        };
        Ok(Self {
            max_bytes: mb * 1024 * 1024,
        })
    }
}

/// A stored file's metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FileRecord {
    /// File id.
    pub id: Uuid,
    /// The space it belongs to.
    pub space_id: Uuid,
    /// Its name (cleaned; no directories).
    pub name: String,
    /// What it is, sniffed from the content: `application/pdf`, `image/png`,
    /// `image/jpeg`, `image/heic`, `image/heif`, `image/webp`, `text/plain`.
    pub mime: String,
    /// Size in bytes.
    pub bytes: i64,
    /// SHA-256 of the content, 64 hex characters (the download's `ETag`).
    pub sha256: String,
    /// Image width in pixels, when known.
    pub width: Option<i32>,
    /// Image height in pixels, when known.
    pub height: Option<i32>,
    /// The record kind it belongs to (`returns.case`, `inventory.item`):
    /// that kind's permissions guard it. `null` for a plain upload.
    pub owner_kind: Option<String>,
    /// Who uploaded it.
    pub created_by: Option<Uuid>,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change (rename).
    pub updated_at: DateTime<Utc>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

struct Row {
    id: Uuid,
    space_id: Uuid,
    original_name: Option<String>,
    mime: String,
    bytes: i64,
    sha256: Vec<u8>,
    width: Option<i32>,
    height: Option<i32>,
    owner_kind: Option<String>,
    read_permission: Option<String>,
    write_permission: Option<String>,
    created_by: Option<Uuid>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    version: i32,
}

impl From<Row> for FileRecord {
    fn from(r: Row) -> Self {
        let sha256 = ContentHash::from_slice(&r.sha256).map_or_else(String::new, |h| h.to_hex());
        Self {
            id: r.id,
            space_id: r.space_id,
            name: r.original_name.unwrap_or_else(|| "file".to_owned()),
            mime: r.mime,
            bytes: r.bytes,
            sha256,
            width: r.width,
            height: r.height,
            owner_kind: r.owner_kind,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
            version: r.version,
        }
    }
}

impl FileRecord {
    /// The content hash.
    pub fn hash(&self) -> Result<ContentHash> {
        ContentHash::from_hex(&self.sha256)
            .ok_or_else(|| Error::internal(format!("file {} has no valid sha256", self.id)))
    }
}

/// What to store a staged blob as.
#[derive(Debug, Clone, Copy)]
pub struct NewFile<'a> {
    /// The space it belongs to (the person must be able to write there).
    pub space_id: Uuid,
    /// The name it was given; cleaned, and `file.<ext>` when missing.
    pub name: Option<&'a str>,
    /// The record kind it belongs to (`returns.case`): a kind in
    /// `core.entity_kinds`, whose permissions then guard the file. `None`
    /// for a plain upload.
    pub owner: Option<&'a str>,
}

/// Whether `actor` may see a file of this owner kind (its kind's read
/// permission; the admin passes).
fn may_read(actor: &Actor, read_permission: Option<&str>) -> bool {
    read_permission.is_none_or(|p| actor.has_permission(p))
}

/// The row with its kind's permissions, or 404.
async fn fetch_row(tx: &mut ScopedTx, id: Uuid) -> Result<Row> {
    sqlx::query_as!(
        Row,
        r#"SELECT f.id, f.space_id, f.original_name, f.mime, f.bytes, f.sha256, f.width, f.height,
                  f.owner_kind, k.read_permission AS "read_permission?",
                  k.write_permission AS "write_permission?",
                  f.created_by, f.created_at, f.updated_at, f.version
           FROM core.files f
           LEFT JOIN core.entity_kinds k ON k.kind = f.owner_kind
           WHERE f.id = $1 AND f.deleted_at IS NULL"#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("file"))
}

fn to_i32(n: u32) -> Option<i32> {
    i32::try_from(n).ok()
}

/// Stores `staged` as a file of `new.space_id`, as the person `tx` acts for
/// (row-level security: an editor of that space, or the admin). Takes the
/// content's lock, inserts the row and moves the blob into place; both are
/// final when the caller commits (a rollback leaves at most an unreferenced
/// blob, which garbage collection removes). Writes no audit row: the caller
/// audits its own action.
pub async fn create(
    tx: &mut ScopedTx,
    store: &FileStore,
    staged: StagedBlob,
    new: NewFile<'_>,
) -> Result<FileRecord> {
    let hash = *staged.hash();
    let file_type = staged.file_type();
    let name = name::sanitize(new.name, file_type);
    let bytes = i64::try_from(staged.size()).map_err(|_| Error::internal("file too large"))?;
    let (width, height) = staged
        .dimensions()
        .map_or((None, None), |(w, h)| (to_i32(w), to_i32(h)));

    store::lock(tx, &hash).await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO core.files \
             (space_id, sha256, mime, bytes, width, height, original_name, owner_kind) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         RETURNING id",
        new.space_id,
        hash.as_bytes().as_slice(),
        file_type.mime(),
        bytes,
        width,
        height,
        name,
        new.owner,
    )
    .fetch_one(&mut **tx)
    .await?;
    store.place(staged).await?;
    Ok(fetch_row(tx, id).await?.into())
}

/// Takes an upload for a record kind (a receipt linked to a return): from
/// now on that kind's permissions guard it too, for good. Only a file made
/// for it can be taken: one the acting person uploaded, that nothing links
/// to yet, and that is plain (or already of `owner`, as a module's own
/// upload is). `false` for any other file (someone else's upload, a file in
/// use, one of another kind): it stays as it is, so a module can never take
/// a member's file away from them. The caller has checked its own
/// permission, the space, and that the file is not one of its own records'
/// files already (returns: not a label's).
///
/// The file's row stays locked until the transaction ends, so two records
/// cannot take the same upload at once.
pub async fn adopt(tx: &mut ScopedTx, actor: &Actor, id: Uuid, owner: &str) -> Result<bool> {
    let Some(file) = sqlx::query!(
        "SELECT owner_kind, created_by FROM core.files \
         WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(false);
    };
    if file.created_by != Some(actor.user_id())
        || file.owner_kind.as_deref().is_some_and(|kind| kind != owner)
    {
        return Ok(false);
    }
    // A separate statement after the lock: it sees links committed by a
    // transaction that held the lock first.
    let linked = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM core.entity_links
                WHERE deleted_at IS NULL
                  AND ((to_kind = $2 AND to_id = $1) OR (from_kind = $2 AND from_id = $1))
           ) AS "linked!""#,
        id,
        ENTITY,
    )
    .fetch_one(&mut **tx)
    .await?;
    if linked {
        return Ok(false);
    }
    if file.owner_kind.is_none() {
        sqlx::query!(
            "UPDATE core.files SET owner_kind = $2 WHERE id = $1 AND owner_kind IS NULL",
            id,
            owner,
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(true)
}

/// The record kind a file belongs to, and that kind's read permission.
pub(crate) struct Owner {
    pub kind: String,
    pub read_permission: Option<String>,
}

/// The owner of a live file the person can see (`None`: no such file, or a
/// plain one). For the links API, which treats such a file as its kind's.
pub(crate) async fn owner_of(conn: &mut sqlx::PgConnection, id: Uuid) -> Result<Option<Owner>> {
    let row = sqlx::query!(
        r#"SELECT f.owner_kind AS "kind!", k.read_permission AS "read_permission?"
           FROM core.files f
           JOIN core.entity_kinds k ON k.kind = f.owner_kind
           WHERE f.id = $1 AND f.deleted_at IS NULL"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| Owner {
        kind: r.kind,
        read_permission: r.read_permission,
    }))
}

/// The Rust-side check before an upload is read: the person may write in
/// `space_id` (editor or owner, or the admin). 403 says why not.
pub async fn check_upload(tx: &mut ScopedTx, actor: &Actor, space_id: Uuid) -> Result<Decision> {
    authz::require(tx, actor, None, space_id, Access::Write).await
}

/// [`create`] for an upload through the API, with its audit row
/// (`file.uploaded`). Run [`check_upload`] first (before reading the body).
pub async fn upload(
    tx: &mut ScopedTx,
    store: &FileStore,
    staged: StagedBlob,
    new: NewFile<'_>,
    decision: &Decision,
) -> Result<FileRecord> {
    let file = create(tx, store, staged, new).await?;
    audit::record(
        tx,
        AuditEntry::new("file.uploaded")
            .entity(ENTITY, file.id)
            .space(file.space_id)
            .details(serde_json::json!({
                "name": file.name,
                "mime": file.mime,
                "bytes": file.bytes,
            }))
            .via(decision),
    )
    .await?;
    Ok(file)
}

/// A file in a space the person `tx` acts for may see (404 otherwise, also
/// when deleted). For module code that checked its own permissions; the
/// API's routes use [`get_visible`].
pub async fn get(tx: &mut ScopedTx, id: Uuid) -> Result<FileRecord> {
    Ok(fetch_row(tx, id).await?.into())
}

/// [`get`], also checking the owner kind's read permission: a return label
/// is 404 for someone without `returns.read`, as if it were not there.
pub async fn get_visible(tx: &mut ScopedTx, actor: &Actor, id: Uuid) -> Result<FileRecord> {
    let row = fetch_row(tx, id).await?;
    if !may_read(actor, row.read_permission.as_deref()) {
        return Err(Error::not_found("file"));
    }
    Ok(row.into())
}

/// The owner kind's write permission, or 403.
fn require_write(actor: &Actor, row: &Row) -> Result<()> {
    match row.write_permission.as_deref() {
        Some(permission) => actor.require_permission(permission),
        None => Ok(()),
    }
}

/// Filters of `GET /api/v1/files`.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FileFilter {
    /// Only this space (then `scope` is ignored).
    pub space_id: Option<Uuid>,
    /// `mine`, `shared` or `all`; absent = your personal space and the shared ones.
    pub scope: Option<SpaceScope>,
}

/// Files the person may see, oldest first: in spaces they can see, and of
/// an owner kind whose read permission they hold.
pub async fn list(
    tx: &mut ScopedTx,
    actor: &Actor,
    filter: &FileFilter,
    page: &PageQuery,
) -> Result<Page<FileRecord>> {
    let permissions: Vec<String> = actor.permissions().iter().cloned().collect();
    let rows = sqlx::query_as!(
        Row,
        r#"SELECT f.id, f.space_id, f.original_name, f.mime, f.bytes, f.sha256, f.width, f.height,
                  f.owner_kind, k.read_permission AS "read_permission?",
                  k.write_permission AS "write_permission?",
                  f.created_by, f.created_at, f.updated_at, f.version
           FROM core.files f
           LEFT JOIN core.entity_kinds k ON k.kind = f.owner_kind
           WHERE f.deleted_at IS NULL
             AND CASE WHEN $1::uuid IS NULL THEN core.space_in_scope(f.space_id, $2)
                      ELSE f.space_id = $1 END
             AND ($3::uuid IS NULL OR f.id > $3)
             AND ($5 OR k.read_permission IS NULL OR k.read_permission = ANY($6))
           ORDER BY f.id LIMIT $4"#,
        filter.space_id,
        SpaceScope::as_sql(filter.scope),
        page.after,
        page.fetch_limit(),
        actor.is_admin(),
        &permissions,
    )
    .fetch_all(&mut **tx)
    .await?;
    let files: Vec<FileRecord> = rows.into_iter().map(Into::into).collect();
    Ok(Page::from_rows(files, page, |f| f.id))
}

/// Renames a file (editor of its space, or the admin; for a file that
/// belongs to a module also its kind's write permission), if it is still at
/// `version`. Audited as `file.renamed`.
pub async fn rename(
    tx: &mut ScopedTx,
    actor: &Actor,
    id: Uuid,
    version: i32,
    new_name: &str,
) -> Result<FileRecord> {
    let row = fetch_row(tx, id).await?;
    if !may_read(actor, row.read_permission.as_deref()) {
        return Err(Error::not_found("file"));
    }
    require_write(actor, &row)?;
    let current: FileRecord = row.into();
    let decision = authz::require(tx, actor, None, current.space_id, Access::Write).await?;
    // Cleaned like an upload's name; the type's extension is added when the
    // new name has none.
    let cleaned = name::sanitize_rename(new_name)?;
    let name = match FileType::from_mime(&current.mime) {
        Some(file_type) => name::sanitize(Some(&cleaned), file_type),
        None => cleaned,
    };
    let renamed = sqlx::query_scalar!(
        "UPDATE core.files SET original_name = $3 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL \
         RETURNING id",
        id,
        version,
        name,
    )
    .fetch_optional(&mut **tx)
    .await?;
    if renamed.is_none() {
        return Err(Error::PreconditionFailed(
            "someone else changed this file first".into(),
        ));
    }
    let file: FileRecord = fetch_row(tx, id).await?.into();
    audit::record(
        tx,
        AuditEntry::new("file.renamed")
            .entity(ENTITY, file.id)
            .space(file.space_id)
            .details(serde_json::json!({ "from": current.name, "to": file.name }))
            .via(&decision),
    )
    .await?;
    Ok(file)
}

/// Soft-deletes a file (editor of its space, or the admin; for a file that
/// belongs to a module also its kind's write permission), if it is still
/// at `version`. The blob stays for 30 days, then garbage collection removes
/// the row and, when nothing else uses the content, the blob. Audited as
/// `file.deleted`.
pub async fn delete(tx: &mut ScopedTx, actor: &Actor, id: Uuid, version: i32) -> Result<()> {
    let row = fetch_row(tx, id).await?;
    if !may_read(actor, row.read_permission.as_deref()) {
        return Err(Error::not_found("file"));
    }
    require_write(actor, &row)?;
    let current: FileRecord = row.into();
    let decision = authz::require(tx, actor, None, current.space_id, Access::Write).await?;
    let deleted = sqlx::query_scalar!(
        "UPDATE core.files SET deleted_at = now() \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING id",
        id,
        version,
    )
    .fetch_optional(&mut **tx)
    .await?;
    if deleted.is_none() {
        return Err(Error::PreconditionFailed(
            "someone else changed this file first".into(),
        ));
    }
    audit::record(
        tx,
        AuditEntry::new("file.deleted")
            .entity(ENTITY, id)
            .space(current.space_id)
            .details(serde_json::json!({ "name": current.name }))
            .via(&decision),
    )
    .await
}

/// Start-up hook: loads the master key (secrets share `StorageConfig`),
/// prepares the store, registers the [`FileStore`] service and starts
/// garbage collection.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    crate::secrets::start(boot)?;
    let config = FilesConfig::load(boot.env).map_err(|e| Error::internal(e.to_string()))?;
    let store = FileStore::new(boot.config.storage.files_dir.clone(), config.max_bytes);
    store.prepare().await?;
    tracing::info!(
        root = %store.root().display(),
        max_mb = config.max_bytes / (1024 * 1024),
        "file store ready"
    );
    boot.services.insert(store.clone());
    gc::spawn(boot, store);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn loads_the_size_limit() {
        let src = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            move |name: &str| map.get(name).cloned()
        };
        assert_eq!(
            FilesConfig::load(&src(&[])).unwrap().max_bytes,
            50 * 1024 * 1024
        );
        assert_eq!(
            FilesConfig::load(&src(&[("THUIS_FILES_MAX_MB", "2")]))
                .unwrap()
                .max_bytes,
            2 * 1024 * 1024
        );
        assert!(FilesConfig::load(&src(&[("THUIS_FILES_MAX_MB", "0")])).is_err());
        assert!(FilesConfig::load(&src(&[("THUIS_FILES_MAX_MB", "lots")])).is_err());
    }
}
