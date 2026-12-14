//! The import bundle (today's "copy into household" dump, snake_case) and
//! the report.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::model::InventoryShortCodeChange;

/// The only bundle format so far.
pub const FORMAT: u32 = 1;

/// Today's place kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InventoryImportKind {
    /// Someone made it.
    #[default]
    Normal,
    /// Today's drop zone (`drop-zone-space`, `drop-zone`).
    System,
}

/// What an import copies into a space.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportBundle {
    /// The target space (you need editor there).
    pub space_id: Uuid,
    /// Always 1.
    pub format: u32,
    /// Today's spaces.
    #[serde(default)]
    pub places: Vec<InventoryImportPlace>,
    /// Containers.
    #[serde(default)]
    pub containers: Vec<InventoryImportContainer>,
    /// Items.
    #[serde(default)]
    pub items: Vec<InventoryImportItem>,
    /// Tags.
    #[serde(default)]
    pub tags: Vec<InventoryImportTag>,
    /// Which item has which tag.
    #[serde(default)]
    pub item_tags: Vec<InventoryImportItemTag>,
    /// QR labels.
    #[serde(default)]
    pub qr_bindings: Vec<InventoryImportQrBinding>,
    /// Photos, without their bytes (`PUT /photos/{id}/content` follows).
    #[serde(default)]
    pub photos: Vec<InventoryImportPhoto>,
}

impl InventoryImportBundle {
    /// Rows in the bundle.
    pub fn rows(&self) -> usize {
        self.places.len()
            + self.containers.len()
            + self.items.len()
            + self.tags.len()
            + self.item_tags.len()
            + self.qr_bindings.len()
            + self.photos.len()
    }
}

/// A place (today: a space).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportPlace {
    /// A UUID, or `drop-zone-space`.
    pub id: String,
    /// Its name.
    pub name: String,
    /// SF Symbol name or emoji.
    pub icon: String,
    /// `#RRGGBB`.
    pub color: String,
    /// `system` is the drop zone.
    #[serde(default)]
    pub kind: InventoryImportKind,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// A container.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportContainer {
    /// A UUID, or `drop-zone`.
    pub id: String,
    /// Its place.
    pub place_id: String,
    /// Its name, if any.
    pub name: Option<String>,
    /// box, drawer, shelf, cabinet, bin, bag, crate or other.
    pub visual_type: String,
    /// The code on its label.
    pub short_code: String,
    /// `system` is the drop zone's.
    #[serde(default)]
    pub kind: InventoryImportKind,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// An item.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportItem {
    /// A UUID.
    pub id: String,
    /// Its container (`drop-zone` for the drop zone).
    pub container_id: String,
    /// Its name; empty for one that has no name yet.
    pub name: String,
    /// Its category.
    pub category: Option<String>,
    /// How many (kept within 0-9999).
    pub quantity: i64,
    /// Notes.
    pub notes: Option<String>,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// A tag.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportTag {
    /// A UUID.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Today's normalised name (recomputed on import).
    #[serde(default)]
    pub normalized_name: String,
    /// When.
    pub created_at: DateTime<Utc>,
}

/// That an item has a tag.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportItemTag {
    /// The item.
    pub item_id: String,
    /// The tag.
    pub tag_id: String,
}

/// A QR label's link.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportQrBinding {
    /// A UUID.
    pub id: String,
    /// 32 hex characters.
    pub token: String,
    /// The container.
    pub container_id: String,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// A photo, without its bytes.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportPhoto {
    /// A UUID.
    pub id: String,
    /// The item.
    pub item_id: String,
    /// Width in pixels.
    pub width: Option<i64>,
    /// Height in pixels.
    pub height: Option<i64>,
    /// Size in bytes.
    pub byte_size: Option<i64>,
    /// When.
    pub created_at: DateTime<Utc>,
}

/// What happened to the rows of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportTally {
    /// New rows.
    pub created: u64,
    /// Rows the import was newer for.
    pub updated: u64,
    /// Rows that were the same or newer here.
    pub unchanged: u64,
    /// Deleted rows the import was newer for (back, updated).
    pub restored: u64,
    /// Rows not written (see `skipped`).
    pub skipped: u64,
}

/// Tallies per kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportCounts {
    /// Places.
    pub places: InventoryImportTally,
    /// Containers.
    pub containers: InventoryImportTally,
    /// Items.
    pub items: InventoryImportTally,
    /// Tags.
    pub tags: InventoryImportTally,
    /// Item tags.
    pub item_tags: InventoryImportTally,
    /// QR labels.
    pub qr_bindings: InventoryImportTally,
    /// Photos.
    pub photos: InventoryImportTally,
}

impl InventoryImportCounts {
    /// Rows created and updated (restored counts as updated), for the event.
    pub fn written(&self) -> (u64, u64) {
        let all = [
            self.places,
            self.containers,
            self.items,
            self.tags,
            self.item_tags,
            self.qr_bindings,
            self.photos,
        ];
        (
            all.iter().map(|t| t.created).sum(),
            all.iter().map(|t| t.updated + t.restored).sum(),
        )
    }
}

/// The kinds of rows an import reports on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InventoryImportEntity {
    /// A place.
    Place,
    /// A container.
    Container,
    /// An item.
    Item,
    /// A tag.
    Tag,
    /// An item tag (`id` is `<item id>/<tag id>`).
    ItemTag,
    /// A photo.
    Photo,
    /// A QR label.
    QrBinding,
}

pub use crate::model::InventoryImportSkipReason;

/// A row the import did not write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportSkip {
    /// What kind of row.
    pub entity: InventoryImportEntity,
    /// Its id in the bundle.
    pub id: String,
    /// Why.
    pub reason: InventoryImportSkipReason,
    /// More about it, if anything.
    pub detail: Option<String>,
}

/// The space's drop zone, which today's drop zone maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportDropZone {
    /// The drop-zone place.
    pub place_id: Uuid,
    /// Its container.
    pub container_id: Uuid,
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryImportReport {
    /// The target space.
    pub space_id: Uuid,
    /// Per kind.
    pub counts: InventoryImportCounts,
    /// Rows not written (the first 500).
    pub skipped: Vec<InventoryImportSkip>,
    /// Containers that got a new short code (theirs was taken here).
    pub short_codes_changed: Vec<InventoryShortCodeChange>,
    /// Live imported photos without their picture yet: send each with `PUT
    /// /photos/{id}/content`.
    pub photos_awaiting_content: Vec<Uuid>,
    /// The drop zone today's one maps to, when the bundle has one.
    pub drop_zone: Option<InventoryImportDropZone>,
}
