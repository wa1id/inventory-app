//! `thuis admin inventory ...`: the household server import and the phone
//! backup import. The binary connects (system identity, `ScopedDb`) and
//! hands over the file store; everything else is here. Output is returned
//! as text for the binary to print.

use std::fmt::Write as _;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde::Serialize;
use thuis_kernel::access::Decision;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::files::{self, FileStore, NewFile};
use thuis_kernel::{Error, Result};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::import::pictures::{self, Kind, Pictures};
use crate::import::sqlite::{self, PhotoFile};
use crate::import::{self, InventoryImportReport, Options, Source};
use crate::photos::{self as photo_rows, MAX_THUMB_BYTES, store_with_limit};

/// `thuis admin inventory ...`.
#[derive(Debug, Subcommand)]
pub enum InventoryCommand {
    /// Copy the household server's inventory (its SQLite file) into a space.
    ImportHousehold(HouseholdArgs),
    /// Copy a phone backup (today's app, kept by the Worker in R2) into a
    /// space. The recovery code is read from --code-file or stdin.
    ImportR2Backup(BackupArgs),
}

/// Options both imports share.
#[derive(Debug, Args)]
pub struct Target {
    /// The space: its id, `home` (the shared space named Home), or
    /// `personal:<person id or display name>`.
    #[arg(long)]
    pub space: String,
    /// Who the new rows were made by (a person's id or display name);
    /// default: the personal space's owner, else the oldest active admin.
    #[arg(long)]
    pub created_by: Option<String>,
    /// Run everything, then roll back: nothing is stored.
    #[arg(long)]
    pub dry_run: bool,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `import-household`.
#[derive(Debug, Args)]
pub struct HouseholdArgs {
    /// The household server's inventory.db (opened read-only).
    #[arg(long)]
    pub sqlite: PathBuf,
    /// A directory with `<photo id>.webp` and `<photo id>-thumb.webp`.
    #[arg(long, conflicts_with = "photos_worker")]
    pub photos_dir: Option<PathBuf>,
    /// The Worker's origin, for `/v1/household/photos/<id>`.
    #[arg(long, requires = "photos_secret_file")]
    pub photos_worker: Option<String>,
    /// A file holding the household photo secret.
    #[arg(long, requires = "photos_worker")]
    pub photos_secret_file: Option<PathBuf>,
    #[command(flatten)]
    pub target: Target,
}

/// `import-r2-backup`.
#[derive(Debug, Args)]
pub struct BackupArgs {
    /// The Worker's origin (the one the app's sync settings name).
    #[arg(long, conflicts_with = "mirror", required_unless_present = "mirror")]
    pub worker: Option<String>,
    /// A copy of the R2 objects: `<dir>/backups/<account>/<millis>.db` and
    /// `<dir>/photos/<account>/<id>.jpg`.
    #[arg(long)]
    pub mirror: Option<PathBuf>,
    /// Which backup: its id (milliseconds) or `latest`.
    #[arg(long, default_value = "latest")]
    pub backup: String,
    /// A file whose first line is the recovery code (else stdin).
    #[arg(long)]
    pub code_file: Option<PathBuf>,
    /// A file holding the app key the Worker may ask for (`x-inventory-key`).
    #[arg(long)]
    pub app_key_file: Option<PathBuf>,
    #[command(flatten)]
    pub target: Target,
}

/// What the command did with photo bytes.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PhotoOutcome {
    /// Pictures stored.
    pub stored: u64,
    /// Thumbnails stored (fetched or made).
    pub thumbnails: u64,
    /// Photos whose picture is still missing, and why.
    pub missing: Vec<MissingPhoto>,
}

/// A photo whose picture did not arrive.
#[derive(Debug, Clone, Serialize)]
pub struct MissingPhoto {
    /// Photo id.
    pub id: Uuid,
    /// `not_found`, `no_remote_copy`, `no_source`, `not_a_picture`, or
    /// `failed: ..`.
    pub reason: String,
}

/// The JSON output.
#[derive(Debug, Clone, Serialize)]
pub struct Output {
    /// Rolled back?
    pub dry_run: bool,
    /// The import's report.
    pub report: InventoryImportReport,
    /// Photo bytes.
    pub photos: PhotoOutcome,
}

fn read_secret_file(path: &Path, what: &str) -> Result<Zeroizing<String>> {
    let raw = Zeroizing::new(
        std::fs::read_to_string(path)
            .map_err(|e| Error::invalid(format!("cannot read the {what} file: {}", e.kind())))?,
    );
    let first = Zeroizing::new(raw.lines().next().unwrap_or_default().trim().to_owned());
    if first.is_empty() {
        return Err(Error::invalid(format!("the {what} file is empty")));
    }
    Ok(first)
}

