//! A private, evictable index from an eligible inventory original to its
//! draw recipe. Mesh and texture payloads stay in their usual asset caches.
use crate::scene::arrange_preview::recipe::PreviewRecipe;
use aurora_net::inventory::InvItem;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

const FORMAT: &[u8; 5] = b"ASBR\x01";
const MAX_RECORD_BYTES: u64 = 8 << 20;
const MAX_QUEUED: usize = 64;

// An odd generation means the ordinary Clear Cache worker is purging the
// store. Only background workers take IO; requesting I/O never waits on it.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static IO: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
static WORKER: OnceLock<Option<Sender<Job>>> = OnceLock::new();

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn cache_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(crate::settings::asset_cache_dir)
}

pub(super) fn during_clear<R>(root: &Path, clear: impl FnOnce() -> R) -> R {
    if root != cache_root() {
        return clear();
    }
    let _io = IO.lock();
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let result = clear();
    GENERATION.fetch_add(1, Ordering::Release);
    result
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct PreviewKey {
    fingerprint: [u8; 32],
    generation: u64,
}

impl PreviewKey {
    /// The caller resolves links and checks ordinary placer eligibility. A
    /// hidden asset UUID requires the current, confirmed containing-folder
    /// revision (the same check that admits Aurora's saved inventory rows).
    pub(crate) fn new(account: Uuid, grid: &str, original: &InvItem, folder_version: Option<i32>) -> Option<Self> {
        let generation = generation();
        if !generation.is_multiple_of(2)
            || account.is_nil()
            || grid.trim().is_empty()
            || original.id.is_nil()
            || original.asset_type != 6
            || !crate::build::contents_drop::copyable(original, account)
        {
            return None;
        }

        let mut hash = Sha256::new();
        hash.update(FORMAT);
        hash.update((grid.len() as u64).to_le_bytes());
        hash.update(grid.as_bytes());
        hash.update(account.as_bytes());
        hash.update(original.id.as_bytes());
        hash.update(original.asset_id.as_bytes());
        if original.asset_id.is_nil() {
            let version = folder_version.filter(|v| *v >= 0 && !original.parent.is_nil())?;
            hash.update(original.parent.as_bytes());
            hash.update(version.to_le_bytes());
        }
        for id in [original.owner, original.creator, original.group_id, original.last_owner] {
            hash.update(id.as_bytes());
        }
        hash.update(original.created_at.to_le_bytes());
        hash.update([u8::from(original.group_owned)]);
        for field in [
            original.flags,
            original.base_mask,
            original.owner_mask,
            original.group_mask,
            original.everyone_mask,
            original.next_owner_mask,
        ] {
            hash.update(field.to_le_bytes());
        }
        Some(Self {
            fingerprint: hash.finalize().into(),
            generation,
        })
    }

    fn path(self, root: &Path) -> PathBuf {
        let stem = Uuid::from_bytes(self.fingerprint[..16].try_into().expect("16-byte prefix"));
        super::path(&root.join("objects"), "scene-builder", &stem, "recipe")
    }
}

type ReadReply = Receiver<Option<Arc<PreviewRecipe>>>;

enum Job {
    Read(PreviewKey, Sender<Option<Arc<PreviewRecipe>>>),
    Write(PreviewKey, Arc<PreviewRecipe>),
    Remove(PreviewKey),
    Flush(Sender<()>),
}

fn worker() -> Option<&'static Sender<Job>> {
    WORKER
        .get_or_init(|| {
            let (tx, rx) = unbounded::<Job>();
            std::thread::Builder::new()
                .name("scene-builder-cache".into())
                .spawn(move || {
                    let root = cache_root();
                    for job in rx {
                        let _io = IO.lock();
                        match job {
                            Job::Read(key, reply) => {
                                let recipe = (generation() == key.generation).then(|| load(root, key)).flatten();
                                let _ = reply.send(recipe.map(Arc::new));
                            }
                            Job::Write(key, recipe) if generation() == key.generation => save(root, key, &recipe),
                            Job::Remove(key) if generation() == key.generation => {
                                let _ = std::fs::remove_file(key.path(root));
                            }
                            Job::Flush(reply) => {
                                let _ = reply.send(());
                            }
                            _ => {}
                        }
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

/// Wait only for work already queued at normal shutdown. A viewer which
/// never used Scene Builder has no cache worker to start or wait for.
pub(crate) fn flush(timeout: Duration) -> bool {
    let Some(worker) = WORKER.get().and_then(Option::as_ref) else {
        return true;
    };
    let (reply, receiver) = bounded(1);
    worker.send(Job::Flush(reply)).is_ok() && receiver.recv_timeout(timeout).is_ok()
}

/// None means a query couldn't start. An accepted read always yields a
/// recipe or a miss, unless the receiver/worker has already gone away.
pub(crate) fn read(key: PreviewKey) -> Option<ReadReply> {
    let worker = worker()?;
    if worker.len() >= MAX_QUEUED {
        return None;
    }
    let (reply, rx) = bounded(1);
    worker.send(Job::Read(key, reply)).ok()?;
    Some(rx)
}

pub(crate) fn write(key: PreviewKey, recipe: Arc<PreviewRecipe>) {
    if let Some(worker) = worker().filter(|tx| tx.len() < MAX_QUEUED) {
        let _ = worker.send(Job::Write(key, recipe));
    } else {
        log::debug!("Scene Builder preview recipe stayed in memory: disk queue unavailable");
    }
}

/// Invalidation follows earlier writes, even when optional reads/writes
/// have filled the queue. A later verified capture can replace it.
pub(crate) fn remove(key: PreviewKey) {
    if let Some(worker) = worker() {
        let _ = worker.send(Job::Remove(key));
    }
}

fn load(root: &Path, key: PreviewKey) -> Option<PreviewRecipe> {
    let path = key.path(root);
    let file = std::fs::File::open(&path).ok()?;
    let mut reader = aurora_assets::sealed::Reader::new(file, super::key()).ok()?;
    let length = reader.len();
    if length > MAX_RECORD_BYTES || length <= (FORMAT.len() + key.fingerprint.len()) as u64 {
        return None;
    }
    let mut format = [0; FORMAT.len()];
    let mut fingerprint = [0; 32];
    reader.read_exact(&mut format).ok()?;
    reader.read_exact(&mut fingerprint).ok()?;
    if &format != FORMAT || fingerprint != key.fingerprint {
        return None;
    }
    // Keep deserialisation bounded even if a cache file is damaged. Parsing
    // from a slice also avoids a read call for each byte of JSON.
    let mut json = Vec::with_capacity(length as usize - format.len() - fingerprint.len());
    reader.read_to_end(&mut json).ok()?;
    crate::disk_io::read(crate::disk_io::Origin::Objects, length as usize);
    let recipe: PreviewRecipe = serde_json::from_slice(&json).ok()?;
    if !recipe.can_restore() {
        return None;
    }
    super::touch(&path);
    Some(recipe)
}

fn save(root: &Path, key: PreviewKey, recipe: &PreviewRecipe) {
    if !recipe.valid() {
        return;
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(FORMAT);
    bytes.extend_from_slice(&key.fingerprint);
    if serde_json::to_writer(&mut bytes, recipe).is_err() || bytes.len() as u64 > MAX_RECORD_BYTES {
        return;
    }
    let path = key.path(root);
    if let Some(parent) = path.parent() {
        match std::fs::create_dir_all(parent).and_then(|()| super::write(&path, &bytes)) {
            Ok(()) => log::trace!("Scene Builder stored preview recipe ({} bytes)", bytes.len()),
            Err(error) => log::debug!("Scene Builder preview recipe could not be saved: {}", error.kind()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::arrange_preview::recipe::fixture;
    use crate::world::inventory::actions::COPY;

    fn item() -> InvItem {
        InvItem {
            owner: Uuid::from_u128(1),
            id: Uuid::from_u128(2),
            parent: Uuid::from_u128(3),
            asset_id: Uuid::from_u128(4),
            asset_type: 6,
            owner_mask: COPY,
            ..Default::default()
        }
    }

    #[test]
    fn scene_builder_recipe_keys_require_authoritative_original_and_scope() {
        let _guard = IO.lock();
        let mut row = item();
        let owner = row.owner;
        let key = |row: &InvItem, version| PreviewKey::new(owner, "grid", row, version);
        let known = key(&row, None).unwrap();
        assert_eq!(Some(known), key(&row, Some(3)));
        assert_ne!(Some(known), PreviewKey::new(owner, "other grid", &row, None));
        row.everyone_mask = COPY;
        assert_ne!(
            key(&row, None).unwrap(),
            PreviewKey::new(Uuid::from_u128(5), "grid", &row, None).unwrap()
        );
        row.everyone_mask = 0;
        row.next_owner_mask = COPY;
        assert_ne!(Some(known), key(&row, None));
        row.next_owner_mask = 0;
        row.asset_id = Uuid::from_u128(5);
        assert_ne!(Some(known), key(&row, None));
        row.asset_id = Uuid::nil();
        assert!(key(&row, None).is_none() && key(&row, Some(-1)).is_none());
        let hidden = key(&row, Some(0)).unwrap();
        assert_ne!(hidden, key(&row, Some(1)).unwrap());
        row.parent = Uuid::from_u128(7);
        assert_ne!(hidden, key(&row, Some(0)).unwrap());
        row.parent = Uuid::nil();
        assert!(key(&row, Some(0)).is_none());
        row = item();
        row.id = Uuid::from_u128(8);
        assert_ne!(Some(known), key(&row, None));
        row.owner_mask = 0;
        assert!(key(&row, None).is_none());
        row = item();
        row.asset_type = 24;
        assert!(key(&row, None).is_none());
        assert!(PreviewKey::new(Uuid::nil(), "grid", &item(), None).is_none());
        assert!(PreviewKey::new(owner, " ", &item(), None).is_none());
    }

    #[test]
    fn scene_builder_recipe_disk_hit_miss_corruption_and_format() {
        let _guard = IO.lock();
        let row = item();
        let key = PreviewKey::new(row.owner, "grid", &row, None).unwrap();
        let other = PreviewKey::new(row.owner, "other grid", &row, None).unwrap();
        let root = std::env::temp_dir().join(format!("aurora-recipe-{}", Uuid::new_v4()));
        assert!(load(&root, key).is_none());
        save(&root, key, &fixture());
        let path = key.path(&root);
        assert!(load(&root, key).is_some());
        let sealed = std::fs::read(&path).unwrap();
        assert!(aurora_assets::sealed::is_sealed(&sealed));
        std::fs::write(other.path(&root), &sealed).unwrap();
        assert!(load(&root, other).is_none(), "a copied file is bound to its original identity");
        let mut bytes = super::super::read(&path).unwrap();
        bytes[FORMAT.len() - 1] += 1;
        super::super::write(&path, &bytes).unwrap();
        assert!(load(&root, key).is_none());
        std::fs::write(&path, &sealed[..sealed.len() - 1]).unwrap();
        assert!(load(&root, key).is_none());
        let mut oversized = sealed;
        let header = aurora_assets::sealed::HEADER;
        oversized[header - 8..header].copy_from_slice(&u64::MAX.to_le_bytes());
        std::fs::write(&path, oversized).unwrap();
        assert!(load(&root, key).is_none(), "corrupt size cannot allocate or overflow");
        bytes[FORMAT.len() - 1] -= 1;
        let payload = FORMAT.len() + key.fingerprint.len();
        let mut bad_json = bytes.clone();
        bad_json[payload] = b'}';
        super::super::write(&path, &bad_json).unwrap();
        assert!(load(&root, key).is_none(), "malformed authenticated data is a miss");
        std::fs::write(&path, bytes).unwrap();
        assert!(load(&root, key).is_none(), "unsealed descriptors are always misses");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scene_builder_recipe_worker_orders_capture_lookup_and_invalidation() {
        let row = InvItem {
            id: Uuid::new_v4(),
            ..item()
        };
        let key = PreviewKey::new(row.owner, "recipe worker test", &row, None).unwrap();
        let lookup = || read(key).unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(lookup().is_none());
        write(key, Arc::new(fixture()));
        assert!(flush(Duration::from_secs(10)));
        assert!(load(cache_root(), key).is_some(), "a normal exit flushes queued captures to disk");
        assert!(lookup().is_some());
        remove(key);
        assert!(lookup().is_none());
    }

    #[test]
    fn scene_builder_recipes_follow_normal_cache_clear_and_eviction() {
        use crate::cache::{DiskCache, scan};
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("aurora-recipe-{}", Uuid::new_v4()));
        let cache = DiskCache::new(root.clone(), 1);
        let key;
        {
            let _guard = IO.lock();
            let row = item();
            key = PreviewKey::new(row.owner, "grid", &row, None).unwrap();
            save(&root, key, &fixture());
            assert!(scan(&root).0.iter().any(|(path, _, _)| path == &key.path(&root)));
        }
        // Overflow the shared budget with newer mesh data. Its ordinary LRU
        // scan sees the recipe in the nested objects directory.
        std::fs::File::options()
            .write(true)
            .open(key.path(&root))
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        std::fs::write(root.join("mesh").join("recent.mesh"), vec![0; 1024 * 1024]).unwrap();
        cache.trim();
        let deadline = Instant::now() + Duration::from_secs(5);
        while key.path(&root).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(load(&root, key).is_none(), "rolled out without a manual purge");
        save(&root, key, &fixture());
        assert!(load(&root, key).is_some());
        cache.clear();
        let deadline = Instant::now() + Duration::from_secs(5);
        while cache.is_clearing() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(load(&root, key).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
