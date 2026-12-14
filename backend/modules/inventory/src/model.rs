//! The module's API schemas. Every type is a named `ToSchema` (the Swift
//! client is generated from them) whose name starts with `Inventory`.
//! "Row" schemas (`InventoryPlace`, `InventoryItem`, ...) are what sync
//! sends and the REST endpoints embed; they carry tombstones (`deleted_at`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_kernel::{Error, Result, SpaceScope};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            /// The value stored and sent.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            /// From the stored value.
            pub fn from_text(value: &str) -> Option<Self> {
                match value {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }

            /// From the stored value (a 500 for anything else: the table's
            /// check makes that impossible).
            pub fn parse(value: &str) -> Result<Self> {
                Self::from_text(value).ok_or_else(|| {
                    Error::internal(format!(
                        concat!("unknown ", stringify!($name), " {:?}"),
                        value
                    ))
                })
            }
        }

        impl sqlx::Type<sqlx::Postgres> for $name {
            fn type_info() -> sqlx::postgres::PgTypeInfo {
                <&str as sqlx::Type<sqlx::Postgres>>::type_info()
            }

            fn compatible(ty: &sqlx::postgres::PgTypeInfo) -> bool {
                <&str as sqlx::Type<sqlx::Postgres>>::compatible(ty)
            }
        }

        impl<'r> sqlx::Decode<'r, sqlx::Postgres> for $name {
            fn decode(
                value: sqlx::postgres::PgValueRef<'r>,
            ) -> std::result::Result<Self, sqlx::error::BoxDynError> {
                let text = <&str as sqlx::Decode<sqlx::Postgres>>::decode(value)?;
                Self::from_text(text).ok_or_else(|| {
                    format!(concat!("unknown ", stringify!($name), " {:?}"), text).into()
                })
            }
        }
    };
}

text_enum!(
    /// A normal place, or the space's drop zone (unsorted things).
    InventoryPlaceKind {
        /// A place someone made.
        Normal => "normal",
        /// The drop zone: the apps show their own name for it.
        DropZone => "drop_zone",
    }
);

text_enum!(
    /// A normal container, or the space's drop-zone container.
    InventoryContainerKind {
        /// A container someone made.
        Normal => "normal",
        /// The drop zone's container (short code `DROP-ZONE`).
        DropZone => "drop_zone",
    }
);

text_enum!(
    /// What a container looks like.
    InventoryVisualType {
        /// A box (codes `BOX-`).
        Box => "box",
        /// A drawer (`DRW-`).
        Drawer => "drawer",
        /// A shelf (`SHF-`).
        Shelf => "shelf",
        /// A cabinet (`CAB-`).
        Cabinet => "cabinet",
        /// A bin (`BIN-`).
        Bin => "bin",
        /// A bag (`BAG-`).
        Bag => "bag",
        /// A crate (`CRT-`).
        Crate => "crate",
        /// Anything else (`CTR-`).
        Other => "other",
    }
);

text_enum!(
    /// The kinds of rows sync sends (departures name one).
    InventoryEntity {
        /// `inventory.places`.
        Place => "place",
        /// `inventory.containers`.
        Container => "container",
        /// `inventory.items`.
        Item => "item",
        /// `inventory.item_tags`.
        ItemTag => "item_tag",
        /// `inventory.item_photos`.
        Photo => "photo",
        /// `inventory.qr_bindings`.
        QrBinding => "qr_binding",
    }
);

text_enum!(
    /// What a scanned code is.
    InventoryScanOutcome {
        /// Linked to a container you can see.
        Bound => "bound",
        /// One of ours, linked to nothing you can see: offer "Link to a container".
        Unknown => "unknown",
        /// Not an inventory label.
        Invalid => "invalid",
    }
);

text_enum!(
    /// Nullable item fields a PATCH can clear.
    InventoryItemField {
        /// The category.
        Category => "category",
        /// The notes.
        Notes => "notes",
    }
);

text_enum!(
    /// Nullable container fields a PATCH can clear.
    InventoryContainerField {
        /// The name.
        Name => "name",
    }
);

text_enum!(
    /// How a search hit matched.
    InventoryMatchKind {
        /// Every term is in the item itself (name, category, tags).
        Direct => "direct",
        /// Some terms only match where it is (place or container).
        Location => "location",
    }
);

