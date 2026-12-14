//! `import::apply`: the one code path of all three imports. Per row: ids
//! kept, the later `updated_at` wins, never overwrite a newer change here,
//! a re-run changes nothing. One transaction (the caller's).
//!
//! Times and a clock that runs ahead: a phone's time up to five minutes
//! after the server's now ([`CLOCK_SKEW`]) is believed and stored as it is,
//! on insert and on update alike, so the stored row is never earlier than
//! the bundle row that wrote it and a re-run finds nothing later. Edits
//! here keep it so: on inventory tables `updated_at` never goes back
//! (`inventory.touch_versioned`, migration 3002), and a deleted row counts
//! as changed at its later `updated_at`/`deleted_at`. A time further ahead
//! is not believed: a new row is stored with now + five minutes, and an
//! existing row is never overwritten or brought back by it.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use thuis_kernel::access::Decision;
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Result};
use uuid::Uuid;

use super::bundle::{
    FORMAT, InventoryImportBundle, InventoryImportDropZone, InventoryImportEntity,
    InventoryImportKind, InventoryImportReport, InventoryImportSkip, InventoryImportSkipReason,
    InventoryImportTally,
};
use crate::model::{InventoryShortCodeChange, InventoryVisualType};
use crate::support;
use crate::{cascade, codes, dropzone, items, tags, text};

/// Most rows one import may carry.
pub const MAX_ROWS: usize = 20_000;
/// Skipped rows listed in the report.
pub const MAX_SKIPS_LISTED: usize = 500;
/// Today's drop-zone ids.
pub const DROP_ZONE_PLACE: &str = "drop-zone-space";
/// Today's drop-zone container id.
pub const DROP_ZONE_CONTAINER: &str = "drop-zone";

/// Where an import came from (the event's `import`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `POST /imports` from the app.
    App,
    /// The household server's SQLite.
    Household,
    /// A phone backup from R2.
    PhoneBackup,
}

impl Source {
    /// The event's value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Household => "household",
            Self::PhoneBackup => "phone_backup",
        }
    }
}

/// How the import acts.
#[derive(Debug, Clone, Copy)]
pub struct Options<'a> {
    /// Where it came from.
    pub source: Source,
    /// The write check that allowed it.
    pub decision: &'a Decision,
    /// `created_by` of new rows (admin and system only; else the person).
    pub created_by: Option<Uuid>,
}

/// A stored row with the same id.
enum Existing {
    None,
    Elsewhere,
    Live {
        updated_at: DateTime<Utc>,
    },
    /// Deleted; `changed_at` is the later of `deleted_at` and `updated_at`
    /// (a deletion is never older than what was stored before it).
    Deleted {
        changed_at: DateTime<Utc>,
    },
}

impl Existing {
    fn of(row: Option<(Uuid, DateTime<Utc>, Option<DateTime<Utc>>)>, space: Uuid) -> Self {
        match row {
            None => Self::None,
            Some((s, _, _)) if s != space => Self::Elsewhere,
            Some((_, updated_at, Some(deleted_at))) => Self::Deleted {
                changed_at: deleted_at.max(updated_at),
            },
            Some((_, updated_at, None)) => Self::Live { updated_at },
        }
    }
}

/// What to do with a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    Insert,
    Update,
    Restore,
    Unchanged,
    Skip(InventoryImportSkipReason),
}

/// How far ahead of the server's clock a row's time may be and still be
/// believed (and stored as it is).
const CLOCK_SKEW: Duration = Duration::minutes(5);

/// Compares the incoming time with what is stored. Every write stores at
/// least [`Run::at`] of its incoming time (inserts that time, updates and
/// restores the later of it and now), so the same row again is never later.
fn plan(existing: &Existing, incoming: DateTime<Utc>, now: DateTime<Utc>) -> Plan {
    let from_the_future = incoming > now + CLOCK_SKEW;
    match existing {
        Existing::None => Plan::Insert,
        Existing::Elsewhere => Plan::Skip(InventoryImportSkipReason::Elsewhere),
        Existing::Live { .. } if from_the_future => Plan::Unchanged,
        Existing::Deleted { .. } if from_the_future => {
            Plan::Skip(InventoryImportSkipReason::Deleted)
        }
        Existing::Live { updated_at } if incoming > *updated_at => Plan::Update,
        Existing::Live { .. } => Plan::Unchanged,
        Existing::Deleted { changed_at } if incoming > *changed_at => Plan::Restore,
        Existing::Deleted { .. } => Plan::Skip(InventoryImportSkipReason::Deleted),
    }
}

