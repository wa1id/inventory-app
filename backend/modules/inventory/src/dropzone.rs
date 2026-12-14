//! The drop zone: per space one place and one container for things that
//! are not sorted yet. Made on first need, in the caller's transaction.

use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Result};
use uuid::Uuid;

use crate::codes::DROP_ZONE_CODE;
use crate::text;

/// The drop zone's name as stored (apps show their own).
pub const NAME: &str = "Drop zone";
/// Its icon.
pub const ICON: &str = "tray";
/// Its color.
pub const COLOR: &str = "#0F9BB0";

/// A space's drop zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DropZone {
    /// The drop-zone place.
    pub place_id: Uuid,
    /// Its container.
    pub container_id: Uuid,
    /// Whether this call made it (or part of it).
    pub created: bool,
}

/// The space's live drop zone, made when missing. The caller has checked
/// that the person may write in `space_id`; `created_by` (admin and system
/// only) names who made it, else the acting person.
pub async fn ensure(
    conn: &mut ScopedTx,
    space_id: Uuid,
    created_by: Option<Uuid>,
) -> Result<DropZone> {
    let place_doc = text::place_doc(NAME);
    let new_place = sqlx::query_scalar!(
        "INSERT INTO inventory.places (space_id, name, icon, color, kind, search_doc, created_by) \
         VALUES ($1, $2, $3, $4, 'drop_zone', $5, coalesce($6, core.current_user_id())) \
         ON CONFLICT (space_id) WHERE kind = 'drop_zone' AND deleted_at IS NULL DO NOTHING \
         RETURNING id",
        space_id,
        NAME,
        ICON,
        COLOR,
        place_doc,
        created_by,
    )
    .fetch_optional(&mut **conn)
    .await?;
    let place_id = match new_place {
        Some(id) => id,
        None => sqlx::query_scalar!(
            "SELECT id FROM inventory.places \
              WHERE space_id = $1 AND kind = 'drop_zone' AND deleted_at IS NULL",
            space_id
        )
        .fetch_optional(&mut **conn)
        .await?
        .ok_or_else(|| Error::internal("the drop zone place vanished"))?,
    };
    let container_doc = text::container_doc(None, DROP_ZONE_CODE);
    let new_container = sqlx::query_scalar!(
        "INSERT INTO inventory.containers \
                (space_id, place_id, name, visual_type, short_code, kind, search_doc, created_by) \
         VALUES ($1, $2, NULL, 'other', $3, 'drop_zone', $4, coalesce($5, core.current_user_id())) \
         ON CONFLICT (space_id) WHERE kind = 'drop_zone' AND deleted_at IS NULL DO NOTHING \
         RETURNING id",
        space_id,
        place_id,
        DROP_ZONE_CODE,
        container_doc,
        created_by,
    )
    .fetch_optional(&mut **conn)
    .await?;
    let created = new_place.is_some() || new_container.is_some();
    let container_id = match new_container {
        Some(id) => id,
        None => sqlx::query_scalar!(
            "SELECT id FROM inventory.containers \
              WHERE space_id = $1 AND kind = 'drop_zone' AND deleted_at IS NULL",
            space_id
        )
        .fetch_optional(&mut **conn)
        .await?
        .ok_or_else(|| Error::internal("the drop zone container vanished"))?,
    };
    Ok(DropZone {
        place_id,
        container_id,
        created,
    })
}

/// The 409 for changing a drop zone itself.
pub fn refuse(what: &str) -> Error {
    Error::conflict(format!("The drop zone cannot be {what}."))
}
