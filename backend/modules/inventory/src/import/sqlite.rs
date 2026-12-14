//! Reading today's SQLite (`src/db/migrations.ts`, schema versions 1-7) into
//! an import bundle. The file is opened read-only.

use std::path::Path;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};
use uuid::Uuid;

use super::bundle::{
    FORMAT, InventoryImportBundle, InventoryImportContainer, InventoryImportItem,
    InventoryImportItemTag, InventoryImportKind, InventoryImportPhoto, InventoryImportPlace,
    InventoryImportQrBinding, InventoryImportTag,
};

/// The newest schema this server reads.
pub const LATEST_SCHEMA: i64 = 7;

/// A photo row as the SQLite has it (where its bytes may be).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoFile {
    /// Photo id.
    pub id: String,
    /// Today's `uri`.
    pub uri: String,
    /// Today's `thumb_uri` (schema 5+).
    pub thumb_uri: Option<String>,
    /// Whether the phone uploaded it (`remote_synced_at`, schema 4+).
    pub remote_synced: bool,
}

/// What a SQLite file holds.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Its `user_version`.
    pub schema_version: i64,
    /// The rows, as a bundle for `space_id`.
    pub bundle: InventoryImportBundle,
    /// Where the photos' bytes may be.
    pub photos: Vec<PhotoFile>,
}

/// Why a file could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// Not a SQLite file, or broken.
    #[error("cannot read the SQLite file: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// `user_version` 0: not an inventory database.
    #[error("this SQLite file is not an inventory database (user_version 0)")]
    NotInventory,
    /// Written by a newer app.
    #[error("schema version {0} is newer than this server reads (1-{LATEST_SCHEMA})")]
    TooNew(i64),
    /// A time that is not milliseconds since the epoch.
    #[error("{0} has a time that cannot be read")]
    BadTime(String),
}

fn time(ms: i64, what: &str) -> Result<DateTime<Utc>, ReadError> {
    DateTime::from_timestamp_millis(ms).ok_or_else(|| ReadError::BadTime(what.to_owned()))
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, ReadError> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt.query_map([table], |r| r.get::<_, String>(0))?;
    for name in names {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn kind(value: &str) -> InventoryImportKind {
    if value == "system" {
        InventoryImportKind::System
    } else {
        InventoryImportKind::Normal
    }
}

/// Reads `path` (read-only) into a bundle for `space_id`. Blocking: run it
/// on a blocking thread.
#[allow(clippy::too_many_lines)]
pub fn read(path: &Path, space_id: Uuid) -> Result<Snapshot, ReadError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 0 {
        return Err(ReadError::NotInventory);
    }
    if version > LATEST_SCHEMA {
        return Err(ReadError::TooNew(version));
    }
    let place_kind = has_column(&conn, "spaces", "kind")?;
    let container_kind = has_column(&conn, "containers", "kind")?;
    let synced = has_column(&conn, "item_photos", "remote_synced_at")?;
    let thumbs = has_column(&conn, "item_photos", "thumb_uri")?;

    let mut bundle = InventoryImportBundle {
        space_id,
        format: FORMAT,
        ..InventoryImportBundle::default()
    };

    let sql = if place_kind {
        "SELECT id, name, icon, color, kind, created_at, updated_at FROM spaces ORDER BY id"
    } else {
        "SELECT id, name, icon, color, 'normal', created_at, updated_at FROM spaces ORDER BY id"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
        ))
    })?;
    for row in rows {
        let (id, name, icon, color, k, created, updated) = row?;
        bundle.places.push(InventoryImportPlace {
            created_at: time(created, &id)?,
            updated_at: time(updated, &id)?,
            id,
            name,
            icon,
            color,
            kind: kind(&k),
        });
    }

    let sql = if container_kind {
        "SELECT id, space_id, name, visual_type, short_code, kind, created_at, updated_at \
           FROM containers ORDER BY id"
    } else {
        "SELECT id, space_id, name, visual_type, short_code, 'normal', created_at, updated_at \
           FROM containers ORDER BY id"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
        ))
    })?;
    for row in rows {
        let (id, place_id, name, visual_type, short_code, k, created, updated) = row?;
        bundle.containers.push(InventoryImportContainer {
            created_at: time(created, &id)?,
            updated_at: time(updated, &id)?,
            id,
            place_id,
            name,
            visual_type,
            short_code,
            kind: kind(&k),
        });
    }

    let mut stmt = conn.prepare(
        "SELECT id, container_id, name, category, quantity, notes, created_at, updated_at \
           FROM items ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
        ))
    })?;
    for row in rows {
        let (id, container_id, name, category, quantity, notes, created, updated) = row?;
        bundle.items.push(InventoryImportItem {
            created_at: time(created, &id)?,
            updated_at: time(updated, &id)?,
            id,
            container_id,
            name,
            category,
            quantity,
            notes,
        });
    }

    let mut stmt =
        conn.prepare("SELECT id, name, normalized_name, created_at FROM tags ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (id, name, normalized_name, created) = row?;
        bundle.tags.push(InventoryImportTag {
            created_at: time(created, &id)?,
            id,
            name,
            normalized_name,
        });
    }

    let mut stmt =
        conn.prepare("SELECT item_id, tag_id FROM item_tags ORDER BY item_id, tag_id")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (item_id, tag_id) = row?;
        bundle
            .item_tags
            .push(InventoryImportItemTag { item_id, tag_id });
    }

    let mut stmt = conn.prepare(
        "SELECT id, token, container_id, created_at, updated_at FROM qr_bindings ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (id, token, container_id, created, updated) = row?;
        bundle.qr_bindings.push(InventoryImportQrBinding {
            created_at: time(created, &id)?,
            updated_at: time(updated, &id)?,
            id,
            token,
            container_id,
        });
    }

    let sql = format!(
        "SELECT id, item_id, uri, width, height, byte_size, created_at, {}, {} \
           FROM item_photos ORDER BY id",
        if synced { "remote_synced_at" } else { "NULL" },
        if thumbs { "thumb_uri" } else { "NULL" },
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, Option<i64>>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, Option<i64>>(7)?,
            r.get::<_, Option<String>>(8)?,
        ))
    })?;
    let mut photos = Vec::new();
    for row in rows {
        let (id, item_id, uri, width, height, byte_size, created, synced_at, thumb_uri) = row?;
        photos.push(PhotoFile {
            id: id.clone(),
            uri,
            thumb_uri,
            remote_synced: synced_at.is_some(),
        });
        bundle.photos.push(InventoryImportPhoto {
            created_at: time(created, &id)?,
            id,
            item_id,
            width,
            height,
            byte_size,
        });
    }
    Ok(Snapshot {
        schema_version: version,
        bundle,
        photos,
    })
}