struct Run {
    space: Uuid,
    /// The transaction's time: row times more than [`CLOCK_SKEW`] later
    /// are capped.
    now: DateTime<Utc>,
    created_by: Option<Uuid>,
    report: InventoryImportReport,
    skipped_total: usize,
}

impl Run {
    /// A row's time as stored: as given, but never more than
    /// [`CLOCK_SKEW`] after now. Updates and restores store it too (the
    /// trigger keeps the later of it and now).
    fn at(&self, time: DateTime<Utc>) -> DateTime<Utc> {
        time.min(self.now + CLOCK_SKEW)
    }

    fn skip(
        &mut self,
        entity: InventoryImportEntity,
        id: &str,
        reason: InventoryImportSkipReason,
        detail: Option<String>,
    ) {
        self.skipped_total += 1;
        if self.report.skipped.len() < MAX_SKIPS_LISTED {
            self.report.skipped.push(InventoryImportSkip {
                entity,
                id: id.to_owned(),
                reason,
                detail,
            });
        }
    }
}

fn tally(t: &mut InventoryImportTally, plan: Plan) {
    match plan {
        Plan::Insert => t.created += 1,
        Plan::Update => t.updated += 1,
        Plan::Restore => t.restored += 1,
        Plan::Unchanged => t.unchanged += 1,
        Plan::Skip(_) => t.skipped += 1,
    }
}

fn parse_id(raw: &str) -> Option<Uuid> {
    Uuid::parse_str(raw.trim()).ok()
}

fn valid_color(raw: &str) -> String {
    let c = raw.trim();
    if c.len() == 7 && c.starts_with('#') && c.bytes().skip(1).all(|b| b.is_ascii_hexdigit()) {
        c.to_owned()
    } else {
        "#5B8DEF".to_owned()
    }
}

fn visual_type(raw: &str) -> InventoryVisualType {
    InventoryVisualType::from_text(raw.trim()).unwrap_or(InventoryVisualType::Other)
}

/// Applies `bundle` to its space inside `tx`. The caller checked write
/// access (`opts.decision`) and commits, or rolls back for a dry run.
#[allow(clippy::too_many_lines)]
pub async fn apply(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    opts: Options<'_>,
) -> Result<InventoryImportReport> {
    if bundle.format != FORMAT {
        return Err(Error::invalid(format!(
            "format {} is not known; this server reads format {FORMAT}",
            bundle.format
        )));
    }
    if bundle.rows() > MAX_ROWS {
        return Err(Error::invalid(format!(
            "an import carries at most {MAX_ROWS} rows; this one has {}",
            bundle.rows()
        )));
    }
    let space = bundle.space_id;
    let now = sqlx::query_scalar!(r#"SELECT now() AS "now!""#)
        .fetch_one(&mut **tx)
        .await?;
    let space_live = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM core.spaces WHERE id = $1 AND deleted_at IS NULL) AS "live!""#,
        space
    )
    .fetch_one(&mut **tx)
    .await?;
    if !space_live {
        return Err(Error::not_found("space"));
    }
    sqlx::query("SET CONSTRAINTS ALL DEFERRED")
        .execute(&mut **tx)
        .await?;
    let mut run = Run {
        space,
        now,
        created_by: opts.created_by,
        report: InventoryImportReport {
            space_id: space,
            ..InventoryImportReport::default()
        },
        skipped_total: 0,
    };

    let needs_drop_zone = bundle
        .places
        .iter()
        .any(|p| p.kind == InventoryImportKind::System || p.id == DROP_ZONE_PLACE)
        || bundle
            .containers
            .iter()
            .any(|c| c.kind == InventoryImportKind::System || c.id == DROP_ZONE_CONTAINER)
        || bundle
            .items
            .iter()
            .any(|i| i.container_id == DROP_ZONE_CONTAINER);
    let zone = if needs_drop_zone {
        let z = dropzone::ensure(tx, space, opts.created_by).await?;
        run.report.drop_zone = Some(InventoryImportDropZone {
            place_id: z.place_id,
            container_id: z.container_id,
        });
        Some(z)
    } else {
        None
    };

    let places = import_places(tx, bundle, &mut run, zone.map(|z| z.place_id)).await?;
    let containers =
        import_containers(tx, bundle, &mut run, &places, zone.map(|z| z.container_id)).await?;
    let tag_map = import_tags(tx, bundle, &mut run).await?;
    let (item_map, written_items) =
        import_items(tx, bundle, &mut run, &containers, &tag_map).await?;
    import_item_tags(tx, bundle, &mut run, &item_map, &written_items, &tag_map).await?;
    let written: Vec<Uuid> = written_items.iter().copied().collect();
    tags::refresh_item_docs(tx, &written).await?;
    import_qr(
        tx,
        bundle,
        &mut run,
        &containers,
        zone.map(|z| z.container_id),
    )
    .await?;
    import_photos(tx, bundle, &mut run, &item_map).await?;

    let counts = run.report.counts;
    let (created, updated) = counts.written();
    support::audit(
        tx,
        "inventory.imported",
        ("core.space", space),
        space,
        json!({
            "import": opts.source.as_str(),
            "counts": counts,
            "skipped": run.skipped_total,
            "short_codes_changed": run.report.short_codes_changed.len(),
        }),
        opts.decision,
    )
    .await?;
    thuis_kernel::events::emit(
        tx,
        &thuis_kernel::events::NewEvent::new("inventory.import.completed")
            .in_space(space)
            .payload(json!({
                "import": opts.source.as_str(),
                "created": created,
                "updated": updated,
            })),
    )
    .await?;
    Ok(run.report)
}