text_enum!(
    /// A place or a container.
    InventoryLocationKind {
        /// A place.
        Place => "place",
        /// A container.
        Container => "container",
    }
);

text_enum!(
    /// Why an imported row was not written.
    InventoryImportSkipReason {
        /// The id belongs to a row in another space.
        Elsewhere => "elsewhere",
        /// Deleted here after the incoming change.
        Deleted => "deleted",
        /// Its parent was skipped or is missing.
        ParentMissing => "parent_missing",
        /// It breaks a rule (after trimming).
        Invalid => "invalid",
        /// The QR token is already linked to another container here.
        TokenInUse => "token_in_use",
        /// The container already has a QR label here.
        ContainerHasLabel => "container_has_label",
    }
);

/// A place (a room, the garage). Today's app calls these spaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryPlace {
    /// Place id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// Its name (the drop zone's is "Drop zone"; apps show their own).
    pub name: String,
    /// SF Symbol name or emoji.
    pub icon: String,
    /// `#RRGGBB`.
    pub color: String,
    /// Normal, or the drop zone.
    pub kind: InventoryPlaceKind,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted (sync tombstones), else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// A place with its counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryPlaceDetail {
    /// Place id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// Its name.
    pub name: String,
    /// SF Symbol name or emoji.
    pub icon: String,
    /// `#RRGGBB`.
    pub color: String,
    /// Normal, or the drop zone.
    pub kind: InventoryPlaceKind,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
    /// Live containers in it.
    pub container_count: i64,
    /// Live items in those containers.
    pub item_count: i64,
}

/// A container (a box, a drawer) in a place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryContainer {
    /// Container id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// The place it is in.
    pub place_id: Uuid,
    /// Its name, if it has one.
    pub name: Option<String>,
    /// What it looks like.
    pub visual_type: InventoryVisualType,
    /// The code on its label: `BOX-7K2P` (`DROP-ZONE` for the drop zone).
    pub short_code: String,
    /// Normal, or the drop zone's.
    pub kind: InventoryContainerKind,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// A container with its place, item count and QR label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryContainerDetail {
    /// Container id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// The place it is in.
    pub place_id: Uuid,
    /// Its name, if it has one.
    pub name: Option<String>,
    /// What it looks like.
    pub visual_type: InventoryVisualType,
    /// The code on its label.
    pub short_code: String,
    /// Normal, or the drop zone's.
    pub kind: InventoryContainerKind,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
    /// Its place.
    pub place: InventoryPlaceRef,
    /// Live items in it.
    pub item_count: i64,
    /// Its QR label, if it has one.
    pub qr: Option<InventoryQrBinding>,
}

/// A thing in a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItem {
    /// Item id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// The container it is in.
    pub container_id: Uuid,
    /// Its name; empty for a quick snap that has no name yet.
    pub name: String,
    /// Its category, if any.
    pub category: Option<String>,
    /// How many are there (0-9999; 0 = filed here, none there right now).
    pub quantity: i32,
    /// Notes, if any.
    pub notes: Option<String>,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// An item with where it is, its tags and its photos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItemDetail {
    /// Item id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// The container it is in.
    pub container_id: Uuid,
    /// Its name; empty for a quick snap that has no name yet.
    pub name: String,
    /// Its category, if any.
    pub category: Option<String>,
    /// How many are there.
    pub quantity: i32,
    /// Notes, if any.
    pub notes: Option<String>,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
    /// The place it is in.
    pub place: InventoryPlaceRef,
    /// The container it is in.
    pub container: InventoryContainerRef,
    /// Its tags, by name.
    pub tags: Vec<InventoryTagRef>,
    /// Its photos, cover first.
    pub photos: Vec<InventoryPhoto>,
}

/// The parts of a place a list row shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryPlaceRef {
    /// Place id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// SF Symbol name or emoji.
    pub icon: String,
    /// `#RRGGBB`.
    pub color: String,
    /// Normal, or the drop zone.
    pub kind: InventoryPlaceKind,
}

