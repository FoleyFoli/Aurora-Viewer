//! Per-account, per-grid and per-region Arrange plans. The journal contains
//! inventory *item* IDs, transforms, estimated costs and receipt metadata.
//! It has no model, material, texture, inventory asset ID or renderer cache.
//! A confirmed click/stamp writes one checksummed record. Replay recovers a
//! short final write; a complete invalid record is never silently discarded.
//! The exclusive OS file lock is released even when the viewer crashes.
use super::arrange_line_geometry::LineMode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
    time::Instant,
};
use uuid::Uuid;

const MAGIC: &[u8] = b"AURORA-ARRANGE-DRAFT\0\x01";
const DIGEST_LEN: usize = 32;
const MAX_RECORD: usize = 16 * 1024 * 1024;
const HISTORY_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum DraftStatus {
    Local,
    /// The durable submission intent precedes the network request. After a
    /// restart the simulator may already have created the copy.
    InFlight,
    Published(Uuid),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DraftEntry {
    pub(crate) id: Uuid,
    pub(crate) item: Uuid,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 4],
    pub(crate) scale: [f32; 3],
    pub(crate) estimated_li: Option<u32>,
    pub(crate) status: DraftStatus,
}

impl DraftEntry {
    #[cfg(test)]
    pub(crate) fn new(item: Uuid, position: [f32; 3], rotation: [f32; 4], scale: [f32; 3], estimated_li: Option<u32>) -> Self {
        Self {
            id: Uuid::new_v4(),
            item,
            position,
            rotation,
            scale,
            estimated_li,
            status: DraftStatus::Local,
        }
    }

    fn valid_local(&self) -> bool {
        let norm = self.rotation.iter().map(|v| v * v).sum::<f32>();
        !self.id.is_nil()
            && !self.item.is_nil()
            && self.status == DraftStatus::Local
            && self.position.iter().all(|v| v.is_finite())
            && (0.995..=1.005).contains(&norm)
            && self.scale.iter().all(|s| s.is_finite() && *s > 0.)
    }
}

/// A placement relative to its path tangent and surface frame. Repeating a
/// line after changing the active pack must preserve its original variants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LineSlot {
    pub item: Uuid,
    pub offset: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub estimated_li: Option<u32>,
}

/// Inventory references and the resident's per-line selection policy. Older
/// lines contain only realized slots; replay keeps those poses intact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LineSource {
    /// Build 22 inline tree selections distinguish a chosen object from its containing pack.
    #[serde(default)]
    pub inline_source: bool,
    pub row: Uuid,
    pub item: Uuid,
    pub random: bool,
    pub include_subpacks: bool,
    pub max_li: Option<u32>,
    pub allow_unmeasured: bool,
    pub seed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedLine {
    pub id: Uuid,
    pub number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LineSource>,
    /// Explicit tree rows whose union supplied the line. A singleton uses the original source recipe.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_rows: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<super::object_placer::LayoutTransform>,
    pub anchors: Vec<[f32; 3]>, // relative to the journal's region
    pub spacing: f32,
    #[serde(default)]
    pub mode: LineMode,
    /// Completed quadratic spans ahead of the final, independently shaped span.
    #[serde(default)]
    pub leading_spans: u8,
    #[serde(default)]
    pub yaw_deg: f32,
    #[serde(default)]
    pub lateral: f32,
    #[serde(default)]
    pub height: f32,
    pub smooth: bool,
    pub follow_path: bool,
    pub follow_slope: bool,
    pub terrain: bool,
    #[serde(default)]
    pub stable_ground: bool,
    pub slots: Vec<LineSlot>,
    pub members: Vec<Uuid>,
}

impl SavedLine {
    pub(in crate::build) fn surface_mode(&self) -> super::placer_surface::SurfaceMode {
        use super::placer_surface::SurfaceMode;
        if self.terrain {
            SurfaceMode::Terrain
        } else if self.stable_ground {
            SurfaceMode::Stable
        } else {
            SurfaceMode::Scene
        }
    }