fn read_code(code_file: Option<&Path>) -> Result<Zeroizing<String>> {
    let code = match code_file {
        Some(path) => read_secret_file(path, "recovery code")?,
        None => {
            let mut line = Zeroizing::new(String::new());
            std::io::stdin()
                .lock()
                .take(256)
                .read_line(&mut line)
                .map_err(|e| Error::invalid(format!("cannot read stdin: {}", e.kind())))?;
            Zeroizing::new(line.trim().to_owned())
        }
    };
    if import::recovery::secret(&code).is_none() {
        return Err(Error::invalid(
            "that is not a recovery code (26 characters, as the app shows it)",
        ));
    }
    Ok(code)
}

/// Finds the target space (as the system identity, which sees all).
async fn find_space(tx: &mut ScopedTx, spec: &str) -> Result<(Uuid, Option<Uuid>)> {
    let spec = spec.trim();
    if let Ok(id) = Uuid::parse_str(spec) {
        let row = sqlx::query!(
            "SELECT id, owner_id FROM core.spaces WHERE id = $1 AND deleted_at IS NULL",
            id
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| Error::invalid(format!("no live space {id}")))?;
        return Ok((row.id, row.owner_id));
    }
    if spec.eq_ignore_ascii_case("home") {
        let shared = sqlx::query!(
            "SELECT id, name FROM core.spaces \
              WHERE kind = 'shared' AND deleted_at IS NULL ORDER BY name, id"
        )
        .fetch_all(&mut **tx)
        .await?;
        let homes: Vec<_> = shared
            .iter()
            .filter(|s| s.name.trim().eq_ignore_ascii_case("home"))
            .collect();
        if let [only] = homes.as_slice() {
            return Ok((only.id, None));
        }
        let list: Vec<String> = shared
            .iter()
            .map(|s| format!("{} ({})", s.name, s.id))
            .collect();
        return Err(Error::invalid(format!(
            "{} shared spaces are named Home; give the space's id. Shared spaces: {}",
            homes.len(),
            if list.is_empty() {
                "none".to_owned()
            } else {
                list.join(", ")
            }
        )));
    }
    if let Some(person) = spec.strip_prefix("personal:") {
        let user = find_person(tx, person).await?;
        let id = sqlx::query_scalar!(
            "SELECT id FROM core.spaces \
              WHERE kind = 'personal' AND owner_id = $1 AND deleted_at IS NULL",
            user
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| Error::invalid("that person has no live personal space"))?;
        return Ok((id, Some(user)));
    }
    Err(Error::invalid(
        "--space takes a space id, home, or personal:<person id or display name>",
    ))
}

/// A person by id or display name (case-insensitive, unique).
async fn find_person(tx: &mut ScopedTx, spec: &str) -> Result<Uuid> {
    let spec = spec.trim();
    if let Ok(id) = Uuid::parse_str(spec) {
        return sqlx::query_scalar!(
            "SELECT id FROM core.users WHERE id = $1 AND kind = 'person'",
            id
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| Error::invalid(format!("no person {id}")));
    }
    let found = sqlx::query_scalar!(
        "SELECT id FROM core.users \
          WHERE kind = 'person' AND lower(btrim(display_name)) = lower($1) ORDER BY created_at",
        spec
    )
    .fetch_all(&mut **tx)
    .await?;
    match found.as_slice() {
        [only] => Ok(*only),
        [] => Err(Error::invalid(format!("nobody is called {spec:?}"))),
        _ => Err(Error::invalid(format!(
            "{} people are called {spec:?}; give the person's id",
            found.len()
        ))),
    }
}

async fn oldest_admin(tx: &mut ScopedTx) -> Result<Uuid> {
    sqlx::query_scalar!(
        "SELECT id FROM core.users \
          WHERE is_admin AND status = 'active' AND kind = 'person' ORDER BY created_at, id LIMIT 1"
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::invalid("there is no active admin; give --created-by"))
}

/// Runs a command. `db` acts as the system identity; `store` is the file
/// store (`THUIS_FILES_DIR`). Returns what to print.
pub async fn run(command: InventoryCommand, db: &ScopedDb, store: &FileStore) -> Result<String> {
    store.prepare().await?;
    match command {
        InventoryCommand::ImportHousehold(args) => household(args, db, store).await,
        InventoryCommand::ImportR2Backup(args) => backup(args, db, store).await,
    }
}