async fn import_places(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
    zone_place: Option<Uuid>,
) -> Result<HashMap<String, Uuid>> {
    let mut map = HashMap::new();
    for p in &bundle.places {
        if p.kind == InventoryImportKind::System || p.id == DROP_ZONE_PLACE {
            if let Some(zone) = zone_place {
                map.insert(p.id.clone(), zone);
                run.report.counts.places.unchanged += 1;
            }
            continue;
        }
        let Some(id) = parse_id(&p.id) else {
            run.report.counts.places.skipped += 1;
            run.skip(
                InventoryImportEntity::Place,
                &p.id,
                InventoryImportSkipReason::Invalid,
                Some("the id is not a UUID".into()),
            );
            continue;
        };
        let name = text::cut(&p.name, 80);
        if name.is_empty() {
            run.report.counts.places.skipped += 1;
            run.skip(
                InventoryImportEntity::Place,
                &p.id,
                InventoryImportSkipReason::Invalid,
                Some("the name is empty".into()),
            );
            continue;
        }
        let icon = Some(text::cut(&p.icon, 64))
            .filter(|i| !i.is_empty())
            .unwrap_or_else(|| "cube".to_owned());
        let color = valid_color(&p.color);
        let doc = text::place_doc(&name);
        let row = sqlx::query!(
            "SELECT space_id, updated_at, deleted_at, kind FROM inventory.places WHERE id = $1",
            id
        )
        .fetch_optional(&mut **tx)
        .await?;
        if row
            .as_ref()
            .is_some_and(|r| r.space_id == run.space && r.kind == "drop_zone")
        {
            map.insert(p.id.clone(), id);
            run.report.counts.places.unchanged += 1;
            continue;
        }
        let existing = Existing::of(
            row.map(|r| (r.space_id, r.updated_at, r.deleted_at)),
            run.space,
        );
        let mut plan = plan(&existing, p.updated_at, run.now);
        match plan {
            Plan::Insert => {
                let made = sqlx::query_scalar!(
                    "INSERT INTO inventory.places \
                            (id, space_id, name, icon, color, search_doc, created_by, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, coalesce($7, core.current_user_id()), $8, $9) \
                     ON CONFLICT (id) DO NOTHING RETURNING id",
                    id, run.space, name, icon, color, doc, run.created_by, run.at(p.created_at), run.at(p.updated_at),
                )
                .fetch_optional(&mut **tx)
                .await?;
                if made.is_none() {
                    plan = Plan::Skip(InventoryImportSkipReason::Elsewhere);
                }
            }
            Plan::Update | Plan::Restore => {
                sqlx::query!(
                    "UPDATE inventory.places \
                        SET name = $2, icon = $3, color = $4, search_doc = $5, deleted_at = NULL, \
                            updated_at = $6 \
                      WHERE id = $1",
                    id,
                    name,
                    icon,
                    color,
                    doc,
                    run.at(p.updated_at),
                )
                .execute(&mut **tx)
                .await?;
            }
            Plan::Unchanged | Plan::Skip(_) => {}
        }
        tally(&mut run.report.counts.places, plan);
        match plan {
            Plan::Skip(reason) => run.skip(InventoryImportEntity::Place, &p.id, reason, None),
            _ => {
                map.insert(p.id.clone(), id);
            }
        }
    }
    Ok(map)
}

