//! Historical measurements for the account's original inventory items. These
//! records never enter the live placer sample/receipt or permission checks.
use aurora_net::inventory::InvItem;
use crossbeam_channel::{Receiver, bounded};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    fs,
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cost {
    #[serde(alias = "li")]
    resource_cost: f32,
    pub(super) size: [f32; 3],
    measured_at_ms: u64,
}

impl Cost {
    /// Match the nearest-whole LI shown for a selection in the normal Build floater.
    pub(super) fn displayed_li(&self) -> u32 {
        self.resource_cost.round() as u32
    }

    fn reservation(&self) -> Option<u32> {
        super::object_placer::measured(self.resource_cost)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Extent {
    rotation: [f32; 4],
    native_plant: bool,
    min: [f32; 3],
    max: [f32; 3],
    measured_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ObjectInfo {
    source_tag: u64,
    pub(super) authored_size: [f32; 3],
    // Keep the base-size quote when a random resize becomes the latest result.
    original_cost: Option<Cost>,
    pub(super) cost: Option<Cost>,
    bounds: Option<Extent>,
}

// A change of Rust's default hash algorithm can safely invalidate old hints.
// Only the tag goes to disk, including when the grid exposes an asset UUID.
fn source_tag(row: &InvItem) -> u64 {
    let mut hash = DefaultHasher::new();
    (row.asset_id, row.owner, row.creator, row.created_at, row.flags, row.owner_mask).hash(&mut hash);
    hash.finish()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn valid_size(size: [f32; 3]) -> bool {
    size.into_iter().all(|n| n.is_finite() && n > 0. && n <= 65_536.)
}

impl ObjectInfo {
    fn new(row: &InvItem, size: Vec3) -> Self {
        Self {
            source_tag: source_tag(row),
            authored_size: size.to_array(),
            original_cost: None,
            cost: None,
            bounds: None,
        }
    }

    fn valid(self) -> bool {
        valid_size(self.authored_size)
            && (self.bounds.is_some() || self.cost.is_some())
            && self
                .original_cost
                .is_none_or(|c| c.reservation().is_some() && c.size == self.authored_size)
            && self.cost.is_none_or(|c| c.reservation().is_some() && valid_size(c.size))
            && self.bounds.is_none_or(|b| {
                let (min, max) = (Vec3::from(b.min), Vec3::from(b.max));
                Quat::from_array(b.rotation).is_normalized()
                    && min.is_finite()
                    && max.is_finite()
                    && min.abs().max_element().max(max.abs().max_element()) <= 65_536.
                    && max.cmpge(min).all()
            })
    }

    pub(super) fn extent(&self) -> Option<(Vec3, Vec3)> {
        let b = self.bounds?;
        Some((Vec3::from(b.min), Vec3::from(b.max)))
    }

    pub(super) fn pose(&self) -> Option<(Quat, Vec3, Vec3, Vec3, bool)> {
        let b = self.bounds?;
        Some((
            Quat::from_array(b.rotation),
            Vec3::from(self.authored_size),
            Vec3::from(b.min),
            Vec3::from(b.max),
            b.native_plant,
        ))
    }

    pub(super) fn measured_cost(&self, size: Vec3) -> Option<f32> {
        self.cost
            .filter(|c| Vec3::from(c.size) == size)
            .or_else(|| self.original_cost.filter(|c| Vec3::from(c.size) == size))
            .map(|c| c.resource_cost)
    }

    pub(super) fn quote(&self, size: Vec3) -> Option<u32> {
        self.measured_cost(size).and_then(super::object_placer::measured)
    }

    fn latest(self) -> u64 {
        self.cost
            .map_or(0, |c| c.measured_at_ms)
            .max(self.bounds.map_or(0, |b| b.measured_at_ms))
    }

    fn merge(&mut self, other: Self) {
        if self.source_tag != other.source_tag || self.authored_size != other.authored_size {
            if other.latest() >= self.latest() {
                *self = other;
            }
            return;
        }
        if let Some(c) = other.original_cost
            && self.original_cost.is_none_or(|prev| c.measured_at_ms >= prev.measured_at_ms)
        {
            self.original_cost = Some(c);
        }
        if let Some(c) = other.cost
            && self.cost.is_none_or(|prev| c.measured_at_ms >= prev.measured_at_ms)
        {
            self.cost = Some(c);
        }
        if let Some(b) = other.bounds
            && self.bounds.is_none_or(|prev| b.measured_at_ms >= prev.measured_at_ms)
        {
            self.bounds = Some(b);
        }
    }
}

#[derive(Default)]
pub(super) struct ObjectInfoCache {
    account: Uuid,
    folder: Option<PathBuf>,
    initial: Option<Receiver<HashMap<Uuid, ObjectInfo>>>,
    records: HashMap<Uuid, ObjectInfo>,
    pub(super) revision: u64,
}

impl ObjectInfoCache {
    pub(super) fn open(account_dir: &Path, account: Uuid, grid: &str) -> Self {
        let folder = account_dir
            .join("scene_builder_object_info")
            .join(super::local_draft::hash_name(&Sha256::digest(grid.as_bytes())));
        let (tx, rx) = bounded(1);
        let source = folder.clone();
        // One worker for the whole account, including writes queued before an
        // immediate relog. File enumeration and fsync never block the frame.
        crate::saves::change(folder.clone(), move || {
            let mut records = HashMap::new();
            if let Ok(files) = fs::read_dir(&source) {
                for file in files.flatten() {
                    let path = file.path();
                    if path.extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    if let Some(id) = path.file_stem().and_then(|x| x.to_str()).and_then(|x| Uuid::parse_str(x).ok())
                        && let Some(record) = read(&path)
                    {
                        records.insert(id, record);
                    }
                }
            }
            let _ = tx.send(records);
        });
        Self {
            account,
            folder: Some(folder),
            initial: Some(rx),
            ..Default::default()
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some(rx) = &self.initial {
            match rx.try_recv() {
                Ok(records) => {
                    for (id, record) in records {
                        self.records.entry(id).and_modify(|v| v.merge(record)).or_insert(record);
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
                Err(crossbeam_channel::TryRecvError::Empty) => return,
                Err(crossbeam_channel::TryRecvError::Disconnected) => {}
            }
            self.initial = None;
        }
    }

    pub(super) fn get(&self, row: &InvItem) -> Option<&ObjectInfo> {
        let record = self.records.get(&row.id)?;
        (row.owner == self.account && row.asset_type == 6 && record.source_tag == source_tag(row)).then_some(record)
    }

    pub(super) fn cost(&mut self, row: &InvItem, authored: Vec3, size: Vec3, resource_cost: f32) {
        let mut record = ObjectInfo::new(row, authored);
        record.cost = Some(Cost {
            resource_cost,
            size: size.to_array(),
            measured_at_ms: now_ms(),
        });
        if authored == size {
            record.original_cost = record.cost;
        }
        self.record(row, record);
    }

    pub(super) fn bounds(&mut self, row: &InvItem, authored: Vec3, turn: Quat, min: Vec3, max: Vec3, native_plant: bool) {
        let mut record = ObjectInfo::new(row, authored);
        record.bounds = Some(Extent {
            rotation: turn.to_array(),
            native_plant,
            min: min.to_array(),
            max: max.to_array(),
            measured_at_ms: now_ms(),
        });
        self.record(row, record);
    }

    fn record(&mut self, row: &InvItem, record: ObjectInfo) {
        let Some(folder) = self.folder.clone() else { return };
        if row.id.is_nil() || row.owner != self.account || row.asset_type != 6 || !record.valid() {
            return;
        }
        self.records.entry(row.id).and_modify(|v| v.merge(record)).or_insert(record);
        self.revision = self.revision.wrapping_add(1);
        let id = row.id;
        crate::saves::change(folder.clone(), move || {
            if let Err(error) = write(&folder, id, record) {
                log::warn!("Cannot save Scene Builder measurements for {id}: {error}");
            }
        });
    }
}

fn read(path: &Path) -> Option<ObjectInfo> {
    // Each fixed-schema record is only a few hundred bytes.
    if fs::metadata(path).ok()?.len() > 4096 {
        return None;
    }
    let record: ObjectInfo = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    record.valid().then_some(record)
}

fn write(folder: &Path, id: Uuid, record: ObjectInfo) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    // Two viewers can receive complementary measurements for one source.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("write.lock"))?;
    lock.lock()?;
    let path = folder.join(format!("{id}.json"));
    let mut merged = read(&path).unwrap_or(record);
    merged.merge(record);
    crate::atomic_file::write(&path, &serde_json::to_vec(&merged)?)
}

impl super::BuildTool {
    pub(crate) fn load_object_measurements(&mut self, dir: &Path, agent: Uuid, grid: &str) {
        self.object_info = ObjectInfoCache::open(dir, agent, grid);
        self.arrange_restores = super::arrange_restore::Restores::open(agent, grid);
    }

    /// The scene calls this once per visible cold original. Only a currently
    /// eligible source may supply even a measured footprint.
    pub(crate) fn historical_arrange_bounds(&self, world: &crate::world::World, id: Uuid) -> Option<(Vec3, Vec3)> {
        let row = world.inventory.items.get(&id)?;
        let info = self.object_info.get(row)?;
        if world.agent_id != row.owner || world.rlva.has("showinv") || crate::app::inventory_drag::placer_cargo(world, id)?.id != id {
            return None;
        }
        Some(info.extent().unwrap_or_else(|| {
            let half = Vec3::from(info.authored_size) * 0.5;
            (-half, half)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn loaded(cache: &mut ObjectInfoCache) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while cache.initial.is_some() {
            cache.poll();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn arrange_object_measurements_reopen_isolate_and_remain_size_specific() {
        let tmp = std::env::temp_dir().join(format!("scene-builder-{}", Uuid::new_v4()));
        let owner = Uuid::new_v4();
        let item = InvItem {
            id: Uuid::new_v4(),
            asset_type: 6,
            owner,
            ..Default::default()
        };
        let size = Vec3::new(2., 3., 1.);
        let stretched = size * Vec3::new(2., 1., 1.);
        let mut cache = ObjectInfoCache::open(&tmp, owner, "https://grid-one/");
        // New observations may arrive before the asynchronous load.
        cache.cost(&item, size, size, 1.2);
        cache.cost(&item, size, stretched, 7.);
        cache.bounds(&item, size, Quat::IDENTITY, -size, size * 2., false);
        loaded(&mut cache);
        drop(cache);
        let mut next = ObjectInfoCache::open(&tmp, owner, "https://grid-one/");
        loaded(&mut next);
        let entry = *next.get(&item).unwrap();
        assert_eq!(
            entry.original_cost.unwrap().resource_cost,
            1.2,
            "preserve the simulator cost on disk"
        );
        assert_eq!(
            entry.original_cost.unwrap().displayed_li(),
            1,
            "match the ordinary Build LI display"
        );
        assert_eq!(entry.quote(size), Some(2), "reserve conservatively when planning");
        assert_eq!(entry.quote(stretched), Some(7));
        assert_eq!(entry.quote(size * 1.15), None);
        assert_eq!(entry.extent(), Some((-size, size * 2.)));
        let path = next.folder.as_ref().unwrap().join(format!("{}.json", item.id));
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let keys: std::collections::BTreeSet<_> = saved.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["authored_size", "bounds", "cost", "original_cost", "source_tag"]
                .into_iter()
                .collect()
        );
        assert!(saved["cost"]["measured_at_ms"].as_u64().unwrap() > 0);
        assert!(
            next.get(&InvItem {
                asset_id: Uuid::new_v4(),
                ..item.clone()
            })
            .is_none()
        );
        assert!(
            next.get(&InvItem {
                id: Uuid::new_v4(),
                ..item.clone()
            })
            .is_none()
        );
        for (account, grid) in [
            (tmp.join("different-account"), "https://grid-one/"),
            (tmp.clone(), "https://grid_one/"),
        ] {
            let mut other = ObjectInfoCache::open(&account, owner, grid);
            loaded(&mut other);
            assert!(other.get(&item).is_none());
        }
        next.cost(&item, size, size, 0.);
        next.bounds(&item, size, Quat::IDENTITY, Vec3::NAN, size, false);
        assert_eq!(next.get(&item), Some(&entry)); // bad samples leave the last success intact
        fs::write(&path, br#"{"unexpected":"fields"}"#).unwrap();
        let mut repaired = ObjectInfoCache::open(&tmp, owner, "https://grid-one/");
        loaded(&mut repaired);
        assert!(repaired.get(&item).is_none());
        fs::remove_dir_all(tmp).unwrap();
    }
}