async fn household(args: HouseholdArgs, db: &ScopedDb, store: &FileStore) -> Result<String> {
    let pictures = match (
        &args.photos_dir,
        &args.photos_worker,
        &args.photos_secret_file,
    ) {
        (Some(dir), _, _) => Pictures::Dir(dir.clone()),
        (None, Some(origin), Some(secret_file)) => Pictures::HouseholdWorker {
            client: pictures::client().map_err(Error::internal)?,
            origin: pictures::origin(origin).map_err(Error::invalid)?,
            secret: read_secret_file(secret_file, "photo secret")?,
        },
        _ => Pictures::None,
    };
    // Read a private copy (with its WAL, when the server left one): the
    // household file itself is never opened, so nothing can change it.
    let main = std::fs::read(&args.sqlite).map_err(|e| {
        Error::invalid(format!(
            "cannot read {}: {}",
            args.sqlite.display(),
            e.kind()
        ))
    })?;
    let mut wal_path = args.sqlite.clone().into_os_string();
    wal_path.push("-wal");
    let wal = std::fs::read(PathBuf::from(wal_path)).ok();
    let snapshot = read_copy(store, &main, wal.as_deref()).await?;
    drop(main);
    tracing::info!(
        schema = snapshot.schema_version,
        rows = snapshot.bundle.rows(),
        "read the household SQLite"
    );
    finish(
        &args.target,
        db,
        store,
        snapshot,
        &pictures,
        Source::Household,
    )
    .await
}

/// Writes `main` (and its WAL) to a private file in the file store's tmp
/// directory, reads it, and removes the copy.
async fn read_copy(store: &FileStore, main: &[u8], wal: Option<&[u8]>) -> Result<sqlite::Snapshot> {
    let temp = store
        .tmp_dir()
        .join(format!("{}.import.db", Uuid::now_v7()));
    let side = |suffix: &str| {
        let mut p = temp.clone().into_os_string();
        p.push(suffix);
        PathBuf::from(p)
    };
    let written = write_private(&temp, main).and_then(|()| match wal {
        Some(wal) => write_private(&side("-wal"), wal),
        None => Ok(()),
    });
    let snapshot = match written {
        Ok(()) => read_sqlite(temp.clone()).await,
        Err(e) => Err(e),
    };
    for path in [temp.clone(), side("-wal"), side("-shm")] {
        let _ = std::fs::remove_file(path);
    }
    snapshot
}

async fn read_sqlite(path: PathBuf) -> Result<sqlite::Snapshot> {
    tokio::task::spawn_blocking(move || sqlite::read(&path, Uuid::nil()))
        .await
        .map_err(|e| Error::internal(format!("the SQLite reader stopped: {e}")))?
        .map_err(|e| Error::invalid(e.to_string()))
}

async fn backup(args: BackupArgs, db: &ScopedDb, store: &FileStore) -> Result<String> {
    let code = read_code(args.code_file.as_deref())?;
    let secret = import::recovery::secret(&code)
        .ok_or_else(|| Error::invalid("that is not a recovery code"))?;
    let account = import::recovery::account_id(&secret);
    drop(secret);
    let app_key = args
        .app_key_file
        .as_deref()
        .map(|p| read_secret_file(p, "app key"))
        .transpose()?;
    let wanted = args.backup.trim().to_owned();
    if wanted != "latest" && !wanted.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::invalid(
            "--backup takes a backup id (digits) or latest",
        ));
    }

    let (bytes, pictures) = match (&args.worker, &args.mirror) {
        (Some(origin), _) => {
            let client = pictures::client().map_err(Error::internal)?;
            let origin = pictures::origin(origin).map_err(Error::invalid)?;
            let mut request = client
                .get(format!("{origin}/v1/backups/{wanted}"))
                .bearer_auth(code.as_str());
            if let Some(key) = &app_key {
                request = request.header("x-inventory-key", key.as_str());
            }
            let (bytes, headers) = pictures::download(request, pictures::MAX_BACKUP_BYTES)
                .await
                .map_err(Error::invalid)?
                .ok_or_else(|| Error::invalid("the Worker has no such backup for this code"))?;
            let schema: Option<i64> = headers
                .get("x-snapshot-schema-version")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok());
            if schema.is_some_and(|s| s > sqlite::LATEST_SCHEMA) {
                return Err(Error::invalid(format!(
                    "the backup's schema version {} is newer than this server reads (1-{})",
                    schema.unwrap_or_default(),
                    sqlite::LATEST_SCHEMA
                )));
            }
            (
                bytes,
                Pictures::PhoneWorker {
                    client,
                    origin,
                    code: code.clone(),
                    app_key,
                },
            )
        }
        (None, Some(dir)) => {
            let backups = dir.join("backups").join(&account);
            let file = if wanted == "latest" {
                latest_backup(&backups)?
            } else {
                backups.join(format!("{wanted}.db"))
            };
            let bytes = std::fs::read(&file)
                .map_err(|_| Error::invalid("the mirror has no such backup for this code"))?;
            (
                bytes,
                Pictures::PhoneMirror(dir.join("photos").join(&account)),
            )
        }
        (None, None) => return Err(Error::invalid("give --worker or --mirror")),
    };
    drop(code);

    // A private temp file in the file store's own tmp directory.
    let snapshot = read_copy(store, &bytes, None).await?;
    drop(bytes);
    tracing::info!(
        schema = snapshot.schema_version,
        rows = snapshot.bundle.rows(),
        "read the phone backup"
    );
    finish(
        &args.target,
        db,
        store,
        snapshot,
        &pictures,
        Source::PhoneBackup,
    )
    .await
}