/// Containers: bundle id → (id here, live here).
async fn import_containers(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
    places: &HashMap<String, Uuid>,
    zone_container: Option<Uuid>,
) -> Result<HashMap<String, Uuid>> {
    let mut map = HashMap::new();
    for c in &bundle.containers {
        if c.kind == InventoryImportKind::System || c.id == DROP_ZONE_CONTAINER {
            if let Some(zone) = zone_container {
                map.insert(c.id.clone(), zone);
                run.report.counts.containers.unchanged += 1;
            }
            continue;
        }
        let Some(id) = parse_id(&c.id) else {
            run.report.counts.containers.skipped += 1;
            run.skip(
                InventoryImportEntity::Container,
                &c.id,
                InventoryImportSkipReason::Invalid,
                Some("the id is not a UUID".into()),
            );
            continue;
        };
        let place = match places.get(&c.place_id) {
            Some(p) if Some(*p) != run.report.drop_zone.map(|z| z.place_id) => *p,
            _ => {
                run.report.counts.containers.skipped += 1;
                run.skip(
                    InventoryImportEntity::Container,
                    &c.id,
                    InventoryImportSkipReason::ParentMissing,
                    Some(format!("place {}", c.place_id)),
                );
                continue;
            }
        };
        let name = text::cut_optional(c.name.as_deref(), 80);
        let vt = visual_type(&c.visual_type);
        let row = sqlx::query!(
            "SELECT space_id, updated_at, deleted_at, short_code FROM inventory.containers WHERE id = $1",
            id
        )
        .fetch_optional(&mut **tx)
        .await?;
        let stored_code = row.as_ref().map(|r| r.short_code.clone());
        let existing = Existing::of(
            row.map(|r| (r.space_id, r.updated_at, r.deleted_at)),
            run.space,
        );
        let mut plan = plan(&existing, c.updated_at, run.now);
        match plan {
            Plan::Insert => {
                let wanted = c.short_code.trim().to_uppercase();
                let wanted = if codes::is_valid_short_code(&wanted) {
                    wanted
                } else {
                    codes::new_short_code(vt)?
                };
                let code = cascade::free_short_code(tx, run.space, &wanted, vt).await?;
                let doc = text::container_doc(name.as_deref(), &code);
                let made = sqlx::query_scalar!(
                    "INSERT INTO inventory.containers \
                            (id, space_id, place_id, name, visual_type, short_code, search_doc, \
                             created_by, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8, core.current_user_id()), $9, $10) \
                     ON CONFLICT (id) DO NOTHING RETURNING id",
                    id, run.space, place, name, vt.as_str(), code, doc, run.created_by,
                    run.at(c.created_at), run.at(c.updated_at),
                )
                .fetch_optional(&mut **tx)
                .await?;
                if made.is_none() {
                    plan = Plan::Skip(InventoryImportSkipReason::Elsewhere);
                } else if code != c.short_code {
                    run.report
                        .short_codes_changed
                        .push(InventoryShortCodeChange {
                            container_id: id,
                            old: c.short_code.clone(),
                            new: code,
                        });
                }
            }
            Plan::Update | Plan::Restore => {
                // The code stays as stored (it may have been changed by an
                // earlier import); a restored one may need a new one.
                let stored = stored_code.unwrap_or_else(|| c.short_code.clone());
                let code = if plan == Plan::Restore {
                    cascade::free_short_code(tx, run.space, &stored, vt).await?
                } else {
                    stored.clone()
                };
                if code != stored {
                    run.report
                        .short_codes_changed
                        .push(InventoryShortCodeChange {
                            container_id: id,
                            old: stored,
                            new: code.clone(),
                        });
                }
                let doc = text::container_doc(name.as_deref(), &code);
                sqlx::query!(
                    "UPDATE inventory.containers \
                        SET place_id = $2, name = $3, visual_type = $4, short_code = $5, \
                            search_doc = $6, deleted_at = NULL, updated_at = $7 \
                      WHERE id = $1",
                    id,
                    place,
                    name,
                    vt.as_str(),
                    code,
                    doc,
                    run.at(c.updated_at),
                )
                .execute(&mut **tx)
                .await?;
            }
            Plan::Unchanged | Plan::Skip(_) => {}
        }
        tally(&mut run.report.counts.containers, plan);
        match plan {
            Plan::Skip(reason) => run.skip(InventoryImportEntity::Container, &c.id, reason, None),
            _ => {
                map.insert(c.id.clone(), id);
            }
        }
    }
    Ok(map)
}

/// A tag here: id and display name.
#[derive(Debug, Clone)]
struct TagHere {
    id: Uuid,
    name: String,
}