/// The parts of a container a list row shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryContainerRef {
    /// Container id.
    pub id: Uuid,
    /// Its name, if any.
    pub name: Option<String>,
    /// The code on its label.
    pub short_code: String,
    /// What it looks like.
    pub visual_type: InventoryVisualType,
    /// Normal, or the drop zone's.
    pub kind: InventoryContainerKind,
}

/// A tag on an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryTagRef {
    /// Tag id.
    pub id: Uuid,
    /// Its name, as typed.
    pub name: String,
}

/// A tag (one set per space).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryTag {
    /// Tag id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// Its name, as typed.
    pub name: String,
    /// Lower case, accents folded: tags with the same one are the same tag.
    pub normalized_name: String,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// That an item has a tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItemTag {
    /// Row id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// The item.
    pub item_id: Uuid,
    /// The tag.
    pub tag_id: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was removed, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version.
    pub version: i32,
}

/// A photo of an item. Download the picture with `GET
/// /api/v1/files/{file_id}/content` (the thumbnail: `thumb_file_id`); cache
/// it by `sha256`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryPhoto {
    /// Photo id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// The item.
    pub item_id: Uuid,
    /// Order on the item; the lowest is the cover (ties: oldest, then id).
    pub position: i32,
    /// The full picture, once its bytes are there.
    pub file_id: Option<Uuid>,
    /// The 320 px thumbnail, if any.
    pub thumb_file_id: Option<Uuid>,
    /// Whether the full picture's bytes are stored (imported photos arrive
    /// without them).
    pub has_content: bool,
    /// `image/jpeg`, `image/png`, `image/webp`, `image/heic` or `image/heif`.
    pub mime: Option<String>,
    /// SHA-256 of the full picture, hex.
    pub sha256: Option<String>,
    /// SHA-256 of the thumbnail, hex.
    pub thumb_sha256: Option<String>,
    /// Width in pixels, if known.
    pub width: Option<i32>,
    /// Height in pixels, if known.
    pub height: Option<i32>,
    /// Size in bytes, if known.
    pub byte_size: Option<i64>,
    /// Who added it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was deleted, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// A printed label's token, linked to a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryQrBinding {
    /// Row id.
    pub id: Uuid,
    /// The Thuis space it belongs to.
    pub space_id: Uuid,
    /// 32 lower-case hex characters.
    pub token: String,
    /// What the label's QR code holds: `inventory://c/<token>`.
    pub payload: String,
    /// The container.
    pub container_id: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// When it was removed, else null.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version.
    pub version: i32,
}

/// A row that moved out of a space: drop the cached row `(entity,
/// entity_id)` when its cached `space_id` is this one and its cached version
/// is at most `entity_version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryDeparture {
    /// Departure id.
    pub id: Uuid,
    /// The space it left.
    pub space_id: Uuid,
    /// What kind of row.
    pub entity: InventoryEntity,
    /// Its id.
    pub entity_id: Uuid,
    /// Its version after the move.
    pub entity_version: i32,
    /// When it moved.
    pub created_at: DateTime<Utc>,
}

/// What deleting a place or container takes with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryDeletionImpact {
    /// Live containers.
    pub containers: i64,
    /// Live items.
    pub items: i64,
    /// Live photos of those items.
    pub photos: i64,
}

/// `POST /places`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryPlaceCreate {
    /// The Thuis space (you need editor there).
    pub space_id: Uuid,
    /// 1-80 characters.
    pub name: String,
    /// SF Symbol name or emoji (default `cube`).
    pub icon: Option<String>,
    /// `#RRGGBB` (default `#5B8DEF`).
    pub color: Option<String>,
}

/// `PATCH /places/{id}`: only the fields present change.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryPlaceUpdate {
    /// 1-80 characters.
    pub name: Option<String>,
    /// SF Symbol name or emoji.
    pub icon: Option<String>,
    /// `#RRGGBB`.
    pub color: Option<String>,
}

/// `POST /places/{id}/move`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryPlaceMove {
    /// The Thuis space to move it to (editor in both).
    pub space_id: Uuid,
}

/// `POST /containers`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryContainerCreate {
    /// The place it goes in.
    pub place_id: Uuid,
    /// A name (optional; empty means none).
    pub name: Option<String>,
    /// What it looks like (default `box`); also picks the short code's prefix.
    pub visual_type: Option<InventoryVisualType>,
}