fn latest_backup(dir: &Path) -> Result<PathBuf> {
    let entries = std::fs::read_dir(dir)
        .map_err(|_| Error::invalid("the mirror has no backups for this code"))?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let millis = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".db"))
            .and_then(|n| n.parse::<u64>().ok());
        if let Some(m) = millis
            && best.as_ref().is_none_or(|(b, _)| m > *b)
        {
            best = Some((m, path));
        }
    }
    best.map(|(_, p)| p)
        .ok_or_else(|| Error::invalid("the mirror has no backups for this code"))
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| Error::internal(format!("cannot write a temp file: {e}")))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| Error::internal(format!("cannot write a temp file: {e}")))
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::write(path, bytes)
        .map_err(|e| Error::internal(format!("cannot write a temp file: {e}")))
}

/// Applies the snapshot, stores photo bytes, commits (or rolls back), and
/// formats the output.
async fn finish(
    target: &Target,
    db: &ScopedDb,
    store: &FileStore,
    mut snapshot: sqlite::Snapshot,
    pictures: &Pictures,
    source: Source,
) -> Result<String> {
    let mut tx = db.begin().await?;
    let (space_id, owner) = find_space(&mut tx, &target.space).await?;
    let created_by = match &target.created_by {
        Some(spec) => find_person(&mut tx, spec).await?,
        None => match owner {
            Some(owner) => owner,
            None => oldest_admin(&mut tx).await?,
        },
    };
    snapshot.bundle.space_id = space_id;
    // The system identity acts with admin rights.
    let decision = Decision::AllowedViaAdmin;
    let mut report = import::apply(
        &mut tx,
        &snapshot.bundle,
        Options {
            source,
            decision: &decision,
            created_by: Some(created_by),
        },
    )
    .await?;
    let photos = if target.dry_run {
        PhotoOutcome {
            missing: report
                .photos_awaiting_content
                .iter()
                .map(|id| MissingPhoto {
                    id: *id,
                    reason: "dry_run".into(),
                })
                .collect(),
            ..PhotoOutcome::default()
        }
    } else {
        store_pictures(&mut tx, store, &report, &snapshot.photos, pictures, source).await?
    };
    let still_missing: Vec<Uuid> = photos.missing.iter().map(|m| m.id).collect();
    report
        .photos_awaiting_content
        .retain(|id| still_missing.contains(id));
    if target.dry_run {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    let output = Output {
        dry_run: target.dry_run,
        report,
        photos,
    };
    if target.json {
        serde_json::to_string_pretty(&output).map_err(|e| Error::internal(e.to_string()))
    } else {
        Ok(text_report(&output))
    }
}

async fn store_pictures(
    tx: &mut ScopedTx,
    store: &FileStore,
    report: &InventoryImportReport,
    rows: &[PhotoFile],
    pictures: &Pictures,
    source: Source,
) -> Result<PhotoOutcome> {
    let full_store = store_with_limit(store, photo_rows::MAX_PHOTO_BYTES);
    let thumb_store = store_with_limit(store, MAX_THUMB_BYTES);
    let mut out = PhotoOutcome::default();
    for id in &report.photos_awaiting_content {
        let key = id.to_string();
        let row = rows.iter().find(|r| r.id.eq_ignore_ascii_case(&key));
        if matches!(pictures, Pictures::None) {
            out.missing.push(MissingPhoto {
                id: *id,
                reason: "no_source".into(),
            });
            continue;
        }
        if source == Source::PhoneBackup && row.is_some_and(|r| !r.remote_synced) {
            out.missing.push(MissingPhoto {
                id: *id,
                reason: "no_remote_copy".into(),
            });
            continue;
        }
        let raw_id = row.map_or(key.as_str(), |r| r.id.as_str());
        let full = match pictures.fetch(raw_id, Kind::Full).await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                out.missing.push(MissingPhoto {
                    id: *id,
                    reason: "not_found".into(),
                });
                continue;
            }
            Err(reason) => {
                out.missing.push(MissingPhoto {
                    id: *id,
                    reason: format!("failed: {reason}"),
                });
                continue;
            }
        };
        let staged = match full_store.stage_bytes(&full).await {
            Ok(s) if s.file_type().is_image() => s,
            Ok(_) | Err(_) => {
                out.missing.push(MissingPhoto {
                    id: *id,
                    reason: "not_a_picture".into(),
                });
                continue;
            }
        };
        let space_id = report.space_id;
        let file = files::create(
            tx,
            &full_store,
            staged,
            NewFile {
                space_id,
                name: None,
                owner: Some(crate::support::entity::ITEM),
            },
        )
        .await?;
        let thumb_bytes = if pictures.has_thumbnails() {
            pictures.fetch(raw_id, Kind::Thumb).await.ok().flatten()
        } else {
            pictures::thumbnail(&full)
        };
        let thumb = match thumb_bytes {
            Some(bytes) => match thumb_store.stage_bytes(&bytes).await {
                Ok(s) if s.file_type().is_image() => Some(
                    files::create(
                        tx,
                        &thumb_store,
                        s,
                        NewFile {
                            space_id,
                            name: None,
                            owner: Some(crate::support::entity::ITEM),
                        },
                    )
                    .await?,
                ),
                _ => None,
            },
            None => None,
        };
        sqlx::query!(
            "UPDATE inventory.item_photos \
                SET file_id = $2, thumb_file_id = coalesce($3, thumb_file_id), \
                    width = coalesce($4, width), height = coalesce($5, height), byte_size = $6 \
              WHERE id = $1 AND file_id IS NULL",
            id,
            file.id,
            thumb.as_ref().map(|t| t.id),
            file.width,
            file.height,
            file.bytes,
        )
        .execute(&mut **tx)
        .await?;
        out.stored += 1;
        if thumb.is_some() {
            out.thumbnails += 1;
        }
    }
    Ok(out)
}