async fn import_tags(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
) -> Result<HashMap<String, TagHere>> {
    let mut map: HashMap<String, TagHere> = HashMap::new();
    for t in &bundle.tags {
        let name = text::cut(&t.name, tags::NAME_MAX);
        let normalized: String = text::normalise(&name)
            .chars()
            .take(tags::NAME_MAX)
            .collect();
        let normalized = normalized.trim().to_owned();
        if name.is_empty() || normalized.is_empty() {
            run.report.counts.tags.skipped += 1;
            run.skip(
                InventoryImportEntity::Tag,
                &t.id,
                InventoryImportSkipReason::Invalid,
                Some("the name is empty".into()),
            );
            continue;
        }
        // A live tag of the same name here is the same tag.
        let same = sqlx::query!(
            "SELECT id, name FROM inventory.tags \
              WHERE space_id = $1 AND normalized_name = $2 AND deleted_at IS NULL",
            run.space,
            normalized
        )
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(found) = same {
            run.report.counts.tags.unchanged += 1;
            map.insert(
                t.id.clone(),
                TagHere {
                    id: found.id,
                    name: found.name,
                },
            );
            continue;
        }
        let parsed = parse_id(&t.id);
        let row = match parsed {
            Some(id) => sqlx::query!(
                "SELECT space_id, updated_at, deleted_at FROM inventory.tags WHERE id = $1",
                id
            )
            .fetch_optional(&mut **tx)
            .await?
            .map(|r| (r.space_id, r.updated_at, r.deleted_at)),
            None => None,
        };
        let existing = Existing::of(row, run.space);
        let mut plan = plan(&existing, t.created_at, run.now);
        // Tags are found by name, not referenced from outside: an id that is
        // taken elsewhere (or not a UUID) just gets a new one.
        let mut id = match (parsed, &existing) {
            (Some(id), Existing::None) => Some(id),
            (_, Existing::Elsewhere) | (None, _) => {
                plan = Plan::Insert;
                None
            }
            (Some(id), _) => Some(id),
        };
        match plan {
            Plan::Insert => {
                let made = sqlx::query_scalar!(
                    "INSERT INTO inventory.tags \
                            (id, space_id, name, normalized_name, created_by, created_at, updated_at) \
                     VALUES (coalesce($1, uuidv7()), $2, $3, $4, coalesce($5, core.current_user_id()), $6, $6) \
                     ON CONFLICT (id) DO NOTHING RETURNING id",
                    id, run.space, name, normalized, run.created_by, run.at(t.created_at),
                )
                .fetch_optional(&mut **tx)
                .await?;
                id = match made {
                    Some(made) => Some(made),
                    // Taken in a space we cannot see: a new id.
                    None => Some(
                        sqlx::query_scalar!(
                            "INSERT INTO inventory.tags \
                                    (space_id, name, normalized_name, created_by, created_at, updated_at) \
                             VALUES ($1, $2, $3, coalesce($4, core.current_user_id()), $5, $5) \
                             RETURNING id",
                            run.space, name, normalized, run.created_by, run.at(t.created_at),
                        )
                        .fetch_one(&mut **tx)
                        .await?,
                    ),
                };
            }
            Plan::Update | Plan::Restore => {
                sqlx::query!(
                    "UPDATE inventory.tags \
                        SET name = $2, normalized_name = $3, deleted_at = NULL, updated_at = $4 \
                      WHERE id = $1",
                    id,
                    name,
                    normalized,
                    run.at(t.created_at),
                )
                .execute(&mut **tx)
                .await?;
            }
            Plan::Unchanged | Plan::Skip(_) => {}
        }
        tally(&mut run.report.counts.tags, plan);
        match (plan, id) {
            (Plan::Skip(reason), _) => run.skip(InventoryImportEntity::Tag, &t.id, reason, None),
            (_, Some(id)) => {
                map.insert(t.id.clone(), TagHere { id, name });
            }
            (_, None) => {}
        }
    }
    Ok(map)
}