    fn valid(&self) -> bool {
        !self.id.is_nil()
            && self.number > 0
            && self
                .source
                .is_none_or(|s| !s.row.is_nil() && !s.item.is_nil() && s.max_li != Some(0))
            && self.transform.is_none_or(|transform| transform.valid())
            && self.anchors.len() <= super::arrange_line_geometry::MAX_CONTROLS
            && (self.leading_spans == 0 || self.mode != LineMode::Legacy)
            && self
                .mode
                .valid_count(self.anchors.len().saturating_sub(2 * usize::from(self.leading_spans)))
            && [self.yaw_deg, self.lateral, self.height].into_iter().all(f32::is_finite)
            && self.anchors.iter().flatten().all(|v| v.is_finite())
            && (0.25..=256.).contains(&self.spacing)
            && (1..=128).contains(&self.slots.len())
            && (1..=128).contains(&self.members.len())
            && self.slots.iter().all(|s| {
                !s.item.is_nil()
                    && s.offset.iter().all(|v| v.is_finite())
                    && (0.995..=1.005).contains(&s.rotation.iter().map(|v| v * v).sum::<f32>())
                    && s.scale.iter().all(|v| v.is_finite() && *v > 0.)
            })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DraftSummary {
    pub(crate) local: usize,
    pub(crate) in_flight: usize,
    pub(crate) published: usize,
    /// Known estimated LI for local entries only. Display unknown_li beside it.
    pub(crate) estimated_li: u64,
    pub(crate) unknown_li: usize,
}

#[derive(Debug, Serialize, Deserialize)]
enum Event {
    Add {
        group: Option<Uuid>,
        entries: Vec<DraftEntry>,
    },
    SaveLine {
        line: SavedLine,
        entries: Vec<DraftEntry>,
    },
    DeleteLine(Uuid),
    RemoveSelection(Vec<Uuid>),
    ClearLocal,
    ClearDraft {
        completing: Vec<Uuid>,
    },
    Update(DraftEntry),
    UpdateMany(Vec<DraftEntry>),
    TransformSelection {
        lines: Vec<SavedLine>,
        entries: Vec<DraftEntry>,
    },
    Remove(Uuid),
    EraseBrush {
        group: Uuid,
        ids: Vec<Uuid>,
    },
    RestoreBrush {
        id: Uuid,
        old: Uuid,
        world: Uuid,
        children: Vec<Uuid>,
    },
    Undo,
    Redo,
    DiscardRedo,
    Submit(Uuid),
    SubmitAt {
        id: Uuid,
        contact: [f32; 3],
        floor: Option<f32>,
    },
    Identify {
        id: Uuid,
        world: Uuid,
    },
    Confirm {
        id: Uuid,
        world: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        children: Option<Vec<Uuid>>,
    },
    ResetUnsubmitted(Uuid),
    DiscardUncertain(Uuid),
}

#[derive(Clone)]
struct Change {
    id: Uuid,
    index: usize,
    before: Option<DraftEntry>,
    after: Option<DraftEntry>,
}
struct LineChange {
    id: Uuid,
    before: Option<SavedLine>,
    after: Option<SavedLine>,
}
struct Edit {
    serial: u64,
    when: Instant,
    lines: Vec<LineChange>,
    local_clear: bool,
    group: Option<Uuid>,
    changes: Vec<Change>,
}

#[derive(Default)]
pub(crate) struct DraftBook {
    entries: Vec<DraftEntry>,
    index: HashMap<Uuid, usize>,
    // Only uncertain inventory births can have a distinct initial location.
    birth_contacts: HashMap<Uuid, ([f32; 3], Option<f32>)>,
    // A verified creation may still be waiting for its final pose or land impact.
    identified_roots: HashMap<Uuid, Uuid>,
    // Clear draft lets already-sent jobs finish. If a receipt is abandoned or
    // the viewer restarts, the clear still owns its marker, never a fresh rez.
    cleared_receipts: HashSet<Uuid>,
    // Grouped Add records in existing journals are brush stamps. The optional
    // snapshot records the children of each confirmed simulator root.
    brush: HashMap<Uuid, Option<Vec<Uuid>>>,
    lines: HashMap<Uuid, SavedLine>,
    line_members: HashMap<Uuid, Uuid>,
    next_line: u64,
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    summary: DraftSummary,
    revision: u64,
    pub(in crate::build) last_user_edit: Option<Instant>,
    file: Option<File>,
    write_failed: bool,
}

impl DraftBook {
    pub(crate) fn memory() -> Self {
        Self::default()
    }

    pub(crate) fn exists(account_dir: &Path, grid: &str, account: Uuid, region: u64) -> io::Result<bool> {
        account_dir
            .join("arrange-drafts")
            .join(account.to_string())
            .join(hash_name(&Sha256::digest(grid.as_bytes())))
            .join(format!("{region:016x}.journal"))
            .try_exists()
    }

    /// The raw login grid key is hashed before using it in a path. Include
    /// the owner as well so a mistaken caller-supplied directory cannot
    /// mix identities. Region handles here are scoped to that exact grid.
    pub(crate) fn open(account_dir: &Path, grid: &str, account: Uuid, region: u64) -> io::Result<Self> {
        if account.is_nil() || grid.trim().is_empty() {
            return Err(invalid("missing draft account or grid"));
        }
        let key = Sha256::digest(grid.as_bytes());
        let dir = account_dir.join("arrange-drafts").join(account.to_string()).join(hash_name(&key));
        fs::create_dir_all(&dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(format!("{region:016x}.journal")))?;
        file.try_lock().map_err(io::Error::from)?;
        let mut header = MAGIC.to_vec();
        header.extend_from_slice(&key);
        header.extend_from_slice(account.as_bytes());
        header.extend_from_slice(&region.to_be_bytes());
        let len = file.metadata()?.len();
        let mut actual = vec![0; (header.len() as u64).min(len) as usize];
        file.read_exact(&mut actual)?;
        if !header.starts_with(&actual) {
            return Err(invalid("incompatible or damaged draft journal"));
        }
        if actual.len() < header.len() {
            // Only the initial header was interrupted. No operation can
            // have been committed yet.
            file.write_all(&header[actual.len()..])?;
            file.sync_all()?;
            #[cfg(unix)]
            File::open(&dir)?.sync_all()?;
        }
        let mut book = Self::memory();
        let mut complete = header.len() as u64;
        let mut input = BufReader::new(&mut file);
        while complete < len {
            let remaining = len - complete;
            if remaining < 4 {
                break;
            }
            let mut size = [0; 4];
            input.read_exact(&mut size)?;
            let size = u32::from_le_bytes(size) as usize;
            if size == 0 || size > MAX_RECORD {
                return Err(invalid("invalid draft record size"));
            }
            let record_len = (4 + DIGEST_LEN + size) as u64;
            if remaining < record_len {
                break;
            }
            let mut digest = [0; DIGEST_LEN];
            let mut payload = vec![0; size];
            input.read_exact(&mut digest)?;
            input.read_exact(&mut payload)?;
            if digest != Sha256::digest(&payload)[..] {
                return Err(invalid("draft journal checksum failed"));
            }
            let event = serde_json::from_slice(&payload).map_err(io::Error::other)?;
            book.validate(&event)?;
            book.apply(event);
            complete += record_len;
        }
        drop(input);
        if complete < len {
            file.set_len(complete)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::End(0))?;
        book.file = Some(file);
        book.retire_cleared_receipts(|_| false)?;
        Ok(book)
    }

    /// A short write or failed sync makes the final record ambiguous.
    /// The caller must reopen the journal before enabling world submissions.
    pub(crate) fn write_failed(&self) -> bool {
        self.write_failed
    }
    pub(crate) fn entries(&self) -> &[DraftEntry] {
        &self.entries
    }
    pub(crate) fn entry(&self, id: Uuid) -> Option<&DraftEntry> {
        self.index.get(&id).map(|i| &self.entries[*i])
    }
    pub(crate) fn brush_entries(&self) -> impl Iterator<Item = &DraftEntry> {
        self.brush.keys().filter_map(|&id| self.entry(id))
    }
    pub(crate) fn is_brush(&self, id: Uuid) -> bool {
        self.brush.contains_key(&id)
    }
    /// Before child snapshots were recorded, only the confirmed root itself
    /// can be identified. A legacy receipt therefore permits a single prim.
    pub(crate) fn brush_children(&self, id: Uuid) -> Option<&[Uuid]> {
        self.brush.get(&id).map(|v| v.as_deref().unwrap_or_default())
    }
    pub(crate) fn erase_brush(&mut self, group: Uuid, ids: Vec<Uuid>) -> io::Result<()> {
        self.record(Event::EraseBrush { group, ids })
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn summary(&self) -> DraftSummary {
        self.summary
    }
    pub(crate) fn can_undo(&self) -> bool {
        self.undo.back().is_some_and(|edit| self.available(edit))
    }
    pub(crate) fn can_redo(&self) -> bool {
        self.redo.last().is_some_and(|edit| self.available(edit))
    }
    fn history_edit(&self, redo: bool) -> Option<&Edit> {
        if redo { self.redo.last() } else { self.undo.back() }
    }

    pub(in crate::build) fn history_head(&self, redo: bool) -> Option<(u64, Instant)> {
        self.history_edit(redo).map(|e| (e.serial, e.when))
    }

    pub(in crate::build) fn history_touches(&self, redo: bool, mut blocked: impl FnMut(Uuid) -> bool) -> bool {
        self.history_edit(redo).is_some_and(|e| e.changes.iter().any(|c| blocked(c.id)))
    }

    pub(crate) fn lines(&self) -> impl Iterator<Item = &SavedLine> {
        self.lines.values()
    }
    pub(crate) fn line(&self, id: Uuid) -> Option<&SavedLine> {
        self.lines.get(&id)
    }
    pub(crate) fn line_for_member(&self, id: Uuid) -> Option<&SavedLine> {
        self.line(*self.line_members.get(&id)?)
    }
    pub(crate) fn next_line_number(&self) -> u64 {
        self.next_line.saturating_add(1)
    }
    pub(crate) fn line_editable(&self, line: &SavedLine) -> bool {
        line.members
            .iter()
            .all(|id| self.entry(*id).is_some_and(|e| e.status == DraftStatus::Local))
    }
    pub(crate) fn save_line(&mut self, line: SavedLine, entries: Vec<DraftEntry>) -> io::Result<()> {
        if self.line(line.id) == Some(&line) && entries.len() == line.members.len() && entries.iter().all(|e| self.entry(e.id) == Some(e)) {
            return Ok(());
        }
        self.record(Event::SaveLine { line, entries })
    }
    pub(crate) fn clear_local(&mut self) -> io::Result<()> {
        if self.summary.local == 0 {
            return Ok(());
        }
        self.record(Event::ClearLocal)
    }

    #[cfg(test)]
    pub(crate) fn clear_draft(&mut self, completing: Vec<Uuid>) -> io::Result<()> {
        if self.summary.in_flight == 0 {
            return self.clear_local();
        }
        self.record(Event::ClearDraft { completing })
    }

    pub(crate) fn retire_cleared_receipts(&mut self, still_active: impl Fn(Uuid) -> bool) -> io::Result<()> {
        if self.cleared_receipts.is_empty() {
            return Ok(());
        }
        let mut retired: Vec<_> = self.cleared_receipts.iter().copied().filter(|id| !still_active(*id)).collect();
        retired.sort_unstable();
        for id in retired {
            self.discard_uncertain(id)?;
        }
        Ok(())
    }

    pub(crate) fn delete_line(&mut self, id: Uuid) -> io::Result<()> {
        self.record(Event::DeleteLine(id))
    }
    pub(crate) fn add(&mut self, entries: Vec<DraftEntry>) -> io::Result<()> {
        self.record(Event::Add { group: None, entries })
    }
    pub(crate) fn add_grouped(&mut self, group: Uuid, entries: Vec<DraftEntry>) -> io::Result<()> {
        self.record(Event::Add {
            group: Some(group),
            entries,
        })
    }
    pub(crate) fn update(&mut self, entry: DraftEntry) -> io::Result<()> {
        self.record(Event::Update(entry))
    }
    pub(crate) fn update_many(&mut self, entries: Vec<DraftEntry>) -> io::Result<()> {
        self.record(Event::UpdateMany(entries))
    }
    pub(crate) fn transform_selection(&mut self, lines: Vec<SavedLine>, entries: Vec<DraftEntry>) -> io::Result<()> {
        if lines.is_empty() {
            return self.update_many(entries);
        }
        self.record(Event::TransformSelection { lines, entries })
    }
    pub(crate) fn remove(&mut self, id: Uuid) -> io::Result<()> {
        self.record(Event::Remove(id))
    }

    pub(crate) fn can_remove_selection(&self, ids: &[Uuid]) -> bool {
        let selected: HashSet<_> = ids.iter().copied().collect();
        let touched: HashSet<_> = ids.iter().filter_map(|id| self.line_members.get(id)).collect();
        !selected.is_empty()
            && selected.len() == ids.len()
            && ids
                .iter()
                .all(|id| self.entry(*id).is_some_and(|entry| entry.status == DraftStatus::Local))
            && touched.into_iter().all(|id| {
                self.line(*id)
                    .is_some_and(|line| line.members.iter().all(|id| selected.contains(id)))
            })
    }

    pub(crate) fn remove_selection(&mut self, ids: Vec<Uuid>) -> io::Result<()> {
        self.record(Event::RemoveSelection(ids))
    }
    pub(crate) fn undo(&mut self) -> io::Result<()> {
        self.record(Event::Undo)
    }
    pub(crate) fn redo(&mut self) -> io::Result<()> {
        self.record(Event::Redo)
    }
    pub(in crate::build) fn discard_redo(&mut self) -> io::Result<()> {
        if self.redo.is_empty() {
            return Ok(());
        }
        self.record(Event::DiscardRedo)
    }

    pub(crate) fn begin_publish(&mut self, id: Uuid) -> io::Result<()> {
        self.record(Event::Submit(id))
    }
    pub(crate) fn begin_publish_at(&mut self, id: Uuid, contact: [f32; 3], floor: Option<f32>) -> io::Result<()> {
        if floor.is_none() && self.entry(id).is_some_and(|e| e.position == contact) {
            return self.begin_publish(id);
        }
        self.record(Event::SubmitAt { id, contact, floor })
    }
    pub(crate) fn identify_publish(&mut self, id: Uuid, world: Uuid) -> io::Result<()> {
        self.record(Event::Identify { id, world })
    }

    pub(crate) fn identified_root(&self, id: Uuid) -> Option<Uuid> {
        self.identified_roots.get(&id).copied()
    }

    pub(crate) fn birth_contact(&self, id: Uuid) -> Option<([f32; 3], Option<f32>)> {
        self.birth_contacts.get(&id).copied()
    }
    pub(crate) fn confirm_publish(&mut self, id: Uuid, world: Uuid) -> io::Result<()> {
        self.record(Event::Confirm { id, world, children: None })
    }
    pub(crate) fn confirm_brush_publish(&mut self, id: Uuid, world: Uuid, children: Vec<Uuid>) -> io::Result<()> {
        self.record(Event::Confirm {
            id,
            world,
            children: Some(children),
        })
    }
    pub(crate) fn restore_brush_root(&mut self, old: Uuid, world: Uuid, children: Vec<Uuid>) -> io::Result<()> {
        let id = self.brush_entries().find(|e| e.status == DraftStatus::Published(old)).map(|e| e.id);
        if let Some(id) = id {
            self.record(Event::RestoreBrush { id, old, world, children })?;
        }
        Ok(())
    }
    /// Caller must know the rez was never submitted (or obtain explicit user
    /// acknowledgement after checking the parcel). Never automatic on timeout.
    pub(crate) fn reset_unsubmitted(&mut self, id: Uuid) -> io::Result<()> {
        self.record(Event::ResetUnsubmitted(id))
    }
    /// The resident explicitly disposed of an unresolved marker. This has
    /// no corresponding simulator request.
    pub(crate) fn discard_uncertain(&mut self, id: Uuid) -> io::Result<()> {
        self.record(Event::DiscardUncertain(id))
    }

    fn available(&self, edit: &Edit) -> bool {
        (edit.local_clear
            || edit.lines.iter().all(|l| {
                self.line(l.id).is_none_or(|line| self.line_editable(line))
                    && l.before
                        .iter()
                        .chain(l.after.iter())
                        .flat_map(|line| &line.members)
                        .all(|id| self.entry(*id).is_none_or(|e| e.status == DraftStatus::Local))
            }))
            && edit
                .changes
                .iter()
                .all(|change| self.entry(change.id).is_none_or(|e| e.status == DraftStatus::Local))
    }

    fn record(&mut self, event: Event) -> io::Result<()> {
        self.validate(&event)?;
        if self.write_failed {
            return Err(io::Error::other("reopen draft after journal write failure"));
        }
        if let Some(file) = self.file.as_mut() {
            let payload = serde_json::to_vec(&event).map_err(io::Error::other)?;
            if payload.len() > MAX_RECORD {
                return Err(invalid("draft operation is too large"));
            }
            let mut record = Vec::with_capacity(4 + DIGEST_LEN + payload.len());
            record.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            record.extend_from_slice(&Sha256::digest(&payload));
            record.extend_from_slice(&payload);
            // Never acknowledge a change, or send a rez, before it is
            // durable. After an I/O error only reopen/replay can decide
            // whether this last complete record reached the disk.
            if let Err(err) = file.write_all(&record).and_then(|()| file.sync_data()) {
                self.write_failed = true;
                return Err(err);
            }
        }
        self.apply(event);
        Ok(())
    }

    fn validate(&self, event: &Event) -> io::Result<()> {
        let status = |id| self.entry(id).map(|e| e.status);
        let valid = match event {
            Event::Add { entries, group } => {
                let mut unique = HashSet::with_capacity(entries.len());
                !entries.is_empty()
                    && group.is_none_or(|id| !id.is_nil())
                    && entries
                        .iter()
                        .all(|e| e.valid_local() && self.entry(e.id).is_none() && unique.insert(e.id))
            }
            Event::SaveLine { line, entries } => {
                let old = self.line(line.id);
                let mut unique = HashSet::new();
                line.valid()
                    && old.map_or_else(
                        || line.number == self.next_line_number(),
                        |prev| prev.number == line.number && self.line_editable(prev),
                    )
                    && line.members.iter().copied().eq(entries.iter().map(|e| e.id))
                    && entries.iter().all(|e| {
                        e.valid_local()
                            && unique.insert(e.id)
                            && (self.entry(e.id).is_none() || old.is_some_and(|prev| prev.members.contains(&e.id)))
                    })
            }
            Event::ClearLocal => self.summary.local > 0,
            Event::ClearDraft { completing } => {
                self.summary.in_flight > 0 && completing.iter().all(|id| status(*id) == Some(DraftStatus::InFlight))
            }
            Event::RemoveSelection(ids) => self.can_remove_selection(ids),
            Event::DeleteLine(id) => self.line(*id).is_some_and(|line| self.line_editable(line)),
            Event::UpdateMany(entries) => {
                let mut unique = HashSet::new();
                !entries.is_empty()
                    && entries.iter().all(|e| {
                        e.valid_local()
                            && unique.insert(e.id)
                            && self.line_for_member(e.id).is_none()
                            && self
                                .entry(e.id)
                                .is_some_and(|old| old.status == DraftStatus::Local && old.item == e.item)
                    })
            }
            Event::TransformSelection { lines, entries } => {
                // A formation move never drops a member, replaces its source, or
                // lets a group drag alter only a few objects in a saved line.
                let rows: HashSet<_> = lines.iter().map(|line| line.id).collect();
                let ids: HashSet<_> = entries.iter().map(|e| e.id).collect();
                !rows.is_empty()
                    && rows.len() == lines.len()
                    && ids.len() == entries.len()
                    && lines.iter().all(|line| {
                        line.valid()
                            && self.line(line.id).is_some_and(|old| {
                                old.number == line.number
                                    && old.source == line.source
                                    && old.source_rows == line.source_rows
                                    && old.members == line.members
                                    && self.line_editable(old)
                                    && line.members.iter().all(|id| ids.contains(id))
                            })
                    })
                    && entries.iter().all(|e| {
                        e.valid_local()
                            && self
                                .entry(e.id)
                                .is_some_and(|old| old.status == DraftStatus::Local && old.item == e.item)
                            && self.line_for_member(e.id).is_none_or(|row| rows.contains(&row.id))
                    })
            }
            Event::Update(e) => {
                e.valid_local()
                    && self
                        .entry(e.id)
                        .is_some_and(|old| old.status == DraftStatus::Local && old.item == e.item)
            }
            Event::RestoreBrush { id, old, world, children } => {
                self.is_brush(*id) && status(*id) == Some(DraftStatus::Published(*old)) && old != world && valid_children(*world, children)
            }
            Event::EraseBrush { group, ids } => {
                let mut unique = HashSet::new();
                !group.is_nil()
                    && !ids.is_empty()
                    && ids
                        .iter()
                        .all(|&id| self.is_brush(id) && status(id) == Some(DraftStatus::Local) && unique.insert(id))
            }
            Event::SubmitAt { id, contact, floor } => {
                status(*id) == Some(DraftStatus::Local)
                    && contact.iter().all(|v| v.is_finite())
                    && floor.is_none_or(|z| z.is_finite() && z <= contact[2])
            }
            Event::Remove(id) | Event::Submit(id) => status(*id) == Some(DraftStatus::Local),
            Event::Undo => self.can_undo(),
            Event::Redo => self.can_redo(),
            Event::DiscardRedo => !self.redo.is_empty(),
            Event::Identify { id, world } => {
                !world.is_nil() && status(*id) == Some(DraftStatus::InFlight) && self.identified_root(*id).is_none()
            }
            Event::Confirm { id, world, children } => {
                !world.is_nil()
                    && self.identified_root(*id).is_none_or(|verified| verified == *world)
                    && status(*id) == Some(DraftStatus::InFlight)
                    && children.as_ref().is_none_or(|v| self.is_brush(*id) && valid_children(*world, v))
            }
            Event::ResetUnsubmitted(id) | Event::DiscardUncertain(id) => status(*id) == Some(DraftStatus::InFlight),
        };
        valid
            .then_some(())
            .ok_or_else(|| invalid("invalid draft edit or receipt transition"))
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Add { group, entries } => {
                let mut changes = Vec::with_capacity(entries.len());
                for entry in entries {
                    let id = entry.id;
                    if group.is_some() {
                        self.brush.insert(id, None);
                    } else {
                        self.brush.remove(&id);
                    }
                    let index = self.entries.len();
                    changes.push(Change {
                        id,
                        index,
                        before: None,
                        after: Some(entry.clone()),
                    });
                    self.replace(id, index, Some(entry));
                }
                self.push_edit(group, changes);
            }
            Event::SaveLine { line, entries } => {
                self.change_line(line.id, Some(line), entries);
            }
            Event::ClearDraft { completing } => {
                if self.summary.local > 0 {
                    self.apply(Event::ClearLocal);
                }
                self.cleared_receipts = completing.into_iter().collect();
                let discard: Vec<_> = self
                    .entries
                    .iter()
                    .filter(|e| e.status == DraftStatus::InFlight && !self.cleared_receipts.contains(&e.id))
                    .map(|e| e.id)
                    .collect();
                for id in discard {
                    self.discard_marker(id);
                }
            }
            Event::ClearLocal | Event::RemoveSelection(_) => {
                let selected: Option<HashSet<Uuid>> = match event {
                    Event::RemoveSelection(ids) => Some(ids.into_iter().collect()),
                    _ => None,
                };
                let mut changes = Vec::with_capacity(self.summary.local);
                let mut i = 0;
                self.entries.retain(|e| {
                    let keep = e.status != DraftStatus::Local || selected.as_ref().is_some_and(|ids| !ids.contains(&e.id));
                    if !keep {
                        changes.push(Change {
                            id: e.id,
                            index: i,
                            before: Some(e.clone()),
                            after: None,
                        });
                        self.summary.subtract(e);
                    }
                    i += 1;
                    keep
                });
                self.index.clear();
                self.index.extend(self.entries.iter().enumerate().map(|(i, e)| (e.id, i)));
                let mut lines = Vec::new();
                self.lines.retain(|_, line| {
                    if line.members.iter().all(|id| self.index.contains_key(id)) {
                        return true;
                    }
                    let before = line.clone();
                    line.members.retain(|id| self.index.contains_key(id));
                    let unresolved = line
                        .members
                        .iter()
                        .any(|id| self.entries[self.index[id]].status == DraftStatus::InFlight);
                    lines.push(LineChange {
                        id: line.id,
                        before: Some(before),
                        after: unresolved.then(|| line.clone()),
                    });
                    unresolved
                });
                self.line_members
                    .retain(|member, row| self.lines.get(row).is_some_and(|line| line.members.contains(member)));
                // Undo restores the original drawing order in one transaction.
                changes.reverse();
                self.push_edit(None, changes);
                let edit = self.undo.back_mut().unwrap();
                edit.lines = lines;
                edit.local_clear = selected.is_none();
            }
            Event::DeleteLine(id) => self.change_line(id, None, vec![]),
            Event::RestoreBrush { id, world, children, .. } => {
                self.brush.insert(id, Some(children));
                self.set_status(id, DraftStatus::Published(world));
            }
            Event::EraseBrush { group, ids } => {
                let remove: HashSet<_> = ids.into_iter().collect();
                let mut changes = Vec::with_capacity(remove.len());
                let mut index = 0;
                self.entries.retain(|entry| {
                    let keep = !remove.contains(&entry.id);
                    if !keep {
                        changes.push(Change {
                            id: entry.id,
                            index,
                            before: Some(entry.clone()),
                            after: None,
                        });
                        self.summary.subtract(entry);
                        self.index.remove(&entry.id);
                    }
                    index += 1;
                    keep
                });
                for (i, entry) in self.entries.iter().enumerate() {
                    self.index.insert(entry.id, i);
                }
                // Undo reinserts in ascending order, restoring the original queue.
                changes.reverse();
                self.push_edit(Some(group), changes);
            }
            Event::Remove(id) => {
                let line = self.lines.values().find(|l| l.members.contains(&id)).cloned();
                self.edit_one(id, None);
                if let Some(before) = line {
                    let mut after = before.clone();
                    after.members.retain(|m| *m != id);
                    let after = after
                        .members
                        .iter()
                        .any(|m| self.entry(*m).is_some_and(|e| !matches!(e.status, DraftStatus::Published(_))))
                        .then_some(after);
                    self.attach_line_edit(before.id, Some(before), after);
                }
            }
            Event::UpdateMany(entries) => self.apply_transforms(entries),
            Event::TransformSelection { lines, entries } => {
                self.apply_transforms(entries);
                for line in lines {
                    let old = self.line(line.id).cloned();
                    self.attach_line_edit(line.id, old, Some(line));
                }
            }
            Event::Update(entry) => self.edit_one(entry.id, Some(entry)),
            Event::DiscardRedo => self.redo.clear(),
            Event::Undo => {
                let mut edit = self.undo.pop_back().expect("validated undo");
                edit.when = Instant::now();
                for c in edit.changes.iter().rev() {
                    self.replace(c.id, c.index, c.before.clone());
                }
                for line in &edit.lines {
                    self.replace_line(line.id, line.before.clone());
                }
                self.redo.push(edit);
            }
            Event::Redo => {
                let mut edit = self.redo.pop().expect("validated redo");
                edit.when = Instant::now();
                for c in &edit.changes {
                    self.replace(c.id, c.index, c.after.clone());
                }
                for line in &edit.lines {
                    self.replace_line(line.id, line.after.clone());
                }
                self.undo.push_back(edit);
            }
            Event::Submit(id) => self.set_status(id, DraftStatus::InFlight),
            Event::SubmitAt { id, contact, floor } => {
                self.set_status(id, DraftStatus::InFlight);
                self.birth_contacts.insert(id, (contact, floor));
            }
            Event::Identify { id, world } => {
                self.identified_roots.insert(id, world);
            }
            Event::ResetUnsubmitted(id) if self.cleared_receipts.contains(&id) => self.discard_marker(id),
            Event::ResetUnsubmitted(id) => self.set_status(id, DraftStatus::Local),
            Event::Confirm { id, world, children } => {
                if let Some(recorded) = self.brush.get_mut(&id) {
                    *recorded = children;
                }
                self.set_status(id, DraftStatus::Published(world));
                self.forget(id);
            }
            Event::DiscardUncertain(id) => self.discard_marker(id),
        }
        self.revision += 1;
    }

    fn discard_marker(&mut self, id: Uuid) {
        self.cleared_receipts.remove(&id);
        self.identified_roots.remove(&id);
        self.birth_contacts.remove(&id);
        self.brush.remove(&id);
        self.replace(id, self.index[&id], None);
        self.forget(id);
        // If the same line still has other outstanding members, keep its
        // membership in sync as well as the inverse of the local clear.
        if let Some(mut line) = self.line_for_member(id).cloned() {
            line.members.retain(|member| *member != id);
            self.replace_line(line.id, Some(line));
        }
    }

    fn apply_transforms(&mut self, entries: Vec<DraftEntry>) {
        let mut changes = Vec::with_capacity(entries.len());
        for entry in entries {
            let index = self.index[&entry.id];
            changes.push(Change {
                id: entry.id,
                index,
                before: Some(self.entries[index].clone()),
                after: Some(entry.clone()),
            });
            self.replace(entry.id, index, Some(entry));
        }
        self.push_edit(None, changes);
    }

    fn replace_line(&mut self, id: Uuid, desired: Option<SavedLine>) {
        if let Some(old) = self.lines.remove(&id) {
            for member in old.members {
                self.line_members.remove(&member);
            }
        }
        if let Some(line) = desired {
            self.next_line = self.next_line.max(line.number);
            self.line_members.extend(line.members.iter().map(|member| (*member, id)));
            self.lines.insert(id, line);
        }
    }

    fn attach_line_edit(&mut self, id: Uuid, before: Option<SavedLine>, after: Option<SavedLine>) {
        self.replace_line(id, after.clone());
        self.undo
            .back_mut()
            .expect("line edit")
            .lines
            .push(LineChange { id, before, after });
    }

    fn change_line(&mut self, id: Uuid, after: Option<SavedLine>, entries: Vec<DraftEntry>) {
        let before = self.line(id).cloned();
        let mut changes = Vec::new();
        let keep: HashSet<_> = entries.iter().map(|e| e.id).collect();
        for member in before.iter().flat_map(|line| &line.members).filter(|m| !keep.contains(m)) {
            let index = self.index[member];
            changes.push(Change {
                id: *member,
                index,
                before: Some(self.entries[index].clone()),
                after: None,
            });
            self.replace(*member, index, None);
        }
        for entry in entries {
            let index = self.index.get(&entry.id).copied().unwrap_or(self.entries.len());
            changes.push(Change {
                id: entry.id,
                index,
                before: self.entry(entry.id).cloned(),
                after: Some(entry.clone()),
            });
            self.replace(entry.id, index, Some(entry));
        }
        self.push_edit(None, changes);
        self.attach_line_edit(id, before, after);
    }

    fn forget(&mut self, id: Uuid) {
        if let Some(line) = self.lines.values().find(|l| l.members.contains(&id)) {
            let line_id = line.id;
            let complete = line
                .members
                .iter()
                .all(|member| self.entry(*member).is_none_or(|e| matches!(e.status, DraftStatus::Published(_))));
            // A historical version of this path would recreate its real members.
            for edit in self.undo.iter_mut().chain(self.redo.iter_mut()) {
                edit.lines.retain_mut(|change| {
                    if change.id != line_id {
                        return true;
                    }
                    if edit.local_clear {
                        // A late receipt may resolve the last surviving member
                        // while the other members are still in the Clear undo.
                        // Keep its local inverse and only update the membership.
                        for version in [&mut change.before, &mut change.after] {
                            if let Some(line) = version {
                                if !self.index.contains_key(&id) {
                                    line.members.retain(|m| *m != id);
                                }
                                let needed = line.members.iter().any(|m| {
                                    self.index.get(m).map_or_else(
                                        || edit.changes.iter().any(|c| c.id == *m),
                                        |i| !matches!(self.entries[*i].status, DraftStatus::Published(_)),
                                    )
                                });
                                if !needed {
                                    *version = None;
                                }
                            }
                        }
                        return change.before.is_some() || change.after.is_some();
                    }
                    let members: HashSet<_> = change
                        .before
                        .iter()
                        .chain(change.after.iter())
                        .flat_map(|line| &line.members)
                        .collect();
                    edit.changes.retain(|c| !members.contains(&c.id));
                    false
                });
            }
            if complete {
                self.replace_line(line_id, None);
            }
        }
        // The remainder of a partly finalized stroke is still undoable.
        // Never let a local inverse edit resurrect or remove a real object.
        for edit in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            edit.changes.retain(|c| c.id != id);
        }
        self.undo.retain(|edit| !edit.changes.is_empty());
        self.redo.retain(|edit| !edit.changes.is_empty());
    }

    fn edit_one(&mut self, id: Uuid, after: Option<DraftEntry>) {
        let index = self.index[&id];
        let before = Some(self.entries[index].clone());
        self.replace(id, index, after.clone());
        self.push_edit(None, vec![Change { id, index, before, after }]);
    }

    fn set_status(&mut self, id: Uuid, status: DraftStatus) {
        self.cleared_receipts.remove(&id);
        self.identified_roots.remove(&id);
        self.birth_contacts.remove(&id);
        let index = self.index[&id];
        let mut entry = self.entries[index].clone();
        entry.status = status;
        self.replace(id, index, Some(entry));
    }

    fn push_edit(&mut self, group: Option<Uuid>, changes: Vec<Change>) {
        let when = Instant::now();
        self.last_user_edit = Some(when);
        self.redo.clear();
        if group.is_some()
            && let Some(edit) = self.undo.back_mut()
            && edit.group == group
        {
            edit.when = when;
            edit.changes.extend(changes);
            return;
        }
        if self.undo.len() == HISTORY_LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(Edit {
            serial: self.revision,
            when,
            group,
            changes,
            lines: Vec::new(),
            local_clear: false,
        });
    }

    /// Common fast paths (append, adjust pose, status transition) are O(1).
    /// Removal/restoration preserves insertion order for the publish queue.
    fn replace(&mut self, id: Uuid, desired_index: usize, entry: Option<DraftEntry>) {
        let previous = self.index.get(&id).copied();
        if let Some(index) = previous {
            self.summary.subtract(&self.entries[index]);
        }
        if let Some(new) = entry.as_ref() {
            self.summary.add(new);
        }
        let reindex = match (previous, entry) {
            (Some(index), Some(new)) => {
                self.entries[index] = new;
                return;
            }
            (None, Some(new)) => {
                let index = desired_index.min(self.entries.len());
                self.entries.insert(index, new);
                index
            }
            (Some(index), None) => {
                self.entries.remove(index);
                self.index.remove(&id);
                index
            }
            (None, None) => return,
        };
        for (index, e) in self.entries[reindex..].iter().enumerate() {
            self.index.insert(e.id, index + reindex);
        }
    }
}

impl DraftSummary {
    fn add(&mut self, entry: &DraftEntry) {
        match entry.status {
            DraftStatus::Local => {
                self.local += 1;
                if let Some(li) = entry.estimated_li {
                    self.estimated_li += u64::from(li);
                } else {
                    self.unknown_li += 1;
                }
            }
            DraftStatus::InFlight => self.in_flight += 1,
            DraftStatus::Published(_) => self.published += 1,
        }
    }
    fn subtract(&mut self, entry: &DraftEntry) {
        match entry.status {
            DraftStatus::Local => {
                self.local -= 1;
                if let Some(li) = entry.estimated_li {
                    self.estimated_li -= u64::from(li);
                } else {
                    self.unknown_li -= 1;
                }
            }
            DraftStatus::InFlight => self.in_flight -= 1,
            DraftStatus::Published(_) => self.published -= 1,
        }
    }
}

fn valid_children(root: Uuid, children: &[Uuid]) -> bool {
    !root.is_nil() && children.windows(2).all(|p| p[0] < p[1]) && children.iter().all(|id| !id.is_nil() && *id != root)
}

pub(super) fn hash_name(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("aurora-arrange-draft-test-{}", Uuid::new_v4())))
        }
        fn open(&self) -> DraftBook {
            DraftBook::open(&self.0, "grid", Uuid::from_u128(1), 9876).unwrap()
        }
        fn journal(&self) -> PathBuf {
            self.0
                .join("arrange-drafts")
                .join(Uuid::from_u128(1).to_string())
                .join(hash_name(&Sha256::digest(b"grid")))
                .join("0000000000002694.journal")
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn entry(li: Option<u32>) -> DraftEntry {
        DraftEntry::new(Uuid::from_u128(6), [30., 20., 10.], [0., 0., 0., 1.], [1.; 3], li)
    }

    fn line(number: u64, entries: &[DraftEntry]) -> SavedLine {
        SavedLine {
            transform: None,
            id: Uuid::new_v4(),
            number,
            source: None,
            source_rows: Vec::new(),
            anchors: vec![[1., 2., 3.], [4., 5., 6.]],
            spacing: 1.,
            mode: LineMode::Legacy,
            leading_spans: 0,
            yaw_deg: 0.,
            lateral: 0.,
            height: 0.,
            smooth: true,
            follow_path: true,
            follow_slope: false,
            terrain: true,
            stable_ground: false,
            slots: entries
                .iter()
                .map(|e| LineSlot {
                    item: e.item,
                    offset: [0.; 3],
                    rotation: e.rotation,
                    scale: e.scale,
                    estimated_li: e.estimated_li,
                })
                .collect(),
            members: entries.iter().map(|e| e.id).collect(),
        }
    }

    #[test]
    fn local_draft_delete_selection_reopens_and_restores_the_complete_row_and_bench_in_order() {
        let dir = Directory::new();
        let mut book = dir.open();
        let bench = entry(None);
        let keep = entry(None);
        let hedges = vec![entry(Some(1)), entry(Some(1))];
        let row = line(1, &hedges);
        book.add(vec![bench.clone(), keep.clone()]).unwrap();
        book.save_line(row.clone(), hedges.clone()).unwrap();
        assert!(book.remove_selection(vec![bench.id, hedges[0].id]).is_err());
        let before = book.entries().to_vec();
        book.remove_selection(vec![hedges[1].id, bench.id, hedges[0].id]).unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.entries(), std::slice::from_ref(&keep));
        assert!(book.line(row.id).is_none());
        book.undo().unwrap();
        assert_eq!(book.entries(), before);
        assert_eq!(book.line_for_member(hedges[0].id), Some(&row));
        book.redo().unwrap();
        assert_eq!(book.entries(), std::slice::from_ref(&keep));
    }

    #[test]
    fn local_draft_group_transform_journals_guides_members_and_singletons_together() {
        let dir = Directory::new();
        let mut book = dir.open();
        let hedge = entry(Some(2));
        let next_hedge = entry(Some(1));
        let bench = entry(None);
        let fence = entry(Some(3));
        let row = line(1, &[hedge.clone(), next_hedge.clone()]);
        let other = line(2, std::slice::from_ref(&fence));
        book.save_line(row.clone(), vec![hedge.clone(), next_hedge.clone()]).unwrap();
        book.save_line(other.clone(), vec![fence.clone()]).unwrap();
        book.add(vec![bench.clone()]).unwrap();
        let mut shifted = row.clone();
        shifted.anchors[0][0] += 1.;
        let mut shifted_other = other.clone();
        shifted_other.anchors[0][0] += 1.;
        let lines = vec![shifted.clone(), shifted_other.clone()];
        let mut objects = vec![bench.clone(), hedge.clone(), next_hedge.clone(), fence.clone()];
        for object in &mut objects {
            object.position[0] += 1.;
        }
        let revision = book.revision();
        assert!(book.transform_selection(lines.clone(), objects[..2].to_vec()).is_err());
        assert_eq!(book.revision(), revision);
        book.transform_selection(lines, objects).unwrap();
        assert_eq!(book.revision(), revision + 1);
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.line_for_member(hedge.id), Some(&shifted));
        assert_eq!(book.line_for_member(fence.id), Some(&shifted_other));
        book.undo().unwrap();
        assert_eq!(book.entry(bench.id), Some(&bench));
        assert_eq!(book.entry(next_hedge.id), Some(&next_hedge));
        assert_eq!(book.line_for_member(hedge.id), Some(&row));
        assert_eq!(book.line_for_member(fence.id), Some(&other));
        book.redo().unwrap();
        assert_eq!(book.line_for_member(next_hedge.id), Some(&shifted));
        assert_eq!(book.entry(bench.id).unwrap().position[0], bench.position[0] + 1.);
    }

    #[test]
    fn local_draft_build19_line_and_build20_controls_survive_replay() {
        let old = line(1, &[entry(None)]);
        let mut persisted = serde_json::to_value(&old).unwrap();
        let fields = persisted.as_object_mut().unwrap();
        for key in ["mode", "yaw_deg", "lateral", "height"] {
            fields.remove(key);
        }
        let restored: SavedLine = serde_json::from_value(persisted).unwrap();
        assert_eq!(restored, old);
        let dir = Directory::new();
        let mut book = dir.open();
        let asset = entry(Some(2));
        let mut curved = line(book.next_line_number(), std::slice::from_ref(&asset));
        curved.mode = LineMode::Complex;
        curved.anchors.extend([[5., 7., 3.], [9., 2., 3.]]);
        curved.yaw_deg = 90.;
        curved.lateral = -1.25;
        curved.height = 0.5;
        book.save_line(curved.clone(), vec![asset]).unwrap();
        drop(book);
        assert_eq!(dir.open().line(curved.id), Some(&curved));
        curved.anchors.pop();
        assert!(!curved.valid());
    }

    #[test]
    fn local_draft_saved_lines_replace_undo_reopen_and_edit_independently() {
        let dir = Directory::new();
        let mut b = dir.open();
        let old_direct = entry(None);
        b.add(vec![old_direct.clone()]).unwrap(); // v18 journal record
        let a = vec![entry(Some(2)), entry(Some(5))];
        let first = line(1, &a);
        b.save_line(first.clone(), a.clone()).unwrap();
        let others = vec![entry(None)];
        let second = line(2, &others);
        b.save_line(second.clone(), others.clone()).unwrap();
        let mut changed = first.clone();
        changed.anchors.insert(1, [5., 10., 3.]);
        changed.spacing = 1.5;
        let mut replacement = a.clone();
        replacement[0].position[1] += 4.;
        replacement.push(entry(None));
        changed.members = replacement.iter().map(|e| e.id).collect();
        b.save_line(changed.clone(), replacement.clone()).unwrap();
        let revision = b.revision();
        b.save_line(changed.clone(), replacement.clone()).unwrap();
        assert_eq!(b.revision(), revision, "unchanged Apply must not create undo steps");
        let mut collision = replacement.clone();
        collision[0].id = others[0].id;
        let mut bad = changed.clone();
        bad.members[0] = others[0].id;
        assert!(b.save_line(bad, collision).is_err());
        drop(b);
        let mut b = dir.open();
        assert_eq!(b.line(first.id), Some(&changed));
        assert_eq!(b.line(second.id), Some(&second));
        assert_eq!(b.entry(replacement[0].id), Some(&replacement[0]));
        b.undo().unwrap();
        assert_eq!(b.line(first.id), Some(&first));
        assert_eq!(b.entry(a[0].id), Some(&a[0]));
        assert!(b.entry(replacement[2].id).is_none());
        b.redo().unwrap();
        b.delete_line(first.id).unwrap();
        assert_eq!(b.entries(), &[old_direct, others[0].clone()]);
        b.undo().unwrap();
        assert_eq!(b.line(first.id), Some(&changed));
        assert_eq!(b.line(second.id), Some(&second));
    }

    #[test]
    fn local_draft_saved_lines_only_retire_after_all_members_are_resolved() {
        let dir = Directory::new();
        let mut b = dir.open();
        let entries = vec![entry(None), entry(None), entry(None)];
        let first = line(1, &entries);
        b.save_line(first.clone(), entries.clone()).unwrap();
        let other = entry(Some(3));
        b.add(vec![other.clone()]).unwrap();
        b.begin_publish(entries[0].id).unwrap();
        assert!(!b.line_editable(b.line(first.id).unwrap()));
        assert!(b.delete_line(first.id).is_err());
        b.reset_unsubmitted(entries[0].id).unwrap();
        assert!(b.line_editable(b.line(first.id).unwrap()));
        b.begin_publish(entries[0].id).unwrap();
        let root = Uuid::new_v4();
        b.confirm_publish(entries[0].id, root).unwrap();
        b.begin_publish(entries[1].id).unwrap();
        drop(b);
        let mut b = dir.open();
        assert_eq!(b.line(first.id), Some(&first));
        assert!(!b.line_editable(b.line(first.id).unwrap()));
        b.undo().unwrap(); // independent direct placement only
        assert!(b.entry(other.id).is_none());
        assert!(!b.can_undo());
        assert!(b.begin_publish(entries[1].id).is_err()); // lost ack is never retried
        b.discard_uncertain(entries[1].id).unwrap(); // explicit "Found in world"
        assert!(b.line(first.id).is_some());
        b.begin_publish(entries[2].id).unwrap();
        b.confirm_publish(entries[2].id, Uuid::new_v4()).unwrap();
        assert!(b.line(first.id).is_none());
        drop(b);
        let b = dir.open();
        assert!(b.line(first.id).is_none());
        assert_eq!(b.summary().published, 2);
        assert_eq!(b.entry(entries[0].id).unwrap().status, DraftStatus::Published(root));
    }

    #[test]
    fn local_draft_clear_all_reopens_without_work_or_an_ambiguous_replay() {
        let dir = Directory::new();
        let mut book = dir.open();
        let entries: Vec<_> = (0..4).map(|_| entry(Some(1))).collect();
        let row = line(1, &entries);
        book.save_line(row.clone(), entries.clone()).unwrap();
        let [local, orphan, late, abandoned] = std::array::from_fn(|i| entries[i].id);
        for id in [orphan, late, abandoned] {
            book.begin_publish(id).unwrap();
        }
        book.clear_draft(vec![late, abandoned]).unwrap();
        assert_eq!((book.summary().local, book.summary().in_flight), (0, 2));
        let world_root = Uuid::new_v4();
        book.confirm_publish(late, world_root).unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.summary().in_flight, 0);
        assert!(book.entry(orphan).is_none() && book.entry(abandoned).is_none());
        book.undo().unwrap();
        assert_eq!(book.entry(local).unwrap().status, DraftStatus::Local);
        assert_eq!(book.entry(late).unwrap().status, DraftStatus::Published(world_root));
        assert!(book.line(row.id).unwrap().members.iter().all(|id| book.entry(*id).is_some()));
        book.redo().unwrap();
        assert_eq!((book.summary().local, book.summary().published), (0, 1));
    }

    #[test]
    fn local_draft_clear_preserves_partial_receipts_and_undo_restores_local_members_after_reopen() {
        let dir = Directory::new();
        let mut b = dir.open();
        let e = vec![entry(Some(3)), entry(None), entry(Some(2)), entry(None)];
        let first = line(1, &e);
        b.save_line(first.clone(), e.clone()).unwrap();
        let extra = entry(None);
        let second = line(2, std::slice::from_ref(&extra));
        b.save_line(second.clone(), vec![extra.clone()]).unwrap();
        let root = Uuid::new_v4();
        b.begin_publish(e[0].id).unwrap();
        b.confirm_publish(e[0].id, root).unwrap();
        b.begin_publish(e[1].id).unwrap();
        b.clear_local().unwrap();
        assert_eq!(b.line(first.id).unwrap().members, vec![e[0].id, e[1].id]);
        assert!(b.line(second.id).is_none());
        drop(b);
        let mut b = dir.open();
        assert_eq!(b.summary().in_flight, 1);
        assert_eq!(b.summary().local, 0);
        b.confirm_publish(e[1].id, Uuid::new_v4()).unwrap();
        assert!(b.line(first.id).is_none());
        b.undo().unwrap();
        assert_eq!(b.line(first.id), Some(&first));
        assert_eq!(b.line(second.id), Some(&second));
        assert_eq!(
            b.entries().iter().map(|e| e.id).collect::<Vec<_>>(),
            e.iter().chain([&extra]).map(|e| e.id).collect::<Vec<_>>()
        );
        assert_eq!((b.summary().published, b.summary().local), (2, 3));
        b.redo().unwrap();
        assert_eq!(b.entry(e[0].id).unwrap().status, DraftStatus::Published(root));
        assert!(b.line(first.id).is_none() && b.line(second.id).is_none());
    }

    #[test]
    fn local_draft_saved_lines_individual_removal_undo_restores_membership() {
        let mut b = DraftBook::memory();
        let e = vec![entry(None), entry(None)];
        let line = line(1, &e);
        b.save_line(line.clone(), e.clone()).unwrap();
        b.remove(e[0].id).unwrap();
        assert_eq!(b.line(line.id).unwrap().members, vec![e[1].id]);
        b.remove(e[1].id).unwrap();
        assert!(b.line(line.id).is_none());
        b.undo().unwrap();
        b.undo().unwrap();
        assert_eq!(b.line(line.id), Some(&line));
        assert_eq!(b.entries(), e);
    }

    #[test]
    fn local_draft_grouped_strokes_redo_and_transforms_survive_reopen() {
        let dir = Directory::new();
        let mut book = dir.open();
        let a = entry(Some(7));
        let b = entry(None);
        let group = Uuid::new_v4();
        book.add_grouped(group, vec![a.clone()]).unwrap();
        book.add_grouped(group, vec![b.clone()]).unwrap();
        let mut moved = a.clone();
        moved.position[0] += 5.;
        book.update(moved.clone()).unwrap();
        book.remove(a.id).unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.entries(), std::slice::from_ref(&b));
        book.undo().unwrap();
        assert_eq!(book.entries(), &[moved.clone(), b.clone()]);
        book.undo().unwrap();
        assert_eq!(book.entries(), &[a.clone(), b.clone()]);
        book.undo().unwrap();
        assert_eq!(book.entries().len(), 0);
        drop(book);
        let mut book = dir.open();
        book.redo().unwrap();
        assert_eq!(
            book.summary(),
            DraftSummary {
                local: 2,
                estimated_li: 7,
                unknown_li: 1,
                ..Default::default()
            }
        );
        assert_eq!(book.entries(), &[a, b.clone()]);
        book.redo().unwrap();
        assert_eq!(book.entries(), &[moved, b.clone()]);
        book.redo().unwrap();
        assert_eq!(book.entries(), &[b]);
    }

    #[test]
    fn local_draft_brush_erase_replays_grouped_undo_and_confirmed_members() {
        let dir = Directory::new();
        let mut book = dir.open();
        let a = entry(None);
        let b = entry(Some(2));
        let direct = entry(None);
        let group = Uuid::new_v4();
        book.add_grouped(group, vec![a.clone()]).unwrap();
        book.add(vec![direct.clone()]).unwrap();
        book.add_grouped(group, vec![b.clone()]).unwrap();
        let erase = Uuid::new_v4();
        assert!(book.erase_brush(erase, vec![direct.id]).is_err());
        assert!(book.erase_brush(erase, vec![a.id, a.id]).is_err());
        book.erase_brush(erase, vec![a.id]).unwrap();
        book.erase_brush(erase, vec![b.id]).unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.entries(), std::slice::from_ref(&direct));
        book.undo().unwrap();
        assert_eq!(book.entries(), [a.clone(), direct, b.clone()]);
        book.redo().unwrap();
        book.undo().unwrap();
        book.begin_publish(b.id).unwrap();
        assert!(book.erase_brush(erase, vec![b.id]).is_err());
        let root = Uuid::new_v4();
        let child = Uuid::new_v4();
        book.confirm_brush_publish(b.id, root, vec![child]).unwrap();
        assert!(book.erase_brush(erase, vec![b.id]).is_err());
        let new = Uuid::new_v4();
        let new_child = Uuid::new_v4();
        book.restore_brush_root(root, new, vec![new_child]).unwrap();
        drop(book);
        let book = dir.open();
        assert_eq!(book.brush_entries().count(), 2);
        assert_eq!(book.brush_children(b.id), Some([new_child].as_slice()));
        assert_eq!(book.entry(b.id).unwrap().status, DraftStatus::Published(new));
    }

    #[test]
    fn local_draft_isolates_account_region_and_grid_even_for_similar_login_urls() {
        let dir = Directory::new();
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert!(!DraftBook::exists(&dir.0, "https://grid.example/a", a, 1).unwrap());
        assert!(!dir.0.exists());
        let mut one = DraftBook::open(&dir.0, "https://grid.example/a", a, 1).unwrap();
        assert!(DraftBook::exists(&dir.0, "https://grid.example/a", a, 1).unwrap());
        assert!(!DraftBook::exists(&dir.0, "https://grid.example/a", a, 2).unwrap());
        one.add(vec![entry(Some(3))]).unwrap();
        for (grid, account, region) in [
            ("https://grid.example/a", a, 2),
            ("https://grid.example/a", b, 1),
            ("https://grid/example.a", a, 1),
        ] {
            assert!(DraftBook::open(&dir.0, grid, account, region).unwrap().entries().is_empty());
        }
        assert!(DraftBook::open(&dir.0, "https://grid.example/a", a, 1).is_err());
        drop(one);
        assert_eq!(DraftBook::open(&dir.0, "https://grid.example/a", a, 1).unwrap().entries().len(), 1);
    }

    #[test]
    fn local_draft_in_flight_is_never_eligible_for_duplicate_on_resume() {
        let dir = Directory::new();
        let (a, b) = (entry(Some(3)), entry(Some(7)));
        let mut book = dir.open();
        book.add(vec![a.clone(), b.clone()]).unwrap();
        book.begin_publish(a.id).unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.entry(a.id).unwrap().status, DraftStatus::InFlight);
        assert!(book.begin_publish(a.id).is_err());
        assert!(book.undo().is_err());
        assert!(book.remove(a.id).is_err());
        let actual = Uuid::new_v4();
        book.confirm_publish(a.id, actual).unwrap();
        assert!(book.begin_publish(a.id).is_err());
        book.undo().unwrap(); // only unpublished part of the line
        assert_eq!(book.entries().len(), 1);
        assert_eq!(book.entries()[0].status, DraftStatus::Published(actual));
        book.redo().unwrap();
        assert_eq!(
            book.summary(),
            DraftSummary {
                local: 1,
                published: 1,
                estimated_li: 7,
                ..Default::default()
            }
        );
        book.begin_publish(b.id).unwrap();
        book.discard_uncertain(b.id).unwrap();
        assert!(!book.can_undo());
        drop(book);
        let book = dir.open();
        assert_eq!(
            book.summary(),
            DraftSummary {
                published: 1,
                ..Default::default()
            }
        );
    }

    #[test]
    fn local_draft_identified_world_uuid_survives_clear_and_restart_until_resolved() {
        let dir = Directory::new();
        let mut book = dir.open();
        let e = entry(None);
        let id = e.id;
        let root = Uuid::new_v4();
        book.add(vec![e, entry(None)]).unwrap();
        assert!(book.identify_publish(id, root).is_err());
        book.begin_publish(id).unwrap();
        book.identify_publish(id, root).unwrap();
        assert!(book.identify_publish(id, Uuid::new_v4()).is_err());
        book.clear_local().unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.identified_root(id), Some(root));
        assert!(book.begin_publish(id).is_err());
        assert!(book.confirm_publish(id, Uuid::new_v4()).is_err());
        book.confirm_publish(id, root).unwrap();
        assert_eq!(book.identified_root(id), None);
        assert_eq!(book.entry(id).unwrap().status, DraftStatus::Published(root));
    }

    #[test]
    fn local_draft_explicit_unsubmitted_reset_is_safe_to_reopen() {
        let dir = Directory::new();
        let a = entry(None);
        let mut book = dir.open();
        book.add(vec![a.clone()]).unwrap();
        assert!(book.reset_unsubmitted(a.id).is_err());
        book.begin_publish(a.id).unwrap();
        book.reset_unsubmitted(a.id).unwrap();
        drop(book);
        let book = dir.open();
        assert_eq!(book.entry(a.id).unwrap(), &a);
        assert!(book.can_undo());
    }

    #[test]
    fn local_draft_short_tail_recovers_only_last_incomplete_edit() {
        let dir = Directory::new();
        let first = entry(None);
        let second = entry(Some(8));
        let mut book = dir.open();
        book.add(vec![first.clone()]).unwrap();
        book.add(vec![second]).unwrap();
        drop(book);
        let path = dir.journal();
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        let len = f.metadata().unwrap().len();
        f.set_len(len - 12).unwrap();
        drop(f);
        let mut book = dir.open();
        assert_eq!(book.entries(), std::slice::from_ref(&first));
        book.begin_publish(first.id).unwrap();
        drop(book);
        assert_eq!(dir.open().entry(first.id).unwrap().status, DraftStatus::InFlight);
    }

    #[test]
    fn local_draft_recovery_retains_the_first_rez_site_after_restart() {
        let dir = Directory::new();
        let mut book = dir.open();
        let entry = entry(None);
        let id = entry.id;
        let contact = [30., 20., 1.];
        book.add(vec![entry]).unwrap();
        book.begin_publish_at(id, contact, Some(0.)).unwrap();
        drop(book);
        let mut book = dir.open();
        assert_eq!(book.entry(id).unwrap().status, DraftStatus::InFlight);
        assert_eq!(book.birth_contact(id), Some((contact, Some(0.))));
        assert!(book.begin_publish_at(id, contact, Some(0.)).is_err());
        book.reset_unsubmitted(id).unwrap();
        assert_eq!(book.birth_contact(id), None);
        book.begin_publish(id).unwrap(); // Build 24 submission format
        drop(book);
        assert_eq!(dir.open().birth_contact(id), None);
    }

    #[test]
    fn local_draft_complete_corruption_preserves_original_journal() {
        let dir = Directory::new();
        let mut book = dir.open();
        book.add(vec![entry(None)]).unwrap();
        drop(book);
        let path = dir.journal();
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert!(DraftBook::open(&dir.0, "grid", Uuid::from_u128(1), 9876).is_err());
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn local_draft_invalid_batch_changes_nothing_and_contains_only_layout_metadata() {
        let dir = Directory::new();
        let mut book = dir.open();
        let a = entry(None);
        let mut bad = entry(Some(8));
        bad.rotation = [0.; 4];
        assert!(book.add(vec![a.clone(), bad]).is_err());
        assert!(book.add(vec![a.clone(), a.clone()]).is_err());
        assert!(book.entries().is_empty());
        book.add(vec![a.clone()]).unwrap();
        let mut different = a.clone();
        different.item = Uuid::new_v4();
        assert!(book.update(different).is_err());
        assert_eq!(book.revision(), 1);
        let encoded = serde_json::to_value(&a).unwrap();
        let keys: std::collections::BTreeSet<_> = encoded.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["id", "item", "position", "rotation", "scale", "estimated_li", "status"]
                .into_iter()
                .collect()
        );
    }

    #[test]
    fn local_draft_failed_durable_write_prevents_live_submission_and_preserves_last_layout() {
        let dir = Directory::new();
        let a = entry(None);
        let mut b = dir.open();
        b.add(vec![a.clone()]).unwrap();
        // Simulate losing permission to write the project after opening it.
        // Replacing the handle only in this isolated test leaves the on-disk
        // valid journal precisely as a failed write would.
        b.file = Some(File::open(dir.journal()).unwrap());
        assert!(b.begin_publish(a.id).is_err());
        assert_eq!(b.entry(a.id).unwrap().status, DraftStatus::Local);
        assert!(b.add(vec![entry(Some(3))]).is_err());
        assert_eq!(b.revision(), 1);
        drop(b);
        let reopened = dir.open();
        assert_eq!(reopened.entries(), &[a]);
    }

    #[test]
    fn local_draft_large_layout_keeps_older_objects_after_bounded_history() {
        let dir = Directory::new();
        let mut b = dir.open();
        let strokes = HISTORY_LIMIT + 1;
        for _ in 0..strokes {
            b.add((0..32).map(|_| entry(Some(3))).collect()).unwrap();
        }
        drop(b);
        let mut book = dir.open();
        assert_eq!(book.summary().local, 32 * strokes);
        for _ in 0..HISTORY_LIMIT {
            book.undo().unwrap();
        }
        assert!(!book.can_undo());
        assert_eq!(book.summary().local, 32);
        assert_eq!(book.summary().estimated_li, 96);
        drop(book);
        let mut book = dir.open();
        while book.can_redo() {
            book.redo().unwrap();
        }
        assert_eq!(book.entries().len(), 32 * strokes);
    }
}