/// `PATCH /containers/{id}`: only the fields present change.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryContainerUpdate {
    /// A new name (empty clears it).
    pub name: Option<String>,
    /// What it looks like (the short code stays).
    pub visual_type: Option<InventoryVisualType>,
    /// Fields to clear.
    #[serde(default)]
    pub clear: Vec<InventoryContainerField>,
}

/// `POST /containers/{id}/move`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryContainerMove {
    /// The place to move it to (in this or another space).
    pub place_id: Uuid,
}

/// `POST /items`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryItemCreate {
    /// The space, when there is no container: the item goes to that space's
    /// drop zone.
    pub space_id: Option<Uuid>,
    /// The container it goes in.
    pub container_id: Option<Uuid>,
    /// Its name, at most 200 characters. Leave it out for a quick snap that
    /// has no name yet; an empty string is refused.
    pub name: Option<String>,
    /// Category (empty means none).
    pub category: Option<String>,
    /// 0-9999 (default 1).
    pub quantity: Option<i32>,
    /// Notes (empty means none), at most 4000 characters.
    pub notes: Option<String>,
    /// Tag names; each is found by its normalised name in the item's space,
    /// or made. At most 30.
    pub tags: Option<Vec<String>>,
}

/// `PATCH /items/{id}`: only the fields present change.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryItemUpdate {
    /// A new name (an empty string is refused).
    pub name: Option<String>,
    /// A new category (empty clears it).
    pub category: Option<String>,
    /// 0-9999.
    pub quantity: Option<i32>,
    /// New notes (empty clears them).
    pub notes: Option<String>,
    /// The complete new set of tag names.
    pub tags: Option<Vec<String>>,
    /// Fields to clear.
    #[serde(default)]
    pub clear: Vec<InventoryItemField>,
}

/// `POST /items/{id}/move`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryItemMove {
    /// The container to move it to (in this or another space).
    pub container_id: Uuid,
}

/// `PATCH /photos/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryPhotoUpdate {
    /// Any integer; the lowest is the cover.
    pub position: i32,
}

/// `POST /tags`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryTagCreate {
    /// The Thuis space.
    pub space_id: Uuid,
    /// 1-40 characters.
    pub name: String,
}

/// `PATCH /tags/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryTagUpdate {
    /// 1-40 characters.
    pub name: String,
}

/// `POST /qr/resolve`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryQrResolve {
    /// What the camera read.
    pub payload: String,
}

/// `POST /qr/bindings`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InventoryQrBind {
    /// What the camera read.
    pub payload: String,
    /// The container to link the label to.
    pub container_id: Uuid,
}

/// What a scan found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryScan {
    /// Linked, unknown, or not ours.
    pub outcome: InventoryScanOutcome,
    /// The token (null when invalid).
    pub token: Option<String>,
    /// The container it is linked to (when bound).
    pub container: Option<InventoryContainerDetail>,
    /// Other spaces you can see where the same label is linked too.
    pub also_bound_in: Vec<Uuid>,
}

/// How many rows a move took along.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryMoveCounts {
    /// Places.
    pub places: i64,
    /// Containers.
    pub containers: i64,
    /// Items (deleted ones too).
    pub items: i64,
    /// Photos.
    pub photos: i64,
    /// QR labels.
    pub qr_bindings: i64,
}

/// A container whose short code was taken where it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryShortCodeChange {
    /// The container.
    pub container_id: Uuid,
    /// Its code before.
    pub old: String,
    /// Its code now.
    pub new: String,
}

/// What a move did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryMoveResult {
    /// Rows moved.
    pub moved: InventoryMoveCounts,
    /// Containers that got a new short code.
    pub short_codes_changed: Vec<InventoryShortCodeChange>,
}

/// Items, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItemList {
    /// The items.
    pub items: Vec<InventoryItemDetail>,
}

/// Item counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItemCounts {
    /// Live items.
    pub total: i64,
    /// Live items in drop zones.
    pub unsorted: i64,
}

/// An item's photos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryPhotoList {
    /// Cover first.
    pub photos: Vec<InventoryPhoto>,
}