/// Items: bundle id → id here; plus the ids written (created, updated,
/// restored), whose tags follow the bundle.
async fn import_items(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
    containers: &HashMap<String, Uuid>,
    tag_map: &HashMap<String, TagHere>,
) -> Result<(HashMap<String, Uuid>, HashSet<Uuid>)> {
    let mut tag_names: HashMap<&str, Vec<&str>> = HashMap::new();
    for link in &bundle.item_tags {
        if let Some(tag) = tag_map.get(&link.tag_id) {
            tag_names
                .entry(link.item_id.as_str())
                .or_default()
                .push(tag.name.as_str());
        }
    }
    let mut map = HashMap::new();
    let mut written = HashSet::new();
    for i in &bundle.items {
        let Some(id) = parse_id(&i.id) else {
            run.report.counts.items.skipped += 1;
            run.skip(
                InventoryImportEntity::Item,
                &i.id,
                InventoryImportSkipReason::Invalid,
                Some("the id is not a UUID".into()),
            );
            continue;
        };
        let Some(container) = containers.get(&i.container_id).copied() else {
            run.report.counts.items.skipped += 1;
            run.skip(
                InventoryImportEntity::Item,
                &i.id,
                InventoryImportSkipReason::ParentMissing,
                Some(format!("container {}", i.container_id)),
            );
            continue;
        };
        let name = text::cut(&i.name, items::NAME_MAX);
        let category = text::cut_optional(i.category.as_deref(), items::CATEGORY_MAX);
        let notes = text::cut_optional(i.notes.as_deref(), items::NOTES_MAX);
        let quantity = items::clamp_quantity(i.quantity);
        let doc = text::item_doc(
            &name,
            category.as_deref(),
            tag_names.get(i.id.as_str()).into_iter().flatten().copied(),
        );
        let row = sqlx::query!(
            "SELECT space_id, updated_at, deleted_at FROM inventory.items WHERE id = $1",
            id
        )
        .fetch_optional(&mut **tx)
        .await?;
        let existing = Existing::of(
            row.map(|r| (r.space_id, r.updated_at, r.deleted_at)),
            run.space,
        );
        let mut plan = plan(&existing, i.updated_at, run.now);
        match plan {
            Plan::Insert => {
                let made = sqlx::query_scalar!(
                    "INSERT INTO inventory.items \
                            (id, space_id, container_id, name, category, quantity, notes, search_doc, \
                             created_by, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, coalesce($9, core.current_user_id()), $10, $11) \
                     ON CONFLICT (id) DO NOTHING RETURNING id",
                    id, run.space, container, name, category, quantity, notes, doc,
                    run.created_by, run.at(i.created_at), run.at(i.updated_at),
                )
                .fetch_optional(&mut **tx)
                .await?;
                if made.is_none() {
                    plan = Plan::Skip(InventoryImportSkipReason::Elsewhere);
                }
            }
            Plan::Update | Plan::Restore => {
                sqlx::query!(
                    "UPDATE inventory.items \
                        SET container_id = $2, name = $3, category = $4, quantity = $5, notes = $6, \
                            search_doc = $7, deleted_at = NULL, updated_at = $8 \
                      WHERE id = $1",
                    id, container, name, category, quantity, notes, doc, run.at(i.updated_at),
                )
                .execute(&mut **tx)
                .await?;
            }
            Plan::Unchanged | Plan::Skip(_) => {}
        }
        tally(&mut run.report.counts.items, plan);
        match plan {
            Plan::Skip(reason) => run.skip(InventoryImportEntity::Item, &i.id, reason, None),
            Plan::Unchanged => {
                map.insert(i.id.clone(), id);
            }
            Plan::Insert | Plan::Update | Plan::Restore => {
                map.insert(i.id.clone(), id);
                written.insert(id);
            }
        }
    }
    Ok((map, written))
}

async fn import_item_tags(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
    item_map: &HashMap<String, Uuid>,
    written: &HashSet<Uuid>,
    tag_map: &HashMap<String, TagHere>,
) -> Result<()> {
    let mut wanted: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for link in &bundle.item_tags {
        let key = format!("{}/{}", link.item_id, link.tag_id);
        let (Some(item), Some(tag)) = (item_map.get(&link.item_id), tag_map.get(&link.tag_id))
        else {
            run.report.counts.item_tags.skipped += 1;
            run.skip(
                InventoryImportEntity::ItemTag,
                &key,
                InventoryImportSkipReason::ParentMissing,
                None,
            );
            continue;
        };
        if !written.contains(item) {
            run.report.counts.item_tags.unchanged += 1;
            continue;
        }
        let set = wanted.entry(*item).or_default();
        if !set.contains(&tag.id) {
            set.push(tag.id);
        }
    }
    for item in written {
        let tag_ids = wanted.remove(item).unwrap_or_default();
        let tag_ids: Vec<Uuid> = tag_ids.into_iter().take(tags::MAX_PER_ITEM).collect();
        let before = sqlx::query!(
            "SELECT tag_id, deleted_at FROM inventory.item_tags WHERE space_id = $1 AND item_id = $2",
            run.space,
            item
        )
        .fetch_all(&mut **tx)
        .await?;
        for tag in &tag_ids {
            match before.iter().find(|b| b.tag_id == *tag) {
                None => run.report.counts.item_tags.created += 1,
                Some(b) if b.deleted_at.is_some() => run.report.counts.item_tags.restored += 1,
                Some(_) => run.report.counts.item_tags.unchanged += 1,
            }
        }
        tags::link(tx, run.space, *item, &tag_ids).await?;
    }
    Ok(())
}