fn text_report(o: &Output) -> String {
    let r = &o.report;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{} into space {}",
        if o.dry_run {
            "Dry run (rolled back)"
        } else {
            "Imported"
        },
        r.space_id
    );
    let _ = writeln!(
        s,
        "{:<12} {:>8} {:>8} {:>9} {:>9} {:>8}",
        "", "created", "updated", "unchanged", "restored", "skipped"
    );
    let c = &r.counts;
    for (name, t) in [
        ("places", c.places),
        ("containers", c.containers),
        ("items", c.items),
        ("tags", c.tags),
        ("item tags", c.item_tags),
        ("qr labels", c.qr_bindings),
        ("photos", c.photos),
    ] {
        let _ = writeln!(
            s,
            "{name:<12} {:>8} {:>8} {:>9} {:>9} {:>8}",
            t.created, t.updated, t.unchanged, t.restored, t.skipped
        );
    }
    if let Some(z) = &r.drop_zone {
        let _ = writeln!(
            s,
            "drop zone: place {}, container {}",
            z.place_id, z.container_id
        );
    }
    for change in &r.short_codes_changed {
        let _ = writeln!(
            s,
            "new short code: {} -> {} ({})",
            change.old, change.new, change.container_id
        );
    }
    for skip in &r.skipped {
        let _ = writeln!(
            s,
            "skipped {} {}: {}{}",
            word(&skip.entity),
            skip.id,
            skip.reason.as_str(),
            skip.detail
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(
        s,
        "photos: {} stored, {} thumbnails, {} without a picture",
        o.photos.stored,
        o.photos.thumbnails,
        o.photos.missing.len()
    );
    for m in &o.photos.missing {
        let _ = writeln!(s, "  {}: {}", m.id, m.reason);
    }
    s
}

/// A value's word in the JSON report (`place`, `item_tag`), for the text
/// output: the same words as `--json` and the contract.
fn word<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::word;
    use crate::import::bundle::InventoryImportEntity;

    #[test]
    fn the_text_report_uses_the_json_words() {
        assert_eq!(word(&InventoryImportEntity::ItemTag), "item_tag");
        assert_eq!(word(&InventoryImportEntity::QrBinding), "qr_binding");
    }
}