/// A place or container that matches every term.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryLocationHit {
    /// Place or container.
    pub kind: InventoryLocationKind,
    /// Its id.
    pub id: Uuid,
    /// Its Thuis space.
    pub space_id: Uuid,
    /// Its name (a container without a name: its short code).
    pub title: String,
    /// A container's place name.
    pub subtitle: Option<String>,
    /// A container's short code.
    pub short_code: Option<String>,
    /// Live items in it.
    pub item_count: i64,
}

/// An item that matches every term.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventoryItemHit {
    /// Item id.
    pub id: Uuid,
    /// Its Thuis space.
    pub space_id: Uuid,
    /// Its container.
    pub container_id: Uuid,
    /// Its name.
    pub name: String,
    /// Its category.
    pub category: Option<String>,
    /// How many.
    pub quantity: i32,
    /// Direct, or through where it is.
    pub match_kind: InventoryMatchKind,
    /// Its place's name.
    pub place_name: String,
    /// Its container's name.
    pub container_name: Option<String>,
    /// Its container's short code.
    pub container_short_code: String,
    /// Its cover photo.
    pub cover: Option<InventoryPhoto>,
}

/// `GET /search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventorySearchResults {
    /// The terms the query was split into.
    pub terms: Vec<String>,
    /// Places first, then containers; at most 30.
    pub locations: Vec<InventoryLocationHit>,
    /// Direct matches first, then by name; at most 200.
    pub items: Vec<InventoryItemHit>,
    /// A corrected query when nothing matched, else null.
    pub did_you_mean: Option<String>,
}

/// One page of `GET /sync`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InventorySyncPage {
    /// First page only: drop the whole cache before applying.
    pub reset: bool,
    /// First page only: drop every cached row of these spaces.
    pub dropped_space_ids: Vec<Uuid>,
    /// Places.
    pub places: Vec<InventoryPlace>,
    /// Containers.
    pub containers: Vec<InventoryContainer>,
    /// Tags.
    pub tags: Vec<InventoryTag>,
    /// Items.
    pub items: Vec<InventoryItem>,
    /// Item tags.
    pub item_tags: Vec<InventoryItemTag>,
    /// Photos.
    pub photos: Vec<InventoryPhoto>,
    /// QR labels.
    pub qr_bindings: Vec<InventoryQrBinding>,
    /// Rows that left a space.
    pub departures: Vec<InventoryDeparture>,
    /// More pages: pass as `?page=`.
    pub next_page: Option<String>,
    /// Last page only: store it and send it as `?cursor=` next time.
    pub cursor: Option<String>,
}

/// `?scope&space_id` of cross-space lists.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SpaceFilter {
    /// `mine`, `shared` or `all`; absent = your personal space and the shared ones.
    pub scope: Option<SpaceScope>,
    /// Only this space (then `scope` is ignored).
    pub space_id: Option<Uuid>,
}

/// `GET /containers` filters.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ContainerFilter {
    /// Only containers in this place.
    pub place_id: Option<Uuid>,
}

/// `GET /items` filters.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ItemFilter {
    /// Only items in this container.
    pub container_id: Option<Uuid>,
    /// Only items in drop zones.
    pub unsorted: Option<bool>,
}

/// `GET /items/recent`.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RecentQuery {
    /// `mine`, `shared` or `all`; absent = your personal space and the shared ones.
    pub scope: Option<SpaceScope>,
    /// 1-100 (default 40).
    pub limit: Option<u32>,
}

/// `GET /search`.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    /// What was typed, at most 200 characters.
    pub q: String,
    /// `mine`, `shared` or `all`; absent = your personal space and the shared ones.
    pub scope: Option<SpaceScope>,
    /// Only this space.
    pub space_id: Option<Uuid>,
}

/// `GET /sync`.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SyncQuery {
    /// The cursor the last sync ended with; absent: everything.
    pub cursor: Option<String>,
    /// The previous page's `next_page` (other parameters come from it).
    pub page: Option<String>,
    /// Rows per page across all tables, 1-1000 (default 500).
    pub limit: Option<u32>,
    /// `mine`, `shared` or `all`; absent = your personal space and the shared ones.
    pub scope: Option<SpaceScope>,
}