async fn import_qr(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
    containers: &HashMap<String, Uuid>,
    zone_container: Option<Uuid>,
) -> Result<()> {
    for q in &bundle.qr_bindings {
        let Some(id) = parse_id(&q.id) else {
            run.report.counts.qr_bindings.skipped += 1;
            run.skip(
                InventoryImportEntity::QrBinding,
                &q.id,
                InventoryImportSkipReason::Invalid,
                Some("the id is not a UUID".into()),
            );
            continue;
        };
        let token = q.token.trim().to_ascii_lowercase();
        if !codes::is_token(&token) {
            run.report.counts.qr_bindings.skipped += 1;
            run.skip(
                InventoryImportEntity::QrBinding,
                &q.id,
                InventoryImportSkipReason::Invalid,
                Some("the token is not 32 hex characters".into()),
            );
            continue;
        }
        let container = match containers.get(&q.container_id).copied() {
            Some(c) if Some(c) != zone_container => c,
            Some(_) => {
                run.report.counts.qr_bindings.skipped += 1;
                run.skip(
                    InventoryImportEntity::QrBinding,
                    &q.id,
                    InventoryImportSkipReason::Invalid,
                    Some("the drop zone has no QR label".into()),
                );
                continue;
            }
            None => {
                run.report.counts.qr_bindings.skipped += 1;
                run.skip(
                    InventoryImportEntity::QrBinding,
                    &q.id,
                    InventoryImportSkipReason::ParentMissing,
                    Some(format!("container {}", q.container_id)),
                );
                continue;
            }
        };
        let row = sqlx::query!(
            "SELECT space_id, updated_at, deleted_at, token, container_id \
               FROM inventory.qr_bindings WHERE id = $1",
            id
        )
        .fetch_optional(&mut **tx)
        .await?;
        let same = row
            .as_ref()
            .is_some_and(|r| r.token == token && r.container_id == container);
        let existing = Existing::of(
            row.map(|r| (r.space_id, r.updated_at, r.deleted_at)),
            run.space,
        );
        let mut plan = plan(&existing, q.updated_at, run.now);
        if plan == Plan::Update && same {
            plan = Plan::Unchanged;
        }
        if matches!(plan, Plan::Insert | Plan::Update | Plan::Restore) {
            // Others live here: the same token on another container, or this
            // container with another token.
            let clash = sqlx::query!(
                "SELECT token, container_id FROM inventory.qr_bindings \
                  WHERE space_id = $1 AND deleted_at IS NULL AND id <> $2 \
                    AND (token = $3 OR container_id = $4)",
                run.space,
                id,
                token,
                container
            )
            .fetch_all(&mut **tx)
            .await?;
            if clash
                .iter()
                .any(|c| c.token == token && c.container_id == container)
            {
                plan = Plan::Unchanged;
            } else if clash.iter().any(|c| c.token == token) {
                plan = Plan::Skip(InventoryImportSkipReason::TokenInUse);
            } else if !clash.is_empty() {
                plan = Plan::Skip(InventoryImportSkipReason::ContainerHasLabel);
            }
        }
        match plan {
            Plan::Insert => {
                let made = sqlx::query_scalar!(
                    "INSERT INTO inventory.qr_bindings \
                            (id, space_id, token, container_id, created_by, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, coalesce($5, core.current_user_id()), $6, $7) \
                     ON CONFLICT (id) DO NOTHING RETURNING id",
                    id, run.space, token, container, run.created_by, run.at(q.created_at), run.at(q.updated_at),
                )
                .fetch_optional(&mut **tx)
                .await?;
                if made.is_none() {
                    plan = Plan::Skip(InventoryImportSkipReason::Elsewhere);
                }
            }
            Plan::Update | Plan::Restore => {
                sqlx::query!(
                    "UPDATE inventory.qr_bindings \
                        SET token = $2, container_id = $3, deleted_at = NULL, updated_at = $4 \
                      WHERE id = $1",
                    id,
                    token,
                    container,
                    run.at(q.updated_at),
                )
                .execute(&mut **tx)
                .await?;
            }
            Plan::Unchanged | Plan::Skip(_) => {}
        }
        tally(&mut run.report.counts.qr_bindings, plan);
        if let Plan::Skip(reason) = plan {
            run.skip(InventoryImportEntity::QrBinding, &q.id, reason, None);
        }
    }
    Ok(())
}

fn positive(n: Option<i64>) -> Option<i32> {
    n.filter(|v| *v > 0).and_then(|v| i32::try_from(v).ok())
}

async fn import_photos(
    tx: &mut ScopedTx,
    bundle: &InventoryImportBundle,
    run: &mut Run,
    item_map: &HashMap<String, Uuid>,
) -> Result<()> {
    // Positions by creation order per item, as today's cover rule.
    let mut order: Vec<&super::bundle::InventoryImportPhoto> = bundle.photos.iter().collect();
    order.sort_by(|a, b| {
        (a.item_id.as_str(), a.created_at, a.id.as_str()).cmp(&(
            b.item_id.as_str(),
            b.created_at,
            b.id.as_str(),
        ))
    });
    let mut position: HashMap<&str, i32> = HashMap::new();
    for p in order {
        let pos = {
            let n = position.entry(p.item_id.as_str()).or_insert(0);
            let current = *n;
            *n += 1;
            current
        };
        let Some(id) = parse_id(&p.id) else {
            run.report.counts.photos.skipped += 1;
            run.skip(
                InventoryImportEntity::Photo,
                &p.id,
                InventoryImportSkipReason::Invalid,
                Some("the id is not a UUID".into()),
            );
            continue;
        };
        let Some(item) = item_map.get(&p.item_id).copied() else {
            run.report.counts.photos.skipped += 1;
            run.skip(
                InventoryImportEntity::Photo,
                &p.id,
                InventoryImportSkipReason::ParentMissing,
                Some(format!("item {}", p.item_id)),
            );
            continue;
        };
        let row = sqlx::query!(
            "SELECT space_id, updated_at, deleted_at, file_id FROM inventory.item_photos WHERE id = $1",
            id
        )
        .fetch_optional(&mut **tx)
        .await?;
        let has_file = row.as_ref().is_some_and(|r| r.file_id.is_some());
        let existing = Existing::of(
            row.map(|r| (r.space_id, r.updated_at, r.deleted_at)),
            run.space,
        );
        let mut plan = plan(&existing, p.created_at, run.now);
        if plan == Plan::Update {
            // Photos do not change; only their bytes arrive later.
            plan = Plan::Unchanged;
        }
        match plan {
            Plan::Insert | Plan::Restore => {
                let live = sqlx::query_scalar!(
                    r#"SELECT count(*) AS "n!" FROM inventory.item_photos
                        WHERE space_id = $1 AND item_id = $2 AND deleted_at IS NULL"#,
                    run.space,
                    item
                )
                .fetch_one(&mut **tx)
                .await?;
                if live >= crate::photos::MAX_PER_ITEM {
                    plan = Plan::Skip(InventoryImportSkipReason::Invalid);
                }
            }
            _ => {}
        }
        match plan {
            Plan::Insert => {
                let made = sqlx::query_scalar!(
                    "INSERT INTO inventory.item_photos \
                            (id, space_id, item_id, position, width, height, byte_size, \
                             created_by, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8, core.current_user_id()), $9, $9) \
                     ON CONFLICT (id) DO NOTHING RETURNING id",
                    id, run.space, item, pos, positive(p.width), positive(p.height),
                    p.byte_size.filter(|b| *b >= 0), run.created_by, run.at(p.created_at),
                )
                .fetch_optional(&mut **tx)
                .await?;
                if made.is_none() {
                    plan = Plan::Skip(InventoryImportSkipReason::Elsewhere);
                }
            }
            Plan::Restore => {
                sqlx::query!(
                    "UPDATE inventory.item_photos SET deleted_at = NULL, item_id = $2, updated_at = $3 \
                      WHERE id = $1",
                    id,
                    item,
                    run.at(p.created_at),
                )
                .execute(&mut **tx)
                .await?;
            }
            Plan::Update | Plan::Unchanged | Plan::Skip(_) => {}
        }
        tally(&mut run.report.counts.photos, plan);
        match plan {
            Plan::Skip(reason) => {
                let detail = (reason == InventoryImportSkipReason::Invalid)
                    .then(|| format!("an item has at most {} photos", crate::photos::MAX_PER_ITEM));
                run.skip(InventoryImportEntity::Photo, &p.id, reason, detail);
            }
            Plan::Insert => run.report.photos_awaiting_content.push(id),
            Plan::Restore | Plan::Unchanged | Plan::Update => {
                if !has_file {
                    run.report.photos_awaiting_content.push(id);
                }
            }
        }
    }
    Ok(())
}
