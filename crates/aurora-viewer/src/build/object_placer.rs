//! One simulator-backed inventory copy follows the pointer. The first valid surface
//! click stages it; a later click commits its UUID and cancel removes only that exact root.
//! A new request waits for any previous cancellation to be acknowledged.
use super::draw::Painter3d;
use super::object_placer_source::PlacerSources;
use super::placement_gizmos::{Guide, PanelGuide, TransformGuide};
use super::placement_offsets::{AssetOffsets, LIMIT as OFFSET_LIMIT};
use super::placer_surface::{ParcelBudget, SurfaceMode};
use super::{BuildSettings, BuildTool, Tool, bounds_of, place};
use crate::scene::Scene;
use crate::world::World;
use aurora_net::RegionHandle;
use aurora_net::build::{BuildCmd, TransformUpdate};
use glam::{Mat4, Quat, Vec3};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// A first-use rez still has unknown cost. Use a minimum headroom on the destination parcel. This minimum headroom is an operating margin, not a cost quote.
pub(crate) const UNMEASURED_HEADROOM: i32 = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlacementScale {
    Waiting,
    Linked,
    NativeGrass,
    Restricted,
    Ready,
}

pub(super) mod batch;
mod direct;
mod draft_input;
pub(super) mod selection;
pub(in crate::build) use draft_input::LayoutInputs;
pub(crate) use selection::{ArrangeMenuPick, ArrangeMenuSelection};
mod history;
pub(super) mod prepare;
pub(crate) use prepare::MAX_CACHE_SAMPLES;
mod preview_history;
pub(super) mod publish;
pub(in crate::build) mod scene_history;

const ORIGINAL: u16 = 100;
pub(crate) const MIN_SCALE_PERCENT: u16 = 1;
pub(crate) const MAX_SCALE_PERCENT: u16 = 1000;

fn factor(percent: u16) -> f32 {
    f32::from(percent) / 100.0
}
fn placement_axis(follow_slope: bool, normal: Vec3) -> Vec3 {
    if follow_slope { normal.normalize_or(Vec3::Z) } else { Vec3::Z }
}

fn same_dimensions(actual: Vec3, requested: Vec3) -> bool {
    (actual - requested)
        .abs()
        .cmple(requested.abs() * 0.0001 + Vec3::splat(0.000001))
        .all()
}

const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
const COPY_CONTACT_RADIUS: f32 = 0.05;
const MAX_INVENTORY_CONTACT_RADIUS: f32 = 128.;
const PROBE_INTERVAL: Duration = Duration::from_millis(160);

/// Absolute local dimensions entered in Edit. Record their overall percentage at
/// the time of editing, so subsequent uniform changes preserve the new proportions.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct AxisEdits {
    dimensions_at_percent: [Option<(f32, u16)>; 3],
    locked_metres: [Option<f32>; 3],
}

impl AxisEdits {
    fn exact(dimensions: Vec3) -> Self {
        Self {
            dimensions_at_percent: dimensions.to_array().map(|metres| Some((metres, ORIGINAL))),
            ..Default::default()
        }
    }

    fn dimensions(self, authored: Vec3, percent: u16) -> Vec3 {
        let mut size = authored * factor(percent);
        for (axis, entry) in self.dimensions_at_percent.into_iter().enumerate() {
            if let Some(locked) = self.locked_metres[axis] {
                size[axis] = locked;
            } else if let Some((metres, entered_at)) = entry {
                size[axis] = metres * (f32::from(percent) / f32::from(entered_at));
            }
        }
        size
    }
}

/// Transform recipe for a set of inventory placements. Random choices are
/// derived from each slot's seed, so dragging or reopening a guide is repeatable.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct LayoutTransform {
    pub(crate) rotation_deg: f32,
    pub(crate) scale_percent: u16,
    pub(crate) random_rotation: bool,
    pub(crate) random_scale: bool,
    pub(crate) min_scale_percent: u16,
    pub(crate) max_scale_percent: u16,
    pub(crate) axes: AxisEdits,
}

impl Default for LayoutTransform {
    fn default() -> Self {
        Self {
            rotation_deg: 0.,
            scale_percent: ORIGINAL,
            random_rotation: false,
            random_scale: false,
            min_scale_percent: 85,
            max_scale_percent: 115,
            axes: AxisEdits::default(),
        }
    }
}

impl LayoutTransform {
    pub(crate) fn valid(self) -> bool {
        let legal = MIN_SCALE_PERCENT..=MAX_SCALE_PERCENT;
        self.rotation_deg.is_finite()
            && legal.contains(&self.scale_percent)
            && legal.contains(&self.min_scale_percent)
            && legal.contains(&self.max_scale_percent)
            && self.min_scale_percent <= self.max_scale_percent
            && self
                .axes
                .dimensions_at_percent
                .iter()
                .flatten()
                .all(|(metres, percent)| metres.is_finite() && *metres > 0. && legal.contains(percent))
            && self
                .axes
                .locked_metres
                .iter()
                .flatten()
                .all(|metres| metres.is_finite() && *metres > 0.)
    }

    pub(crate) fn slot_pose(self, seed: u64, slot: usize, authored: Vec3) -> (f32, Vec3) {
        let noise = draft_input::bits(seed, slot);
        let mut heading = self.rotation_deg.to_radians();
        if self.random_rotation {
            heading += ((noise >> 40) as f32 / 16777216.) * std::f32::consts::TAU;
        }
        let percent = if self.random_scale {
            let min = self.min_scale_percent.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT);
            let max = self.max_scale_percent.clamp(min, MAX_SCALE_PERCENT);
            // Keep a slot's fractional position in the range when its row is stretched.
            let draw = draft_input::bits(noise, 1) >> 32;
            min + ((draw * u64::from(max - min + 1)) >> 32) as u16
        } else {
            self.scale_percent
        };
        (heading, self.axes.dimensions(authored, percent))
    }

    pub(crate) fn rescaled_for_group(mut self, factor: f32) -> Self {
        let rescale_percent = |value: u16| {
            (f32::from(value) * factor)
                .round()
                .clamp(f32::from(MIN_SCALE_PERCENT), f32::from(MAX_SCALE_PERCENT)) as u16
        };
        self.scale_percent = rescale_percent(self.scale_percent);
        self.min_scale_percent = rescale_percent(self.min_scale_percent);
        self.max_scale_percent = rescale_percent(self.max_scale_percent);
        for (metres, reference) in self.axes.dimensions_at_percent.iter_mut().flatten() {
            *metres *= factor;
            *reference = rescale_percent(*reference);
        }
        for metres in self.axes.locked_metres.iter_mut().flatten() {
            *metres *= factor;
        }
        self
    }

    pub(crate) fn dimensions(self, authored: Vec3) -> Vec3 {
        self.axes.dimensions(authored, self.scale_percent)
    }

    pub(in crate::build) fn axis_explicit(self, axis: usize) -> bool {
        self.locked(axis) || self.axes.dimensions_at_percent[axis].is_some()
    }

    pub(crate) fn locked(self, axis: usize) -> bool {
        self.axes.locked_metres[axis].is_some()
    }

    pub(crate) fn toggle_lock(&mut self, axis: usize, metres: f32) {
        if self.locked(axis) {
            self.axes.locked_metres[axis] = None;
            // Unlock without jumping back to the dimension before locking.
            self.set_axis(axis, metres);
        } else {
            self.axes.locked_metres[axis] = Some(metres);
        }
    }

    pub(crate) fn set_axis(&mut self, axis: usize, metres: f32) {
        if !self.locked(axis) && metres.is_finite() && metres > 0. {
            self.axes.dimensions_at_percent[axis] = Some((metres, self.scale_percent));
        }
    }

    pub(crate) fn reset_scale(&mut self) {
        self.scale_percent = ORIGINAL;
        self.axes.dimensions_at_percent = Default::default();
    }
}

/// A non-uniform stretch can change physics and download costs independently.
/// Positive finite dimensions are keyed exactly as transmitted, on all three axes.
fn dimension_key(size: Vec3) -> [u32; 3] {
    size.to_array().map(f32::to_bits)
}

#[derive(Clone)]
struct Sample {
    /// The exact inventory row and asset version observed in full properties.
    asset: Uuid,
    root: Uuid,
    authored_rotation: Quat,
    authored_size: Vec3,
    fresh_rez: bool,
    // In-memory result measured before an explicitly prepared sample was removed.
    prepared_scale: Option<PlacementScale>,
    quotes: BTreeMap<[u32; 3], u32>,
    shown_size: Vec3,
}

impl Sample {
    fn quote(&self, size: Vec3) -> Option<u32> {
        self.quotes.get(&dimension_key(size)).copied()
    }
}

#[derive(Clone, Copy)]
struct Aim {
    support: Option<Uuid>,
    contact: Vec3,
    normal: Vec3,
    root: Vec3,
    turn: Quat,
    rotation: Option<Quat>,
    item: Uuid,
    size: u16,
    axes: AxisEdits,
}

impl Aim {
    fn dimensions(self, authored: Vec3) -> Vec3 {
        self.axes.dimensions(authored, self.size)
    }
}

#[derive(Clone, Copy)]
struct Press {
    item: Uuid,
    down: (f32, f32),
    last: (f32, f32),
    aim: (f32, f32),
    at: Instant,
    yaw: f32,
    adjusting: bool,
    stretch: f32,
}

impl Press {
    /// Once a stationary press latches, move at one quarter speed. Ctrl
    /// rotates about the aligned up axis at a half degree per display point.
    fn update(&mut self, cursor: (f32, f32), ppp: f32, ctrl: bool, shift: bool, now: Instant) -> bool {
        let delta = (cursor.0 - self.last.0, cursor.1 - self.last.1);
        if !self.adjusting {
            if (cursor.0 - self.down.0).hypot(cursor.1 - self.down.1) > 6.0 * ppp {
                return false;
            }
            self.adjusting = now.duration_since(self.at) >= Duration::from_millis(300);
        } else if ctrl && shift {
            self.stretch = (self.stretch + delta.0 / ppp.max(0.1)).clamp(-50., 50.);
        } else if ctrl {
            self.yaw += (delta.0 * 0.5 / ppp.max(0.1)).to_radians();
        } else {
            self.aim.0 += delta.0 * 0.25;
            self.aim.1 += delta.1 * 0.25;
        }
        self.last = cursor;
        true
    }
}

/// Keep a released pose while the bridge confirms that particular navmesh sample.
/// Subsequent pointer motion belongs to the next asset, not to this commitment.
#[derive(Clone, Copy)]
struct ReleasedPose {
    ray: (Vec3, Vec3),
    aim: Aim,
    source: Option<Uuid>,
    // A click can arrive between two copies, or before the next creation update.
    // Bind it to at most one outgoing request, even when the same item repeats.
    request: Option<Instant>,
    mode: SurfaceMode,
    at: Instant,
    offset: f32,
}

/// A position lock belongs to one verified simulator copy. It holds just
/// the picked contact, normal and support; the transform is still editable.
#[derive(Clone, Copy, PartialEq)]
struct LockedPosition {
    ray: (Vec3, Vec3),
    point: Vec3,
    normal: Vec3,
    support: Option<Uuid>,
    mode: SurfaceMode,
    item: Uuid,
    source: Option<Uuid>,
    root: Uuid,
    origin: RegionHandle,
}

/// A draw belongs to one prospective placement, including during asynchronous
/// rez, cost and transform replies. Toggling an option reveals the same draw.
struct Variation {
    item: Uuid,
    source: Option<Uuid>,
    angle: f32,
    seed: u64,
    size: Option<((u16, u16), u16)>,
    edits: PreviewEdits,
    edit_history: preview_history::Edits,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct PreviewEdits {
    angle: Option<f32>,
    offset: Option<f32>,
    size: Option<u16>,
    axes: AxisEdits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlacementAdjustment {
    Rotation,
    Offset,
    Scale,
}

impl PlacementAdjustment {
    pub(super) fn value_at(self, start: f32, travel: f32) -> f32 {
        match self {
            Self::Rotation => (start - travel * 0.5).rem_euclid(360.),
            Self::Offset => (start + travel * 0.01).clamp(-OFFSET_LIMIT, OFFSET_LIMIT),
            Self::Scale => (start + travel * 0.5)
                .round()
                .clamp(f32::from(MIN_SCALE_PERCENT), f32::from(MAX_SCALE_PERCENT)),
        }
    }
}

#[derive(Clone, Copy)]
struct Adjustment {
    mode: PlacementAdjustment,
    start: f32,
    travel: f32,
    before: preview_history::State,
    aim: Aim,
    ray: (Vec3, Vec3),
    source: Option<Uuid>,
    surface: SurfaceMode,
}

/// A transfer keeps the original receipt until the simulator reports the
/// resulting pose of this UUID. One reliable request per deliberate click.
#[derive(Clone, Copy)]
struct ParcelTransfer {
    aim: Aim,
    position: Vec3,
    rotation: Quat,
    size: Vec3,
    source_position: Vec3,
    /// Closing Build or changing sources after the click relinquishes the
    /// transform. Observe the result, but never queue a destructive cleanup.
    detached: bool,
    pool: (RegionHandle, Uuid, i32),
    before: i32,
    cost: u32,
    sent: Instant,
}

impl ParcelTransfer {
    fn accepted(self, position: Vec3, rotation: Quat, size: Vec3) -> bool {
        // A millimetre either side of a boundary can select a different parcel.
        (position.truncate() / 4.).floor() == (self.position.truncate() / 4.).floor()
            && self.position.abs_diff_eq(position, 0.01)
            && self.rotation.angle_between(rotation).abs() < 0.002
            && same_dimensions(size, self.size)
    }
}

#[derive(Clone, Copy)]
enum PlacementBirth {
    PickedSurface,
    AtPosition,
    Terrain,
    ObjectSurface { ray_start: Vec3, bounds_z: [f32; 2] },
    Duplicate(publish::CopyBirth),
}

/// A viewer-directed create-selected birth is correlated against the pre-rez
/// scene, full properties, ownership and original request before edits or derez.
struct Receipt {
    item: Uuid,
    asset: Uuid,
    name: String,
    creator: Uuid,
    agent: Uuid,
    handle: RegionHandle,
    aim: Aim,
    // Only a saved placement onto a named mesh can resolve along its vertical ray.
    birth_column: Option<[f32; 2]>,
    started: Instant,
    /// Wall-clock timestamp attached to incoming circuit updates.
    sent_at: Instant,
    next_probe: Instant,
    old: HashSet<Uuid>,
    queried: HashSet<Uuid>,
    probed_properties: usize,
    baseline: i32,
    publication_reserve: Option<i32>,
    publication_id: Option<Uuid>,
    guard_other_publications: bool,
    origin_parcel: i32,
    foreign_visual: bool,
    origin_pool: (RegionHandle, Uuid, i32),
    transfer: Option<ParcelTransfer>,
    settled_used: Option<i32>,
    confirmed_cost: Option<u32>,
    measured_resource_cost: Option<f32>,
    // Only a reply requested for the current echoed size may price a preview.
    cost_tag: Option<u64>,
    retry_cost_at: Instant,
    source: Option<Uuid>,
    inventory_revision: u64,
    alert_serial: u64,
    // Generic simulator refusal alerts carry no request identifier.
    ambiguous_alerts: bool,
    require_item_id: bool,
    /// Only temporary cache samples use this bounded wait for an unidentified late arrival.
    cache_cleanup_until: Option<Instant>,
    root: Option<Uuid>,
    local_id: Option<u32>,
    cancelled: bool,
    copy_birth: Option<publish::CopyBirth>,
    birth_offset: Vec3,
    removal_sent: Option<Instant>,
    last_pose: Option<(Vec3, Quat, Vec3, Instant)>,
    awaiting_size: Option<Vec3>,
    resize_sent: Option<Instant>,
    /// A competing birth never becomes safe just because it later disappears.
    disputed: bool,
}

impl Receipt {
    fn birth_distance(&self, position: Vec3) -> f32 {
        let mut contact = self.aim.contact;
        if let Some([low, high]) = self.birth_column {
            contact.z = position.z.clamp(low, high);
        }
        position.distance(contact)
    }

    fn possible_birth_position(&self, position: Vec3) -> bool {
        let limit = if self.copy_birth.is_some() {
            COPY_CONTACT_RADIUS
        } else {
            MAX_INVENTORY_CONTACT_RADIUS
        };
        self.birth_distance(position) <= limit
    }

    fn fresh_rez_refusal<'a>(&self, world: &'a World) -> Option<&'a str> {
        if self.root.is_some() || self.disputed || self.ambiguous_alerts || !self.queried.is_empty() {
            return None;
        }
        world.recent_alerts.iter().rev().find_map(|(serial, text)| {
            (*serial > self.alert_serial && super::deep_perms::rez_refusal(text, &self.name)).then_some(text.as_str())
        })
    }
}

struct DeferredRemoval {
    root: Uuid,
    region: RegionHandle,
    local: u32,
    sent: Option<Instant>,
}

pub(super) enum Removal {
    Sent,
    Querying,
    Restricted,
    Foreign,
}

pub(crate) struct ObjectPlacer {
    direct: direct::Direct,
    draft_input: draft_input::DraftInput,
    pub(super) history: history::History,
    pub(crate) sources: PlacerSources,
    pub(crate) mode: SurfaceMode,
    offsets: AssetOffsets,
    // Between placements, remember only the resident's deliberate size for each original.
    manual_sizes: HashMap<Uuid, (u16, AxisEdits)>,
    pub(in crate::build) base_surfaces: super::placer_surface::GroupSurfaces,
    pub(crate) stable_terrain: bool,
    pub(crate) max_slope_degrees: f32,
    manual_heading: f32,
    locked_axes: [Option<f32>; 3],
    pub(crate) random_rotation: bool,
    pub(crate) random_scale: bool,
    pub(crate) min_scale_percent: u16,
    pub(crate) max_scale_percent: u16,
    pub(crate) follow_slope: bool,
    pub(crate) max_li: Option<u32>,
    pub(crate) allow_unmeasured: bool,
    pub(crate) parcel: ParcelBudget,
    samples: HashMap<Uuid, Sample>,
    inventory_revision: Option<u64>,
    next_observation: Option<Instant>,
    next_preview: Option<Instant>,
    foreign_single: Option<(RegionHandle, Instant)>,
    // The ray actually picked in the viewport. Panel pixels are never used to pick the world.
    last_world: Option<((Vec3, Vec3), Option<Uuid>, Uuid)>,
    ui_replacement: bool,
    visual_pose: Option<(Uuid, Mat4)>,
    panel_guide: Option<PanelGuide>,
    committed_pose: Option<(Uuid, RegionHandle, Mat4)>,
    legal_pose: bool,
    released: Option<ReleasedPose>,
    locked: Option<LockedPosition>,
    pub(crate) world_menu_paused: bool,
    candidates: Vec<usize>,
    aim: Option<Aim>,
    press: Option<Press>,
    receipt: Option<Receipt>,
    deferred: Vec<DeferredRemoval>,
    next_cleanup: Option<Instant>,
    /// A failed/ambiguous creation is never resent by a hovering idle cursor.
    /// The ordinary next click can make one new attempt for this source.
    retry_on_click: Option<(Option<Uuid>, Uuid, RegionHandle, Vec3)>,
    variation: Option<Variation>,
    previous_variation: Option<(f32, u16)>,
    adjustment: Option<Adjustment>,
    agent: Uuid,
}

impl Default for ObjectPlacer {
    fn default() -> Self {
        Self {
            direct: Default::default(),
            draft_input: Default::default(),
            history: Default::default(),
            sources: Default::default(),
            mode: SurfaceMode::default(),
            offsets: AssetOffsets::default(),
            manual_sizes: HashMap::new(),
            stable_terrain: true,
            base_surfaces: Default::default(),
            max_slope_degrees: 60.,
            manual_heading: 0.0,
            locked_axes: Default::default(),
            random_rotation: false,
            random_scale: false,
            min_scale_percent: 85,
            max_scale_percent: 115,
            follow_slope: false,
            max_li: None,
            allow_unmeasured: true,
            parcel: Default::default(),
            samples: HashMap::new(),
            inventory_revision: None,
            next_observation: None,
            next_preview: None,
            foreign_single: None,
            last_world: None,
            ui_replacement: false,
            visual_pose: None,
            panel_guide: None,
            committed_pose: None,
            legal_pose: false,
            released: None,
            locked: None,
            world_menu_paused: false,
            candidates: Vec::new(),
            aim: None,
            press: None,
            receipt: None,
            deferred: Vec::new(),
            next_cleanup: None,
            retry_on_click: None,
            variation: None,
            previous_variation: None,
            adjustment: None,
            agent: Uuid::nil(),
        }
    }
}

impl ObjectPlacer {
    fn observe_visual_reference(
        &mut self,
        world: &World,
        root: &crate::world::objects::Object,
        props: &aurora_net::build::ObjectProps,
        cost: Option<u32>,
    ) {
        if root.parent_id != 0
            || root.is_avatar()
            || !props.full
            || props.object_id != root.full_id
            || props.owner_id != world.agent_id
            || (!root.owner_id.is_nil() && root.owner_id != world.agent_id)
            || super::object_placer_source::object(&world.inventory, props.item_id) != Some(props.item_id)
        {
            return;
        }
        let Some(item) = crate::app::inventory_drag::placer_cargo(world, props.item_id) else {
            return;
        };
        let make = || Sample {
            asset: item.asset_id,
            root: root.full_id,
            authored_rotation: root.rotation,
            authored_size: root.scale,
            fresh_rez: false,
            prepared_scale: None,
            quotes: BTreeMap::new(),
            shown_size: root.scale,
        };
        let sample = self.samples.entry(item.id).or_insert_with(make);
        if sample.asset != item.asset_id
            || (!sample.fresh_rez && sample.root != root.full_id && world.objects.index_of_uuid(&sample.root).is_none())
        {
            *sample = make();
        }
        if sample.root == root.full_id
            && sample.quote(sample.shown_size).is_none()
            && same_dimensions(root.scale, sample.shown_size)
            && let Some(cost) = cost
        {
            sample.quotes.insert(dimension_key(sample.shown_size), cost);
        }
    }
}

impl ObjectPlacer {
    fn sync_inventory(&mut self, world: &World) {
        let items = &world.inventory.items;
        let now = items.revision();
        let before = self.inventory_revision.replace(now);
        let Some(before) = before.filter(|v| *v != now) else { return };
        // SL often hides an object's asset UUID. Any write to such a row
        // might be a new object revision, even when its display name is equal.
        let valid = |id: &Uuid, s: &Sample| !s.asset.is_nil() && items.get(id).is_some_and(|it| it.asset_id == s.asset);
        if let Some(changes) = items.changed_since(before) {
            for id in changes {
                if self.samples.get(&id).is_some_and(|s| !valid(&id, s)) {
                    self.samples.remove(&id);
                }
            }
        } else {
            self.samples.retain(|id, s| valid(id, s));
        }
    }
    pub(crate) fn estimate(&self, item: Uuid) -> Option<u32> {
        let sample = self.samples.get(&item)?;
        let size = self
            .aim
            .filter(|aim| aim.item == item)
            .map_or(sample.authored_size, |aim| aim.dimensions(sample.authored_size));
        sample.quote(size)
    }
    /// Selected in-world copies may already have been edited. Their costs
    /// are illustrative, never an admission quote for the saved object.
    pub(crate) fn admission_estimate(&self, item: Uuid) -> Option<u32> {
        self.samples.get(&item).filter(|s| s.fresh_rez)?;
        self.estimate(item)
    }
    pub(crate) fn scale_availability(&self, world: &World, item: Uuid) -> PlacementScale {
        use PlacementScale::*;
        if self.draft_input.handle.is_some_and(|(it, _)| it == item) {
            return self.draft_scale_class(world, item);
        }
        let Some(sample) = self.samples.get(&item) else { return Waiting };
        // Samples survive placements. Only the currently held copy can be adjusted.
        let Some(receipt) = self
            .receipt
            .as_ref()
            .filter(|r| !r.cancelled && !r.disputed && r.root == Some(sample.root) && r.item == item)
        else {
            return Waiting;
        };
        let Some(idx) = world.objects.index_of_uuid(&sample.root) else {
            return Waiting;
        };
        let Some(root) = world.objects.get(idx) else { return Waiting };
        if !sample.fresh_rez
            || world.inventory.items.get(&item).is_none_or(|i| i.asset_id != sample.asset)
            || root.parent_id != 0
            || root.key.region != world.main_region.unwrap_or_default()
            || (receipt.awaiting_size.is_none() && !same_dimensions(root.scale, sample.shown_size))
        {
            return Waiting;
        }
        if !world.objects.children_of(&root.key).is_empty() {
            return Linked;
        }
        if root.pcode == aurora_prim::params::LL_PCODE_LEGACY_GRASS {
            return NativeGrass;
        }
        if !super::can_transform(world, idx, false, super::EditMode::Stretch) {
            return Restricted;
        }
        Ready
    }
    pub(crate) fn scale_available(&self, world: &World, item: Uuid) -> bool {
        self.scale_availability(world, item) == PlacementScale::Ready
    }
    pub(super) fn accepts_cost_reply(&self, id: Uuid, tag: u64) -> bool {
        self.receipt
            .iter()
            .chain(self.history.replay_receipt())
            .find(|r| r.root == Some(id))
            .is_none_or(|r| r.awaiting_size.is_none() && r.cost_tag == Some(tag))
    }

    pub(crate) fn staged_item(&self) -> Option<Uuid> {
        // Keep an uncertain offer in the pack's eligibility filter when the
        // cursor reaches land with a different budget. Only the user can
        // retry or choose a different offered item after a lost creation.
        self.receipt.as_ref().filter(|r| !r.cancelled).map(|r| r.item).or_else(|| {
            self.retry_on_click
                .filter(|(source, ..)| *source == self.sources.selected)
                .map(|(_, item, _, _)| item)
        })
    }
    pub(super) fn excluded_root(&self) -> Option<Uuid> {
        let r = self.receipt.as_ref().filter(|r| !r.disputed)?;
        r.root
            .or_else(|| (r.queried.len() == 1).then(|| r.queried.iter().copied().next()).flatten())
    }
    pub(crate) fn pause_for_world_menu(&mut self) {
        self.world_menu_paused = true;
        self.finish_adjustment(false);
        self.release_capture();
        self.released = None;
    }

    pub(crate) fn release_capture(&mut self) {
        self.press = None;
    }
    fn suspend_pointer(&mut self) {
        self.aim = None;
        self.release_capture();
        self.parcel.leave_surface();
    }
    pub(crate) fn blur(&mut self) {
        self.finish_adjustment(true);
        self.released = None;
        self.last_world = None;
        self.ui_replacement = false;
        self.suspend_pointer();
    }
    pub(crate) fn position_locked(&self) -> bool {
        self.locked.is_some()
    }

    fn lock_matches(&self, world: &World, lock: LockedPosition) -> bool {
        world.main_region == Some(lock.origin)
            && self.mode == lock.mode
            && self.sources.selected == lock.source
            && self.sources.retains_offer(&world.inventory, lock.item)
            && (self.draft_input.handle == Some((lock.item, lock.root))
                || (self.receipt.as_ref().is_some_and(|r| {
                    !r.cancelled && !r.disputed && r.item == lock.item && r.source == lock.source && r.root == Some(lock.root)
                }) && world.objects.index_of_uuid(&lock.root).is_some()))
            && lock.support.is_none_or(|support| world.objects.index_of_uuid(&support).is_some())
    }

    fn lock_candidate(&self, world: &World) -> Option<LockedPosition> {
        if self.released.is_some() || self.press.is_some() || self.adjusting() || !self.legal_pose || !self.parcel.surface_confirmed() {
            return None;
        }
        let (ray, source, item) = self.last_world?;
        let aim = self.aim?;
        let local = self.draft_input.handle.filter(|(it, _)| *it == item);
        let root = local.map(|(_, token)| token).or_else(|| self.receipt.as_ref()?.root)?;
        if aim.item != item || (local.is_none() && self.visual_pose.is_none_or(|(visible, _)| visible != root)) {
            return None;
        }
        let lock = LockedPosition {
            ray,
            point: aim.contact,
            normal: aim.normal,
            support: aim.support,
            mode: self.mode,
            item,
            source,
            root,
            origin: world.main_region?,
        };
        self.lock_matches(world, lock).then_some(lock)
    }

    #[cfg(test)]
    #[cfg(test)]
    fn can_lock_position(&self, world: &World) -> bool {
        self.locked.is_some() || self.lock_candidate(world).is_some()
    }

    pub(crate) fn toggle_position_lock(&mut self, world: &World) -> bool {
        if self.locked.take().is_some() {
            return true;
        }
        self.locked = self.lock_candidate(world);
        self.position_locked()
    }

    pub(crate) fn exit_tool(&mut self) {
        self.history.cancel_replay();
        self.offsets.flush();
        self.sources.close_picker();
        self.retire_stage();
        self.manual_heading = 0.;
    }

    // Returning to the contact cursor discards just the staged copy. A
    // confirmed Undo/Redo can still be waiting for its own simulator echo.
    fn retire_stage(&mut self) {
        self.draft_input = Default::default();
        self.direct.reset(self.sources.manual_revision);
        self.sources.sample = Default::default();
        self.locked = None;
        self.blur();
        self.visual_pose = None;
        self.variation = None;
        if let Some(r) = self.receipt.as_mut()
            && !r.cancelled
        {
            r.cancelled = true;
            r.next_probe = Instant::now();
        }
        self.leave();
    }
    pub(crate) fn leave(&mut self) {
        self.finish_adjustment(true);
        self.suspend_pointer();
        if self.receipt.is_none() {
            self.parcel.invalidate();
        }
    }
    fn sample_angle(&mut self, item: Uuid) -> f32 {
        if self
            .variation
            .as_ref()
            .is_none_or(|v| v.item != item || v.source != self.sources.selected)
        {
            let seed = Uuid::new_v4().as_u128();
            let u = (seed as u32) as f32 / u32::MAX as f32;
            let angle = match self.previous_variation {
                Some((last, _)) => (last + (15.0 + u * 330.0).to_radians()).rem_euclid(std::f32::consts::TAU),
                None => u * std::f32::consts::TAU,
            };
            self.adjustment = None;
            self.variation = Some(Variation {
                item,
                source: self.sources.selected,
                angle,
                seed: (seed >> 64) as u64,
                size: None,
                edits: PreviewEdits {
                    axes: self.source_size(item).1,
                    ..Default::default()
                },
                edit_history: Default::default(),
            });
        }
        self.current_heading().to_radians()
    }

    fn scale_range(&self) -> (u16, u16) {
        let min = self.min_scale_percent.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT);
        (min, self.max_scale_percent.clamp(min, MAX_SCALE_PERCENT))
    }

    /// Draw once for a preview. A pending cost/resize or parcel refresh never
    /// changes its chosen factor. For a capped placement sample only previously
    /// measured factors; the normal admission gate verifies the actual budget.
    fn sample_size(&mut self, item: Uuid) -> u16 {
        let range = self.scale_range();
        let Some(v) = self.variation.as_mut() else { return ORIGINAL };
        if let Some(manual) = v.edits.size {
            return manual;
        }
        if !self.random_scale {
            return self.source_size(item).0;
        }
        if let Some((previous_range, size)) = v.size
            && previous_range == range
        {
            return size;
        }
        let previous = self.previous_variation.map(|(_, percent)| percent);
        let (lo, hi) = range;
        let choices = u64::from(hi - lo + 1);
        let omit = previous.filter(|p| choices > 1 && (lo..=hi).contains(p));
        let mut chosen = lo + (v.seed % (choices - u64::from(omit.is_some()))) as u16;
        if omit.is_some_and(|skip| chosen >= skip) {
            chosen += 1;
        }
        if (self.max_li.is_some() || !self.allow_unmeasured)
            && let Some(sample) = self.samples.get(&item).filter(|s| s.fresh_rez)
        {
            // Only an exact, measured uniform size can seed a random uniform draw.
            let allowed = || {
                (lo..=hi).filter(|&percent| {
                    sample
                        .quote(sample.authored_size * factor(percent))
                        .is_some_and(|cost| self.max_li.is_none_or(|cap| cost <= cap))
                })
            };
            let count = allowed().count();
            if count > 0 {
                let mut eligible = allowed().filter(|&size| count == 1 || Some(size) != previous);
                let n = eligible.clone().count();
                chosen = eligible.nth((v.seed % n as u64) as usize).unwrap();
            }
        }
        v.size = Some((range, chosen));
        chosen
    }

    pub(crate) fn current_heading(&self) -> f32 {
        if self.random_rotation
            && let Some(v) = &self.variation
        {
            return v.edits.angle.unwrap_or_else(|| v.angle.to_degrees());
        }
        self.manual_heading
    }
    pub(crate) fn set_current_heading(&mut self, degrees: f32) {
        if !degrees.is_finite() {
            return;
        }
        if self.random_rotation
            && let Some(v) = &mut self.variation
        {
            v.edits.angle = Some(degrees);
        } else {
            self.manual_heading = degrees;
        }
    }
    fn select_account(&mut self, agent: Uuid) {
        if self.agent != agent {
            if !self.agent.is_nil() {
                *self = Self::default();
            }
            self.agent = agent;
        }
    }

    pub(crate) fn load_account_offsets(&mut self, agent: Uuid, account_dir: std::path::PathBuf, grid: &str) {
        self.select_account(agent);
        self.sources.browser = super::arrange_browser::BrowserPrefs::load(&account_dir, grid);
        self.offsets = AssetOffsets::for_account(account_dir, grid);
    }

    pub(crate) fn flush_offsets(&mut self) {
        self.offsets.flush();
    }

    pub(crate) fn prepare_offset(&mut self, item: Uuid) -> Option<f32> {
        self.offsets.prepare(item)?;
        Some(self.current_offset(item))
    }

    fn current_offset(&self, item: Uuid) -> f32 {
        self.variation
            .as_ref()
            .filter(|v| v.item == item)
            .and_then(|v| v.edits.offset)
            .unwrap_or_else(|| self.offsets.get(item))
    }

    pub(crate) fn set_current_offset(&mut self, item: Uuid, value: f32) {
        self.offsets.set(item, value);
        if let Some(v) = self.variation.as_mut().filter(|v| v.item == item) {
            v.edits.offset = None;
        }
    }

    fn source_size(&self, item: Uuid) -> (u16, AxisEdits) {
        self.manual_sizes.get(&item).copied().unwrap_or((ORIGINAL, AxisEdits::default()))
    }

    fn remember_size(&mut self, item: Uuid, percent: u16, mut axes: AxisEdits) {
        axes.locked_metres = Default::default();
        if percent == ORIGINAL && axes == AxisEdits::default() {
            self.manual_sizes.remove(&item);
        } else {
            self.manual_sizes.insert(item, (percent, axes));
        }
    }

    pub(crate) fn current_scale_percent(&self) -> u16 {
        if let Some(percent) = self.variation.as_ref().and_then(|v| v.edits.size) {
            return percent;
        }
        if !self.random_scale
            && let Some(v) = &self.variation
        {
            return self.source_size(v.item).0;
        }
        if let Some(a) = self.aim
            && self.variation.as_ref().is_some_and(|v| v.item == a.item)
        {
            return a.size;
        }
        self.variation
            .as_ref()
            .and_then(|v| self.random_scale.then_some(v.size).flatten().map(|(_, size)| size))
            .unwrap_or(ORIGINAL)
    }
    pub(crate) fn set_current_scale_percent(&mut self, percent: u16) {
        if let Some(v) = &mut self.variation {
            v.edits.size = Some(percent.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT));
        }
    }

    pub(in crate::build) fn prime_panel_variation(&mut self, item: Uuid) {
        self.sample_angle(item);
    }

    pub(crate) fn panel_transform(&self, item: Option<Uuid>) -> LayoutTransform {
        LayoutTransform {
            rotation_deg: self.current_heading(),
            scale_percent: if let Some(id) = item.filter(|id| self.variation.as_ref().is_none_or(|v| v.item != *id)) {
                self.source_size(id).0
            } else {
                self.current_scale_percent()
            },
            random_rotation: self.random_rotation,
            random_scale: self.random_scale,
            min_scale_percent: self.min_scale_percent,
            max_scale_percent: self.max_scale_percent,
            axes: self.effective_axes(item),
        }
    }

    fn effective_axes(&self, item: Option<Uuid>) -> AxisEdits {
        let mut axes = self.variation.as_ref().filter(|v| Some(v.item) == item).map_or_else(
            || item.map_or_else(AxisEdits::default, |id| self.source_size(id).1),
            |v| v.edits.axes,
        );
        axes.locked_metres = self.locked_axes;
        axes
    }

    pub(crate) fn apply_panel_transform(&mut self, item: Option<Uuid>, old: LayoutTransform, new: LayoutTransform) {
        if old.rotation_deg != new.rotation_deg {
            self.set_current_heading(new.rotation_deg);
        }
        if old.scale_percent != new.scale_percent {
            self.set_current_scale_percent(new.scale_percent);
        }
        if old.axes != new.axes {
            self.locked_axes = new.axes.locked_metres;
            if let Some(v) = self.variation.as_mut().filter(|v| Some(v.item) == item) {
                v.edits.axes.dimensions_at_percent = new.axes.dimensions_at_percent;
            }
        }
        if !new.random_scale
            && let Some(item) = item
            && (old.axes != new.axes || old.scale_percent != new.scale_percent)
        {
            self.remember_size(item, new.scale_percent, new.axes);
        }
        self.random_rotation = new.random_rotation;
        self.random_scale = new.random_scale;
        self.min_scale_percent = new.min_scale_percent;
        self.max_scale_percent = new.max_scale_percent;
    }

    pub(crate) fn begin_adjustment(&mut self, world: &World, mode: PlacementAdjustment) -> bool {
        let Some(aim) = self.aim else { return false };
        let Some((ray, source, item)) = self.last_world else { return false };
        let Some(v) = &self.variation else { return false };
        if self.released.is_some()
            || self.sources.picker.is_some()
            || self.adjustment.is_some()
            || self.press.is_some()
            || source != self.sources.selected
            || self.sources.current_item(world) != Some(item)
            || aim.item != item
            || v.item != item
            || v.source != source
            || (self.draft_input.handle.is_none_or(|(it, _)| it != item)
                && self
                    .receipt
                    .as_ref()
                    .is_none_or(|r| r.cancelled || r.disputed || r.item != item || r.source != source || r.root.is_none()))
            || (mode == PlacementAdjustment::Scale && !self.scale_available(world, item))
        {
            return false;
        }
        let start = match mode {
            PlacementAdjustment::Rotation => self.current_heading(),
            PlacementAdjustment::Offset => self.current_offset(item),
            PlacementAdjustment::Scale => f32::from(aim.size),
        };
        self.adjustment = Some(Adjustment {
            mode,
            start,
            travel: 0.,
            before: self.preview_edit_state().unwrap(),
            aim,
            ray,
            source,
            surface: self.mode,
        });
        true
    }

    pub(crate) fn show_panel_guide(&mut self, guide: Guide) {
        self.draft_input.panel_dirty = self.draft_input.handle.is_some();
        self.panel_guide = self
            .draft_input
            .handle
            .map(|(_, handle)| handle)
            .or_else(|| self.visual_pose.map(|(root, _)| root))
            .map(|root| PanelGuide {
                root,
                guide,
                at: Instant::now(),
            });
    }

    fn transform_guide(&self, root: Uuid, mods: super::Mods, now: Instant) -> Option<Guide> {
        if self.press.is_some_and(|press| press.adjusting) && mods.ctrl {
            return Some(if mods.shift { Guide::UniformScale } else { Guide::Rotation });
        }
        match self.adjustment_mode() {
            Some(PlacementAdjustment::Rotation) => Some(Guide::Rotation),
            Some(PlacementAdjustment::Offset) => Some(Guide::Offset),
            Some(PlacementAdjustment::Scale) => Some(Guide::UniformScale),
            None => self.panel_guide.and_then(|panel| panel.for_preview(root, now)),
        }
    }

    pub(crate) fn adjustment_mode(&self) -> Option<PlacementAdjustment> {
        self.adjustment.map(|a| a.mode)
    }
    pub(crate) fn adjusting(&self) -> bool {
        self.adjustment.is_some()
    }
    pub(crate) fn adjustment_contact(&self) -> Option<Vec3> {
        self.adjustment.map(|a| a.aim.contact)
    }

    pub(crate) fn adjust_by(&mut self, world: &World, mode: PlacementAdjustment, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let Some(a) = &mut self.adjustment else { return };
        if a.mode != mode || self.sources.current_item(world) != Some(a.aim.item) {
            return;
        }
        let Some(v) = &mut self.variation else { return };
        a.travel += if mode == PlacementAdjustment::Rotation { dx } else { -dy };
        let value = mode.value_at(a.start, a.travel);
        match mode {
            PlacementAdjustment::Rotation if self.random_rotation => v.edits.angle = Some(value),
            PlacementAdjustment::Rotation => self.manual_heading = value,
            PlacementAdjustment::Offset => v.edits.offset = Some(value),
            PlacementAdjustment::Scale => v.edits.size = Some(value as u16),
        }
    }

    pub(crate) fn finish_adjustment(&mut self, cancel: bool) {
        let Some(a) = self.adjustment.take() else { return };
        let Some(v) = self.variation.as_mut().filter(|v| v.item == a.aim.item && v.source == a.source) else {
            return;
        };
        if cancel {
            v.edits = a.before.edits;
            self.manual_heading = a.before.manual_heading;
            return;
        }
        if a.mode == PlacementAdjustment::Offset
            && let Some(offset) = v.edits.offset.take()
        {
            self.offsets.set(a.aim.item, offset);
            self.offsets.flush();
        }
        self.finish_preview_edit(Some(a.before), None);
    }
}

fn fits(li: Option<u32>, limit: Option<u32>, allow_unknown: bool, used: i32, maximum: i32) -> bool {
    let free = maximum.saturating_sub(used);
    if used < 0 || maximum <= 0 || free <= 0 {
        return false;
    }
    match li {
        Some(cost) => cost > 0 && cost <= free as u32 && limit.is_none_or(|cap| cost <= cap),
        None => limit.is_none() && allow_unknown && free >= UNMEASURED_HEADROOM,
    }
}

fn before_resize(used: i32, r: &Receipt, cost: Option<u32>) -> i32 {
    let accounted = used.saturating_sub(cost.unwrap_or(0).min(i32::MAX as u32) as i32).max(0);
    accounted.max(r.baseline)
}

pub(super) fn measured(cost: f32) -> Option<u32> {
    // Use a conservative whole LI for an admission check.
    (cost.is_finite() && cost > 0.0 && cost < u32::MAX as f32).then(|| cost.ceil().max(1.0) as u32)
}

impl BuildTool {
    /// Scene appearances can be sampled only from a root already attributed by
    /// this tool, an owned selection with verified inventory properties, or a
    /// confirmed publication in this account's draft. These ids stay local.
    pub(crate) fn arrange_visual_source(&self, world: &World, item: Uuid) -> Option<(Uuid, Option<(Vec3, Quat)>)> {
        if let Some((id, root, size, rot)) = self.prepare_samples().find(|(id, ..)| *id == item) {
            debug_assert_eq!(id, item);
            return Some((root, Some((size, rot))));
        }
        if let Some(s) = self.object_placer.samples.get(&item)
            && world.inventory.items.get(&item).is_some_and(|row| row.asset_id == s.asset)
            && world.objects.index_of_uuid(&s.root).is_some()
        {
            return Some((s.root, Some((s.authored_size, s.authored_rotation))));
        }
        self.draft_sample_root()
            .filter(|(id, _)| *id == item)
            .map(|(_, root)| (root, self.draft_sample_authored(item)))
            .or_else(|| self.draft_known_root(item).map(|root| (root, None)))
    }

    pub(crate) fn arrange_visual_seed(&self) -> Option<Uuid> {
        self.prepare_sample()
            .map(|(item, ..)| item)
            .or_else(|| self.draft_sample_root().map(|(item, _)| item))
            .or_else(|| {
                self.object_placer
                    .receipt
                    .as_ref()
                    .filter(|r| !r.cancelled && !r.disputed && r.root.is_some())
                    .map(|r| r.item)
            })
    }

    /// Import an explicitly selected in-world reference only when full
    /// properties bind its UUID to an accessible owned inventory original.
    /// A later cost reply can fill the same sample before any placer rez.
    pub(crate) fn observe_selected_placer_sources(&mut self, world: &World) {
        let p = &mut self.object_placer;
        let now = Instant::now();
        if p.next_observation.is_some_and(|next| next > now) {
            return;
        }
        p.next_observation = Some(now + Duration::from_millis(300));
        for key in &self.selection {
            let Some(root) = world.objects.index_of(key).and_then(|i| world.objects.get(i)) else {
                continue;
            };
            if let Some(props) = self.props.get(&root.full_id) {
                p.observe_visual_reference(
                    world,
                    root,
                    props,
                    self.costs.objects.get(&root.full_id).and_then(|c| measured(c.linked_set)),
                );
            }
        }
    }

    pub(in crate::build) fn remember_eyedropper_visual(&mut self, world: &World, root: Uuid) {
        if let Some(o) = world.objects.index_of_uuid(&root).and_then(|i| world.objects.get(i))
            && let Some(props) = self.props.get(&root)
        {
            self.object_placer.observe_visual_reference(
                world,
                o,
                props,
                self.costs.objects.get(&root).and_then(|c| measured(c.linked_set)),
            );
        }
    }
    /// The offline workshop creates its two reference objects with the
    /// native rez command and immediately asks that same simulator for
    /// full properties and cost. Its ledger proves the pristine source.
    pub(crate) fn trust_demo_placer_rez(&mut self, world: &World, sim: &super::demo_sim::DemoSim, item: Uuid, id: Uuid) -> bool {
        if !sim.pristine_placer_rez(id, item) || super::object_placer_source::object(&world.inventory, item) != Some(item) {
            return false;
        }
        let Some(root) = world.objects.index_of_uuid(&id).and_then(|i| world.objects.get(i)) else {
            return false;
        };
        let Some(props) = self.props.get(&id) else { return false };
        let Some(cost) = self.costs.objects.get(&id).and_then(|c| measured(c.linked_set)) else {
            return false;
        };
        if root.parent_id != 0 || !props.full || props.object_id != id || props.owner_id != world.agent_id || props.item_id != item {
            return false;
        }
        self.object_placer.samples.insert(
            item,
            Sample {
                asset: world.inventory.items[&item].asset_id,
                root: id,
                authored_rotation: root.rotation,
                authored_size: root.scale,
                fresh_rez: true,
                prepared_scale: None,
                quotes: BTreeMap::from([(dimension_key(root.scale), cost)]),
                shown_size: root.scale,
            },
        );
        true
    }
    pub(crate) fn placer_receipt_budget(&self) -> Option<(i32, Option<u32>)> {
        let r = self.object_placer.receipt.as_ref().filter(|r| !r.cancelled)?;
        let cost = r
            .root
            .filter(|_| r.awaiting_size.is_none())
            .and_then(|id| self.costs.objects.get(&id))
            .and_then(|c| measured(c.linked_set))
            .or(r.confirmed_cost);
        // The same copy can be drawn over another capacity pool while still
        // charged to its source. A destination that already includes the copy
        // (same region and landowner) must count it only once.
        let budget = &self.object_placer.parcel;
        let (parcel, pool) = budget.display_parcel()?;
        if let Some(transfer) = r.transfer.filter(|t| t.pool == pool) {
            return Some((transfer.before, Some(transfer.cost)));
        }
        if (parcel, pool) != (r.origin_parcel, r.origin_pool) {
            let (used, _) = budget.display_reading()?;
            let before = if pool == r.origin_pool {
                before_resize(used, r, cost)
            } else {
                used
            };
            // The simulator may still hold the original dimensions. A previously
            // measured size is exact for this projection. An unmeasured size
            // keeps the +… indication until measured on the staging parcel.
            let prospective = self
                .object_placer
                .aim
                .filter(|a| a.item == r.item)
                .and_then(|a| self.object_placer.samples.get(&a.item).map(|p| (a.dimensions(p.authored_size), p)))
                .map_or(
                    cost,
                    |(size, p)| if same_dimensions(size, p.shown_size) { cost } else { p.quote(size) },
                );
            return Some((before, prospective));
        }
        let before = r
            .settled_used
            .zip(cost)
            .map(|(used, cost)| used.saturating_sub(cost.min(i32::MAX as u32) as i32).max(0))
            .unwrap_or(r.baseline)
            .max(r.baseline);
        Some((before, cost))
    }

    /// Desired scene-space root matrix for drawing this live simulator object between network updates.
    pub(crate) fn placer_visual_pose(&self, world: &World) -> Option<(usize, Mat4)> {
        let r = self.object_placer.receipt.as_ref()?;
        let (id, pose) = self.object_placer.visual_pose?;
        if r.cancelled || r.root != Some(id) {
            return None;
        }
        Some((Self::preview_index(world, r)?, pose))
    }

    pub(crate) fn take_committed_placer_pose(&mut self, world: &World) -> Option<(usize, Mat4)> {
        let (id, handle, pose) = self.object_placer.committed_pose.take()?;
        let index = world.objects.index_of_uuid(&id)?;
        let object = world.objects.get(index)?;
        (object.full_id == id && object.parent_id == 0 && object.key.region == handle).then_some((index, pose))
    }

    /// A pending, uniquely matched birth may skip the arrival animation as it
    /// loads. Only the attributed, active copy receives a placement highlight.
    pub(crate) fn placer_appearance(&self, highlights: bool) -> Option<(Uuid, bool)> {
        let r = self.object_placer.receipt.as_ref()?;
        if r.disputed {
            return None;
        }
        let id = self.object_placer.excluded_root()?;
        Some((
            id,
            highlights && self.open && self.tool == Tool::ObjectPlacer && !r.cancelled && r.root == Some(id),
        ))
    }

    pub(crate) fn staged_placer_root(&self) -> Option<Uuid> {
        self.staged_placer_roots().next()
    }

    pub(crate) fn staged_placer_roots(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.object_placer
            .excluded_root()
            .into_iter()
            .chain(self.preparation.cache_root_ids())
    }

    pub(super) fn staged_root_indices(&self, world: &World) -> super::placer_surface::StagedRoots {
        let mut indices = self.staged_placer_roots().filter_map(|id| world.objects.index_of_uuid(&id));
        super::placer_surface::StagedRoots(std::array::from_fn(|_| indices.next()))
    }

    pub(crate) fn placer_cleanup_pending(&self) -> bool {
        self.preparing_previews() || self.object_placer.receipt.is_some() || self.object_placer.history.replay_receipt().is_some()
    }

    pub(crate) fn cancel_placer_for_exit(&mut self, world: &World) {
        self.cancel_placer_for_exit_at(world, Instant::now());
    }

    fn cancel_placer_for_exit_at(&mut self, world: &World, now: Instant) {
        self.cancel_draft_preparation(world);
        self.object_placer.exit_tool();
        self.update_placer_receipt(world, now);
        self.advance_placement_history(world, &BuildSettings::default(), now);
    }

    pub(crate) fn placer_waiting_for_identity(&self) -> bool {
        self.prepare_waits_for_identity()
            || self.draft_waiting_for_identity()
            || self
                .object_placer
                .receipt
                .as_ref()
                .is_some_and(|r| r.root.is_none() && !r.disputed && self.object_placer.retry_on_click.is_none())
    }

    pub(crate) fn external_placement_rez(&mut self, single: Option<RegionHandle>) {
        let now = Instant::now();
        let isolated = self.object_placer.next_preview.is_none_or(|until| now >= until);
        self.another_rez_started();
        self.object_placer.foreign_single = single.filter(|_| isolated).map(|region| (region, now));
    }

    fn another_rez_started(&mut self) {
        self.dispute_prepare_identity();
        self.interrupt_draft_identity();
        self.object_placer.history.external_rez();
        self.object_placer.foreign_single = None;
        self.object_placer.next_preview = Some(Instant::now() + REPLY_TIMEOUT);
        if let Some(r) = self.object_placer.receipt.as_mut() {
            r.cancelled = true;
            if r.root.is_none() {
                r.disputed = true;
                self.status = aurora_i18n::tr!("placer-waiting-other").into();
            }
        }
    }

    /// Keep listening for a late, uniquely attributable creation while idle.
    /// Starting a new attempt requires a normal click after the reply window,
    /// or an explicitly different asset. Never resend a lost rez every frame.
    fn wait_for_placer_retry(&mut self, r: &Receipt) {
        self.object_placer.locked = None;
        let failed = Some((r.source, r.item, r.handle, r.aim.contact));
        if self.object_placer.retry_on_click != failed {
            self.object_placer.released = None;
            self.object_placer.press = None;
            self.object_placer.visual_pose = None;
            self.object_placer.parcel.invalidate();
        }
        self.object_placer.retry_on_click = failed;
        self.status = aurora_i18n::tr!("placer-retry-on-click").into();
    }

    pub(crate) fn placer_down(&mut self, world: &World, cursor: (f32, f32), mods: super::Mods) {
        self.object_placer.release_capture();
        if self.object_placer.history.busy() || self.object_placer.released.is_some() || self.object_placer.adjusting() {
            return;
        }
        if !self.open || self.tool != Tool::ObjectPlacer || mods.alt {
            return;
        }
        let p = &mut self.object_placer;
        if let Some(r) = p.receipt.as_ref()
            && let Some(t) = r.transfer
        {
            // No automatic repeat after a refusal or lost reply. A new click
            // may retry if this UUID still has its previous source position.
            let retry = !t.detached
                && r.source == p.sources.selected
                && Instant::now().saturating_duration_since(t.sent) >= REPLY_TIMEOUT
                && Self::preview_index(world, r).and_then(|i| world.objects.get(i)).is_some_and(|o| {
                    !world.objects.awaiting_transform(o.key)
                        && (o.position.abs_diff_eq(t.source_position, 0.01)
                            || r.last_pose.is_some_and(|(at, _, _, _)| at.abs_diff_eq(o.position, 0.01)))
                });
            if !retry {
                return;
            }
            p.receipt.as_mut().unwrap().transfer = None;
            p.released = None;
        }
        if p.retry_on_click.is_some() {
            if p.receipt.as_ref().is_some_and(|r| r.root.is_some()) {
                return; // Exact-UUID cleanup is still outstanding.
            }
            p.receipt = None;
            p.retry_on_click = None;
            p.parcel.invalidate();
            self.status.clear();
            return;
        }
        // A pending simulator birth has no visible, attributable object to confirm.
        // Its eventual reply must never replay a click made while the preview was absent.
        if let Some(id) = self.object_placer.sources.current_item(world)
            && self.object_placer.receipt.as_ref().is_some_and(|r| {
                !r.cancelled
                    && !r.disputed
                    && r.item == id
                    && r.root.is_some_and(|root| {
                        self.object_placer.visual_pose.is_some_and(|(visible, _)| visible == root)
                            && world.objects.index_of_uuid(&root).is_some()
                    })
            })
            && self.object_placer.aim.is_some_and(|aim| aim.item == id)
        {
            self.object_placer.press = Some(Press {
                item: id,
                down: cursor,
                last: cursor,
                aim: cursor,
                at: Instant::now(),
                yaw: 0.0,
                adjusting: false,
                stretch: 0.,
            });
        } else {
            let p = &self.object_placer;
            self.status = if p.sources.current_item(world).is_none() {
                if p.sources.loading {
                    aurora_i18n::tr!("placer-pack-loading")
                } else if p.sources.selected.is_none() {
                    aurora_i18n::tr!("placer-choose")
                } else if p.sources.candidates.is_empty() {
                    aurora_i18n::tr!("placer-no-pack-object")
                } else {
                    aurora_i18n::tr!("placer-no-eligible-member")
                }
            } else if !world.rlva_can_rez(None) {
                aurora_i18n::tr!("debug-settings-rlva-locked")
            } else if p.receipt.as_ref().is_some_and(|r| !r.cancelled && !r.disputed && r.root.is_none()) {
                aurora_i18n::tr!("placer-waiting-rez")
            } else if p.mode == SurfaceMode::Navmesh {
                p.parcel.nav_status().unwrap_or(aurora_i18n::tr!("placer-nav-unavailable"))
            } else {
                aurora_i18n::tr!("placer-no-hit")
            }
            .into();
        }
    }

    fn apply_placer_gate(&self, world: &World, item: Uuid, now: Instant) -> bool {
        let p = &self.object_placer;
        p.parcel.rez_allowed(world, now)
            && p.parcel.admission(now).is_some_and(|(used, max)| {
                // The simulator first rezzes the original. Both its cost and the
                // proposed resize must pass, including any brief intermediate cost.
                let original = p
                    .samples
                    .get(&item)
                    .filter(|s| s.fresh_rez)
                    .and_then(|sample| sample.quote(sample.authored_size));
                fits(original, p.max_li, p.allow_unmeasured, used, max)
                    && fits(p.admission_estimate(item), p.max_li, p.allow_unmeasured, used, max)
            })
    }

    pub(crate) fn placer_hover(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: (f32, f32),
        mods: super::Mods,
        inactive: bool,
    ) {
        self.placer_hover_target(world, s, scene, cursor, mods, inactive, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn placer_hover_target(
        &mut self,
        world: &World,
        s: &BuildSettings,
        scene: Option<&Scene>,
        cursor: (f32, f32),
        mods: super::Mods,
        inactive: bool,
        batch: Option<(Vec3, Instant)>,
    ) {
        if self.object_placer.history.busy() {
            return;
        }
        let now = batch.map_or_else(Instant::now, |(_, now)| now);
        let batch = batch.map(|(point, _)| point);
        let Some(scene) = scene else {
            self.object_placer.leave();
            return;
        };
        let excluded = self.staged_root_indices(world);
        let p = &mut self.object_placer;
        if let Some(transfer) = p.receipt.as_ref().and_then(|r| r.transfer) {
            // The confirmed click is in flight. Keep its world contact and
            // counters while the cursor or camera travel elsewhere.
            if let Some(cmd) = p.parcel.track(world, Some(transfer.aim.root), now) {
                self.send(cmd);
            }
            return;
        }
        if p.world_menu_paused {
            p.pause_for_world_menu();
            return;
        }
        p.aim = None;
        if p.locked.is_some_and(|lock| !p.lock_matches(world, lock)) {
            p.locked = None;
            p.release_capture();
        }
        if mods.alt {
            p.finish_adjustment(true);
            p.suspend_pointer();
            return;
        }
        if let Some(pin) = p.released
            && (now.saturating_duration_since(pin.at) >= REPLY_TIMEOUT
                || pin.source != p.sources.selected
                || p.mode != pin.mode
                || p.sources.picker.is_some()
                || p.sources.current_item(world).is_some_and(|item| item != pin.aim.item)
                || p.receipt.as_ref().is_some_and(|r| r.cancelled || r.disputed)
                || pin.request.is_some_and(|sent| p.receipt.as_ref().is_none_or(|r| r.sent_at != sent)))
        {
            p.released = None;
            self.status = aurora_i18n::tr!("placer-click-again").into();
        }
        if p.adjustment.is_some_and(|a| {
            p.sources.current_item(world) != Some(a.aim.item)
                || p.sources.selected != a.source
                || p.mode != a.surface
                || p.sources.picker.is_some()
                || mods.alt
                || a.aim.support.is_some_and(|support| world.objects.index_of_uuid(&support).is_none())
        }) {
            p.finish_adjustment(true);
        }
        let adjustment = p.adjustment;
        let pinned = p.released;
        let locked = p.locked;
        if inactive && locked.is_some() {
            // A press over the world cannot become a placement by using a menu.
            p.release_capture();
        }
        let previous_ray = if let Some(point) = batch {
            Some((point + Vec3::Z * 0.3, Vec3::NEG_Z))
        } else if let Some(pin) = pinned {
            Some(pin.ray)
        } else if let Some(anchor) = locked {
            Some(anchor.ray)
        } else if let Some(a) = adjustment {
            Some(a.ray)
        } else if inactive && !mods.alt && p.sources.picker.is_none() {
            // Read live panel controls against the last world ray. Panel pixels
            // never become a target or continue a captured world drag.
            p.release_capture();
            p.last_world.and_then(|(ray, source, item)| {
                let next = p.sources.current_item(world)?;
                (p.receipt.is_some() || p.ui_replacement || p.sources.selected != source || next != item).then_some(ray)
            })
        } else {
            None
        };
        if inactive && previous_ray.is_none() {
            // Keep displaying a still-fresh last aimed parcel while the
            // resident reads the controls. A release always picks again.
            p.suspend_pointer();
            return;
        }
        if !world.rlva_can_rez(None) {
            p.leave();
            return;
        }
        if p.press
            .as_mut()
            .is_some_and(|press| !press.update(cursor, self.cam.ppp, mods.ctrl, mods.shift, now))
        {
            p.release_capture();
        }
        let (cursor, manual_yaw) = p
            .press
            .filter(|press| press.adjusting)
            .map_or((cursor, 0.0), |press| (press.aim, press.yaw));
        if p.sources.selected.is_none() || p.sources.picker.is_some() {
            p.suspend_pointer();
            return;
        }
        // MaxSelectDistance is measured from the avatar, not an orbiting camera.
        let ray = previous_ray.unwrap_or_else(|| self.placement_aim.ray(&self.cam, cursor));
        let far = s.select_limit().map_or(512., |limit| ray.0.distance(world.agent.position) + limit);
        let hit = if let Some(anchor) = locked {
            let target = anchor.support.and_then(|id| world.objects.index_of_uuid(&id));
            if anchor.mode == SurfaceMode::Navmesh {
                // Keep checking the bridge at the original world ray, even
                // after an orbit or a long conversation outlasts the nav cache.
                let sample = p
                    .parcel
                    .pick(world, scene, anchor.ray, far, p.mode, &mut p.candidates, now, excluded);
                if sample.is_none()
                    || (p.parcel.surface_confirmed()
                        && sample.is_some_and(|hit| {
                            hit.target != target || hit.point.distance(anchor.point) > 0.035 || hit.normal.dot(anchor.normal) < 0.98
                        }))
                {
                    p.release_capture();
                    p.released = None;
                    self.status = aurora_i18n::tr!("placer-nav-unavailable").into();
                    return;
                }
                // An expired bridge sample is predicted while it refreshes.
                // The normal commit path waits for confirmation at this contact.
            }
            Some(super::placer_surface::SurfaceHit {
                point: anchor.point,
                normal: anchor.normal,
                target,
            })
        } else if let Some(a) = adjustment {
            Some(super::placer_surface::SurfaceHit {
                point: a.aim.contact,
                normal: a.aim.normal,
                target: a.aim.support.and_then(|id| world.objects.index_of_uuid(&id)),
            })
        } else {
            p.parcel
                .pick(world, scene, ray, far, p.mode.exact(), &mut p.candidates, now, excluded)
        };
        if p.parcel.surface_rejected() {
            p.released = None;
            self.status = aurora_i18n::tr!("placer-nav-unavailable").into();
            self.park_cross_parcel_preview(world);
            return;
        }
        let Some(hit) = hit else {
            if let Some(cmd) = p.parcel.track(world, None, now) {
                self.send(cmd);
            }
            self.park_cross_parcel_preview(world);
            return;
        };
        if batch.is_some_and(|point| hit.point.distance_squared(point) > 0.06 * 0.06) {
            self.status = aurora_i18n::tr!("arrange-batch-unavailable").into();
            return;
        }
        let n = hit.normal.normalize_or(Vec3::Z);
        let axis = placement_axis(p.follow_slope, n);
        let Some((id, item)) = p
            .sources
            .current_item(world)
            .and_then(|id| world.inventory.items.get(&id).map(|item| (id, item)))
        else {
            // The destination is still meaningful while a pack loads, is empty
            // or has no eligible members on the previous parcel.
            p.release_capture();
            let point = hit.point;
            let visible = world.rlva_can_place_at(point) && s.select_limit().is_none_or(|d| point.distance(world.agent.position) <= d);
            if let Some(cmd) = p.parcel.track(world, visible.then_some(point), now) {
                self.send(cmd);
            }
            return;
        };
        let Some(saved_offset) = p.prepare_offset(id) else { return };
        let heading = p.sample_angle(id) + manual_yaw;
        let offset = pinned.map_or(saved_offset, |pin| pin.offset);
        let tilt = if p.follow_slope {
            Quat::from_rotation_arc(Vec3::Z, n)
        } else {
            Quat::IDENTITY
        };
        let turn = pinned.map_or_else(|| tilt * Quat::from_rotation_z(heading), |pin| pin.aim.turn);
        if p.samples.get(&id).is_some_and(|profile| profile.asset != item.asset_id) {
            p.samples.remove(&id);
        }
        let mut aim = Aim {
            support: hit.target.and_then(|i| world.objects.get(i).map(|o| o.full_id)),
            contact: hit.point,
            normal: n,
            root: hit.point + axis * offset,
            item: id,
            turn,
            rotation: None,
            size: ORIGINAL,
            axes: AxisEdits::default(),
        };
        // Sample ahead of identity, so a delayed rez or scale echo cannot reroll
        // the preview. Only an identified, modifiable single root may be resized.
        let chosen = p.sample_size(id);
        let identified = p
            .receipt
            .as_ref()
            .filter(|r| r.item == id && !r.cancelled)
            .and_then(|r| r.root)
            .is_some();
        if !identified || p.scale_available(world, id) {
            aim.size = chosen;
            aim.axes = p.effective_axes(Some(id));
            if let Some(press) = p.press.filter(|p| p.adjusting && p.stretch.abs() >= 2.) {
                aim.size =
                    (f32::from(chosen) + press.stretch.round()).clamp(f32::from(MIN_SCALE_PERCENT), f32::from(MAX_SCALE_PERCENT)) as u16;
            }
        }
        if let Some(pin) = pinned
            && (!identified || p.scale_available(world, id))
        {
            aim.size = pin.aim.size;
            aim.axes = pin.aim.axes;
        }
        if let Some(profile) = p.samples.get(&id).filter(|p| p.fresh_rez)
            && let Some(i) = world.objects.index_of_uuid(&profile.root)
            && let Some(o) = world.objects.get(i)
            && o.parent_id == 0
        {
            let desired = (turn * profile.authored_rotation).normalize();
            // A Linden plant's origin is planted at the surface. Its editing
            // box does not describe its trunk or terrain-draped blades.
            if o.pcode == aurora_prim::params::LL_PCODE_LEGACY_TREE {
                aim.rotation = Some(desired);
            } else if o.pcode == aurora_prim::params::LL_PCODE_LEGACY_GRASS {
                aim.rotation = Some(profile.authored_rotation);
            } else if let Some((origin, rot, _)) = Scene::object_transform(world, i, now, 0)
                && let Some(bounds) = bounds_of(world, &[o.key], false, now)
            {
                // Scale echoes and relative-motion interpolation can lag the
                // preview. Use the dimensions actually present in these bounds.
                let single = world.objects.children_of(&o.key).is_empty();
                let intended = aim.dimensions(profile.authored_size);
                let resized = super::Bounds {
                    half: if single { intended * 0.5 } else { bounds.half },
                    ..bounds
                };
                let landing = place::landing(&resized, hit.point + axis * offset, n, (desired * rot.inverse()).normalize(), 0.);
                // A single prim's oriented box is centred on its root. A
                // linked assembly keeps the authored root-to-bounds offset.
                aim.root = landing.apply(if single { bounds.center } else { origin });
                aim.rotation = Some(desired);
            }
        }
        if p.mode == SurfaceMode::Stable || (p.mode == SurfaceMode::Terrain && p.stable_terrain) {
            let (authored, original) = scene
                .arrange_template_pose(world, id)
                .map(|(r, s, ..)| (r, s))
                .or_else(|| p.samples.get(&id).map(|s| (s.authored_rotation, s.authored_size)))
                .unwrap_or((Quat::IDENTITY, Vec3::ONE));
            let size = aim.dimensions(original);
            let shape = super::placer_surface::SupportAsset {
                root_on_surface: aim.root - axis * offset,
                item: id,
                authored,
                rotation: aim.rotation.unwrap_or(turn * authored),
                scale: size / original,
                size,
            };
            p.base_surfaces.sample_roots = excluded;
            if !p.base_surfaces.supports_asset(world, scene, hit, shape, p.max_slope_degrees) {
                p.aim = None;
                self.park_cross_parcel_preview(world);
                return;
            }
        }
        if !world.rlva_can_place_at(aim.root) || s.select_limit().is_some_and(|d| aim.root.distance(world.agent.position) > d) {
            self.park_cross_parcel_preview(world);
            return;
        }
        // A batch may not issue a cross-parcel transfer if a saved offset
        // makes the final root fall outside the approved contact's parcel.
        if batch.is_some() && p.parcel.contains(world, aim.root, now) != Some(true) {
            self.status = aurora_i18n::tr!("arrange-batch-unavailable").into();
            return;
        }
        let command = p.parcel.track(world, Some(aim.root), now);
        p.last_world = Some((ray, p.sources.selected, id));
        p.ui_replacement = pinned.is_none() && previous_ray.is_some();
        p.aim = Some(aim);
        self.placement_aim.contact = Some(aim.contact);
        if let Some(cmd) = command {
            self.send(cmd);
        }
        self.stage_at_aim(world, s, aim, now);
        if let Some(pin) = pinned
            && self.object_placer.parcel.surface_confirmed()
        {
            if aim.support != pin.aim.support || aim.contact.distance(pin.aim.contact) > 1.5 {
                self.object_placer.released = None;
                self.status = aurora_i18n::tr!("placer-click-again").into();
            } else if self.follow_preview(world, aim, now, true) {
                self.keep_placer_copy(world, aim, now);
            } else if !self.placer_needs_confirmation(world, aim, now) {
                self.object_placer.released = None;
            }
        }
    }

    fn park_cross_parcel_preview(&mut self, world: &World) {
        let p = &mut self.object_placer;
        let Some(r) = p.receipt.as_mut().filter(|r| r.foreign_visual && r.transfer.is_none()) else {
            return;
        };
        r.foreign_visual = false;
        p.legal_pose = false;
        p.visual_pose = Self::preview_index(world, r).and_then(|i| {
            let o = world.objects.get(i)?;
            let off = world.region_offset(r.handle)?;
            let (pos, rot, scale) = r.last_pose.map_or((o.position, o.rotation, o.scale), |(p, r, s, _)| (p, r, s));
            Some((o.full_id, Mat4::from_scale_rotation_translation(scale, rot, pos + off)))
        });
    }

    fn stage_at_aim(&mut self, world: &World, s: &BuildSettings, aim: Aim, now: Instant) {
        let Some((handle, _)) = Self::region_at(world, aim.root) else {
            self.park_cross_parcel_preview(world);
            return;
        };
        let p = &mut self.object_placer;
        if let Some((source, item, _, _)) = p.retry_on_click {
            if (source, item) == (p.sources.selected, aim.item) {
                return;
            }
            if p.receipt.as_ref().is_some_and(|r| r.root.is_some()) {
                return;
            }
            p.retry_on_click = None;
            p.receipt = None;
            p.parcel.invalidate();
            self.status.clear();
        }
        if self.object_placer.next_preview.is_some_and(|until| now >= until) {
            self.object_placer.next_preview = None;
            self.object_placer.foreign_single = None;
        }
        // A single isolated shape or inventory copy has finished its creation
        // once its viewer-directed birth has arrived. Do not impose a timeout
        // on the ordinary workflow of switching from Create to placement.
        if let Some((region, sent)) = self.object_placer.foreign_single
            && self.new_defaults_pending == 0
            && world.objects.iter().any(|(_, o)| {
                o.key.region == region && o.parent_id == 0 && !o.is_client_preview() && o.created_selected.is_some_and(|seen| seen >= sent)
            })
        {
            self.object_placer.foreign_single = None;
            self.object_placer.next_preview = None;
            self.pending_create = None;
        }
        let p = &self.object_placer;
        if !self.open || self.tool != Tool::ObjectPlacer || p.sources.current_item(world) != Some(aim.item) {
            return;
        }
        if p.receipt.is_some() {
            self.object_placer.legal_pose = self.follow_preview(world, aim, now, false);
            if !self.object_placer.legal_pose {
                self.park_cross_parcel_preview(world);
            }
        } else if p.next_preview.is_none_or(|t| now >= t) && self.pending_create.is_none() && p.parcel.admission(now).is_some() {
            let spawn = if p.parcel.surface_confirmed() {
                aim
            } else {
                let Some(hit) = p.parcel.confirmed_surface() else { return };
                let support = hit.target.and_then(|i| world.objects.get(i).map(|o| o.full_id));
                let point = aim.root + hit.point - aim.contact;
                if support != aim.support
                    || Self::region_at(world, point).map(|v| v.0) != Some(handle)
                    || p.parcel.contains(world, point, now) != Some(true)
                    || !world.rlva_can_place_at(point)
                    || s.select_limit().is_some_and(|limit| point.distance(world.agent.position) > limit)
                {
                    return;
                }
                Aim {
                    contact: hit.point,
                    root: point,
                    normal: hit.normal,
                    support,
                    ..aim
                }
            };
            self.request_preview(world, s, spawn, handle, now);
        } else if p.next_preview.is_some_and(|until| now < until) || self.pending_create.is_some() {
            self.status = aurora_i18n::tr!("placer-waiting-other").into();
        }
    }

    pub(super) fn placer_up(&mut self, world: &World, s: &BuildSettings, scene: Option<&Scene>, cursor: (f32, f32), mods: super::Mods) {
        if !self.open || mods.alt {
            self.object_placer.release_capture();
            return;
        }
        self.placer_hover(world, s, scene, cursor, mods, false);
        self.commit_placer_press(world, Instant::now());
    }

    fn commit_placer_press(&mut self, world: &World, now: Instant) {
        let Some(press) = self.object_placer.press.take() else { return };
        let Some(aim) = self.object_placer.aim.filter(|a| a.item == press.item) else {
            return;
        };
        let p = &self.object_placer;
        if !self.open || self.tool != Tool::ObjectPlacer || p.sources.current_item(world) != Some(aim.item) {
            return;
        }
        if press.adjusting && press.yaw != 0. {
            let heading = (p.current_heading() + press.yaw.to_degrees()).rem_euclid(360.);
            self.object_placer.set_current_heading(heading);
        }
        if self.follow_preview(world, aim, now, true) {
            self.keep_placer_copy(world, aim, now);
            return;
        }
        // A release may itself have sent the final resize. Preserve its target
        // while the echo and the resulting parcel measurement are outstanding.
        let p = &self.object_placer;
        if p.retry_on_click.is_none()
            && p.receipt.as_ref().is_none_or(|r| r.transfer.is_none())
            && p.receipt
                .as_ref()
                .is_none_or(|r| !r.cancelled && !r.disputed && r.item == aim.item && r.source == p.sources.selected)
            && let Some((ray, source, id)) = p.last_world
            && id == aim.item
            && source == p.sources.selected
            && self.placer_needs_confirmation(world, aim, now)
        {
            self.object_placer.released = Some(ReleasedPose {
                ray,
                aim,
                source,
                request: p.receipt.as_ref().map(|r| r.sent_at),
                mode: p.mode,
                at: now,
                offset: p.current_offset(aim.item),
            });
        }
    }

    /// A click can wait for missing data. A known refusal or unreachable
    /// region releases the pointer so moving back immediately resumes placement.
    fn placer_needs_confirmation(&self, world: &World, aim: Aim, now: Instant) -> bool {
        let p = &self.object_placer;
        let r = p.receipt.as_ref();
        if r.is_some_and(|r| r.transfer.is_some() || Self::region_at(world, aim.root).is_none_or(|(h, _)| h != r.handle))
            || p.parcel.build_right(world, now) == crate::world::land::BuildRight::Denied
            || p.parcel.contains(world, aim.contact, now) == Some(false)
        {
            return false;
        }
        if !p.parcel.surface_confirmed() || p.parcel.admission(now).is_none() {
            return true;
        }
        let Some(r) = r else { return false };
        let Some(id) = r.root else { return true };
        let crossing = p.parcel.parcel_id(now) != Some(r.origin_parcel);
        if crossing
            && self
                .props
                .get(&id)
                .is_some_and(|props| !p.parcel.entry_allowed(world, props.group_id, now))
        {
            return false;
        }
        r.awaiting_size.is_some()
            || ((crossing || p.max_li.is_some())
                && self
                    .costs
                    .objects
                    .get(&id)
                    .and_then(|c| measured(c.linked_set))
                    .or(r.confirmed_cost)
                    .is_none())
    }

    fn keep_placer_copy(&mut self, world: &World, aim: Aim, now: Instant) {
        self.keep_placer_copy_after_observation(world, aim, now, None);
    }

    fn keep_placer_copy_after_observation(&mut self, world: &World, aim: Aim, now: Instant, identified_at: Option<Instant>) {
        self.object_placer.locked = None;
        self.object_placer.released = None;
        // This UUID is already in the world. Relinquishing it is the commit.
        let r = self.object_placer.receipt.take().unwrap();
        self.object_placer.committed_pose = self
            .object_placer
            .visual_pose
            .filter(|(id, _)| Some(*id) == r.root)
            .map(|(id, pose)| (id, r.handle, pose));
        let cost = r.transfer.map(|t| t.cost).or_else(|| {
            r.root
                .and_then(|id| self.costs.objects.get(&id))
                .and_then(|cost| measured(cost.linked_set))
                .or(r.confirmed_cost)
                .or_else(|| {
                    let sample = self.object_placer.samples.get(&aim.item)?;
                    sample.quote(aim.dimensions(sample.authored_size))
                })
        });
        if let Some(entry) = history::Snapshot::from_commit(world, &self.object_placer, &r, aim, cost) {
            self.object_placer.history.placed(entry, now);
        }
        let reserve = cost.map_or(UNMEASURED_HEADROOM, |li| li.min(i32::MAX as u32) as i32);
        if let Some(t) = r.transfer {
            self.object_placer
                .parcel
                .record_pool_commit(t.pool, t.before.saturating_add(reserve), now);
        } else {
            let minimum = r.baseline.saturating_add(reserve).max(r.settled_used.unwrap_or_default());
            let accounted = identified_at.is_some_and(|at| {
                self.object_placer
                    .parcel
                    .observed_publication(r.origin_pool, r.origin_parcel, minimum, at, now)
            });
            if !accounted && r.publication_reserve.is_some_and(|quoted| reserve <= quoted) {
                self.object_placer.parcel.reserve_publication(r.origin_pool, minimum, now);
            } else if !accounted {
                self.object_placer.parcel.record_commit(minimum, now);
            }
        }
        if r.transfer.is_some_and(|t| t.detached) || r.source != self.object_placer.sources.selected {
            self.status.clear();
            return;
        }
        // A Line/Brush reuses the visible asset unless its user explicitly
        // enabled random pack members. Direct retains its pack browsing order.
        if self.arrange_batch.is_none() || self.object_placer.sources.random {
            self.object_placer.sources.placed_if_current(world, aim.item);
        }
        let p = &mut self.object_placer;
        let angle = p.current_heading().to_radians();
        p.variation = None;
        p.adjustment = None;
        p.previous_variation = Some((angle, aim.size));
        self.status.clear();
    }

    fn request_preview(&mut self, world: &World, s: &BuildSettings, aim: Aim, handle: RegionHandle, now: Instant) {
        self.request_placement_birth(world, s, aim, handle, now, PlacementBirth::PickedSurface);
    }

    fn request_placement_birth(
        &mut self,
        world: &World,
        s: &BuildSettings,
        aim: Aim,
        handle: RegionHandle,
        now: Instant,
        birth: PlacementBirth,
    ) {
        if self.preparing_previews() {
            return;
        }
        self.send_placement_birth(world, s, aim, handle, now, birth, None);
    }

    // Each cache or publication request owns its receipt. Both schedulers
    // check identity conflicts and outstanding LI before the shared parcel
    // and inventory permission checks below.
    fn send_placement_birth(
        &mut self,
        world: &World,
        s: &BuildSettings,
        aim: Aim,
        handle: RegionHandle,
        now: Instant,
        birth: PlacementBirth,
        publication_peak: Option<i32>,
    ) {
        let id = aim.item;
        let p = &self.object_placer;
        if !p.parcel.rez_allowed(world, now) {
            // The footer reports a confirmed denial for the current destination.
            self.status.clear();
            return;
        }
        if p.parcel.contains(world, aim.contact, now) != Some(true) {
            self.status = aurora_i18n::tr!("placer-crosses-parcel").into();
            return;
        }
        if !self.apply_placer_gate(world, id, now) {
            let unknown = p.admission_estimate(id).is_none()
                || p.samples
                    .get(&id)
                    .is_none_or(|s| !s.fresh_rez || s.quote(s.authored_size).is_none());
            self.status = if unknown && (p.max_li.is_some() || !p.allow_unmeasured) {
                aurora_i18n::tr!("placer-needs-quote")
            } else if unknown {
                aurora_i18n::tr!("placer-needs-room")
            } else {
                aurora_i18n::tr!("placer-over-limit")
            }
            .into();
            return;
        }
        let target = aim.support.and_then(|uuid| world.objects.index_of_uuid(&uuid));
        if aim.support.is_some() && target.is_none() {
            self.status = aurora_i18n::tr!("placer-no-hit").into();
            return;
        }
        // Give the sim the actual picked face, as for a native inventory drop.
        // The initial contact and any exact subsequent root adjustment belong to the same parcel.
        let ray_start = match birth {
            PlacementBirth::ObjectSurface { ray_start, .. } => ray_start,
            PlacementBirth::AtPosition | PlacementBirth::Terrain => aim.contact,
            PlacementBirth::PickedSurface | PlacementBirth::Duplicate(_) => self.cam.eye,
        };
        let Some(BuildCmd::RezInventory(mut rez)) = crate::app::inventory_drag::placer_request(world, id, ray_start, (aim.contact, target))
        else {
            self.status = aurora_i18n::tr!("placer-not-rezzable").into();
            return;
        };
        let copy_birth = match birth {
            // The fixed-position path has equal endpoints, as in nested contents permissions.
            PlacementBirth::PickedSurface | PlacementBirth::AtPosition | PlacementBirth::ObjectSurface { .. } => None,
            PlacementBirth::Terrain => {
                // A short vertical segment straddles the received terrain surface
                // regardless of camera angle, even with the camera below the land.
                rez.ray_start = rez.ray_end + Vec3::Z;
                rez.ray_end -= Vec3::Z * 0.5;
                None
            }
            PlacementBirth::Duplicate(copy) => Some(copy),
        };
        let asset = world.inventory.items[&id].asset_id;
        let (Some((baseline, maximum)), Some(origin_pool), Some(origin_parcel)) =
            (p.parcel.admission(now), p.parcel.owner_pool(now), p.parcel.parcel_id(now))
        else {
            return;
        };
        let publication_reserve = publication_peak.filter(|cost| {
            p.max_li.is_none()
                && p.parcel.fresh_for_publication(now)
                && maximum.saturating_sub(baseline) >= cost.saturating_add(UNMEASURED_HEADROOM)
        });
        let old = world
            .objects
            .iter()
            .filter(|(_, o)| o.key.region == handle)
            .map(|(_, o)| o.full_id)
            .collect();
        self.object_placer.history.forget_unconfirmed_late_birth();
        self.forget_new_defaults();
        self.pending_create = None;
        let sent_at = Instant::now();
        if let Some(pin) = self.object_placer.released.as_mut() {
            pin.request = Some(sent_at);
        }
        self.object_placer.receipt = Some(Receipt {
            item: id,
            agent: world.agent_id,
            asset,
            handle,
            aim,
            birth_column: match birth {
                PlacementBirth::ObjectSurface { bounds_z, .. } => Some(bounds_z),
                _ => None,
            },
            started: now,
            sent_at,
            next_probe: now,
            old,
            queried: HashSet::new(),
            probed_properties: 0,
            name: copy_birth
                .and_then(|c| self.props.get(&c.source))
                .map_or_else(|| rez.item.name.clone(), |p| p.name.clone()),
            creator: copy_birth
                .and_then(|c| self.props.get(&c.source))
                .map_or(rez.item.creator, |p| p.creator_id),
            copy_birth,
            baseline,
            publication_reserve,
            publication_id: None,
            guard_other_publications: self.unresolved_draft_submission(),
            origin_parcel,
            foreign_visual: false,
            origin_pool,
            transfer: None,
            settled_used: None,
            confirmed_cost: None,
            measured_resource_cost: None,
            cost_tag: None,
            retry_cost_at: now,
            root: None,
            local_id: None,
            cancelled: false,
            birth_offset: Vec3::ZERO,
            removal_sent: None,
            last_pose: None,
            awaiting_size: None,
            resize_sent: None,
            disputed: false,
            source: self.object_placer.sources.selected,
            inventory_revision: world.inventory.items.revision(),
            alert_serial: world.recent_alerts.back().map_or(0, |(serial, _)| *serial),
            ambiguous_alerts: false,
            require_item_id: self.publication_requires_item_id(world, id, rez.item.creator, &rez.item.name)
                || (copy_birth.is_none() && self.preparation.alias_needs_item_id(handle, id, rez.item.creator, &rez.item.name)),
            cache_cleanup_until: None,
        });
        rez.group = self.object_placer.parcel.rez_group(world, now, s.rez_under_land_group);
        if let Some(peak) = publication_reserve {
            self.object_placer
                .parcel
                .reserve_publication(origin_pool, baseline.saturating_add(peak), now);
        } else {
            self.object_placer.parcel.invalidate();
        }
        let command = if let Some(copy) = copy_birth {
            BuildCmd::Duplicate {
                placement_source: Some(copy.source),
                handle,
                local_ids: vec![copy.local_id],
                offset: copy.offset,
                flags: super::FLAGS_CREATE_SELECTED,
                group_id: rez.group,
            }
        } else {
            BuildCmd::RezInventory(rez)
        };
        self.send(command);
        self.status = aurora_i18n::tr!("placer-waiting-rez").into();
    }

    /// Resolve local ids afresh before every command. Local ids can be reused
    /// after a kill; the acknowledged full UUID and original region are binding.
    fn preview_index(world: &World, r: &Receipt) -> Option<usize> {
        let id = r.root?;
        let idx = world.objects.index_of_uuid(&id)?;
        let o = world.objects.get(idx)?;
        (o.full_id == id && o.parent_id == 0 && o.key.region == r.handle && Some(o.key.local_id) == r.local_id).then_some(idx)
    }

    fn follow_preview(&mut self, world: &World, aim: Aim, now: Instant, final_pose: bool) -> bool {
        self.follow_placement_pose(world, aim, now, final_pose, false)
    }

    fn follow_placement_pose(&mut self, world: &World, aim: Aim, now: Instant, final_pose: bool, publishing: bool) -> bool {
        let p = &self.object_placer;
        if final_pose && !p.parcel.surface_confirmed() {
            return false;
        }
        let Some(r) = p.receipt.as_ref() else { return false };
        if r.cancelled
            || r.disputed
            || r.agent != world.agent_id
            || r.item != aim.item
            || r.source != p.sources.selected
            || !world.rlva_can_place_at(aim.root)
        {
            return false;
        }
        let Some((handle, off)) = Self::region_at(world, aim.root) else {
            return false;
        };
        if r.transfer.is_some() {
            return false;
        }
        if handle != r.handle {
            self.status = aurora_i18n::tr!("placer-transfer-region").into();
            return false;
        }
        let Some(parcel_id) = p.parcel.parcel_id(now) else {
            self.status.clear();
            return false;
        };
        let crossing = parcel_id != r.origin_parcel;
        if p.parcel.contains(world, aim.contact, now) != Some(true) || !p.parcel.rez_allowed(world, now) {
            self.status.clear();
            return false;
        }
        let Some(idx) = Self::preview_index(world, r) else { return false };
        let o = world.objects.get(idx).unwrap();
        let Some(props) = self.props.get(&o.full_id) else { return false };
        if props.owner_id != world.agent_id
            || (!o.owner_id.is_nil() && o.owner_id != world.agent_id)
            || !super::can_transform(world, idx, false, super::EditMode::Move)
        {
            self.object_placer.retry_on_click = Some((r.source, r.item, r.handle, r.aim.contact));
            self.object_placer.receipt.as_mut().unwrap().cancelled = true;
            self.status = aurora_i18n::tr!("placer-removing").into();
            return false;
        }
        let Some(profile) = p.samples.get(&r.item) else { return false };
        if crossing && !p.parcel.entry_allowed(world, props.group_id, now) {
            self.status = aurora_i18n::tr!("placer-transfer-entry").into();
            return false;
        }
        // Publication already admitted this root to the parcel. A pure
        // rotation/translation can be transmitted while its refreshed parcel
        // reading and LI are in flight. Final confirmation still requires both.
        let existing_size =
            publishing && same_dimensions(aim.dimensions(profile.authored_size), o.scale) && r.awaiting_size.is_none() && !crossing;
        let budget = if !crossing && !final_pose {
            p.parcel.movement_budget(now)
        } else {
            p.parcel
                .admission(now)
                .or_else(|| existing_size.then(|| p.parcel.movement_budget(now)).flatten())
        };
        let Some((used, limit)) = budget else {
            return false;
        };
        let cost = self.costs.objects.get(&o.full_id).and_then(|c| measured(c.linked_set));
        // Existing copy has already consumed capacity. Only charge incremental
        // scale cost; never apply the first-use headroom to the same copy twice.
        // While a resize echo is pending, its admitted quote still permits
        // motion. Only a fresh simulator cost can authorize a capped commit.
        let movement_cost = if final_pose {
            cost
        } else {
            cost.or(profile.quote(profile.shown_size))
        };
        // A confirmed, same-parcel Make Live root already occupies its LI.
        // Completing its rigid transform consumes no additional capacity even
        // when a subsequent report finds another resident has filled the land.
        let over_capacity = used > limit && !existing_size;
        if !crossing && (over_capacity || p.max_li.is_some_and(|cap| movement_cost.is_none_or(|c| c > cap))) {
            // A measured over-limit preview should release its capacity. A
            // pending measurement can still arrive and admit the known source.
            if over_capacity || p.max_li.zip(cost).is_some_and(|(cap, cost)| cost > cap) {
                self.object_placer.retry_on_click = Some((r.source, r.item, r.handle, r.aim.contact));
                self.object_placer.receipt.as_mut().unwrap().cancelled = true;
            }
            self.status = if cost.is_none() {
                aurora_i18n::tr!("placer-needs-quote")
            } else {
                aurora_i18n::tr!("placer-over-limit")
            }
            .into();
            return false;
        }
        let intended_size = aim.dimensions(profile.authored_size);
        if final_pose && r.awaiting_size.is_some() {
            return false;
        }
        let wants_resize = !same_dimensions(r.awaiting_size.unwrap_or(o.scale), intended_size);
        let size_changed = r.awaiting_size.is_none() && wants_resize;
        if wants_resize {
            let quote = profile.quote(intended_size);
            let blocked = if !super::can_transform(world, idx, false, super::EditMode::Stretch) {
                Some(aurora_i18n::tr!("placer-scale-restricted"))
            } else if !world.objects.children_of(&o.key).is_empty() {
                Some(aurora_i18n::tr!("placer-scale-linked"))
            } else if world.prim_limits().clamp3(intended_size) != intended_size {
                Some(aurora_i18n::tr!("placer-size-outside-region"))
            } else if quote.is_none() && (p.max_li.is_some() || !p.allow_unmeasured) {
                Some(aurora_i18n::tr!("placer-needs-quote"))
            } else if !crossing && !fits(quote, p.max_li, p.allow_unmeasured, before_resize(used, r, cost), limit) {
                Some(aurora_i18n::tr!("placer-over-limit"))
            } else {
                None
            };
            if let Some(message) = blocked {
                self.status = message.into();
                return false;
            }
        }
        // Once bound, the normal hover path uses live linkset bounds. Before
        // it has recomputed them, preserve the simulator's resting root offset.
        let position = aim.root - off + if aim.rotation.is_some() { Vec3::ZERO } else { r.birth_offset };
        let rotation = aim.rotation.unwrap_or((aim.turn * profile.authored_rotation).normalize());
        if !position.is_finite()
            || !rotation.is_finite()
            || p.parcel.contains(world, position + off, now) != Some(true)
            || !world.rlva_can_place_at(position + off)
        {
            return false;
        }
        // Across a parcel edge the server copy stays on its original land.
        // Show this same UUID locally; a click transfers it just once, after
        // the destination's allocation and the exact size have been checked.
        if crossing {
            let Some(pool) = p.parcel.owner_pool(now) else {
                return false;
            };
            let Some(current) = cost.or(r.confirmed_cost).filter(|_| r.awaiting_size.is_none()) else {
                self.status = aurora_i18n::tr!("placer-transfer-cost").into();
                return false;
            };
            let projected = if same_dimensions(o.scale, intended_size) {
                Some(current)
            } else {
                profile.quote(intended_size)
            };
            let Some(projected) = projected else {
                self.status = aurora_i18n::tr!("placer-transfer-size").into();
                return false;
            };
            let before = if pool == r.origin_pool {
                before_resize(used, r, Some(current))
            } else {
                used
            };
            // The simulator may account for the old size before applying the
            // scale. Both sizes must fit for an object entering another pool.
            let peak = if pool == r.origin_pool { projected } else { projected.max(current) };
            if !fits(Some(peak), None, false, before, limit) || p.max_li.is_some_and(|cap| projected > cap) {
                self.status = aurora_i18n::tr!("placer-over-limit").into();
                return false;
            }
            let id = o.full_id;
            let local_id = o.key.local_id;
            let source_position = o.position;
            let ratio = intended_size / o.scale;
            self.object_placer.visual_pose = Some((id, Mat4::from_scale_rotation_translation(intended_size, rotation, position + off)));
            self.status.clear();
            self.object_placer.receipt.as_mut().unwrap().foreign_visual = true;
            if !final_pose {
                return true;
            }
            let transfer = ParcelTransfer {
                aim,
                position,
                rotation,
                size: intended_size,
                source_position,
                detached: false,
                cost: projected,
                pool,
                before,
                sent: now,
            };
            self.send(BuildCmd::Transform {
                handle,
                updates: vec![TransformUpdate {
                    local_id,
                    position: Some(position),
                    rotation: Some(rotation),
                    scale: size_changed.then_some(intended_size),
                    linked: true,
                    uniform: size_changed && same_dimensions(ratio, Vec3::splat(ratio.x)),
                }],
            });
            self.object_placer.receipt.as_mut().unwrap().transfer = Some(transfer);
            self.object_placer.released = None;
            self.status = aurora_i18n::tr!("placer-transfer-wait").into();
            return false;
        }
        // A newer desired size can already be drawn while a prior resize is
        // outstanding. Continue moving, but serialize the two scale messages.
        let wire_size = if r.awaiting_size.is_some() {
            profile.shown_size
        } else {
            intended_size
        };
        let last = r.last_pose;
        let root_id = o.full_id;
        self.object_placer.receipt.as_mut().unwrap().foreign_visual = false;
        self.status.clear();
        self.object_placer.visual_pose = Some((
            root_id,
            Mat4::from_scale_rotation_translation(intended_size, rotation, position + off),
        ));
        if let Some((last, rot, scale, at)) = last {
            let same_pose = if final_pose {
                last == position && rot == rotation
            } else {
                last.abs_diff_eq(position, 0.002) && rot.angle_between(rotation).abs() < 0.001
            };
            if !size_changed && same_pose && scale == wire_size {
                return true;
            }
            // 15 Hz while moving. Release flushes the exact last transform.
            if !final_pose && now.saturating_duration_since(at) < Duration::from_millis(66) {
                return true;
            }
        }
        let local_id = o.key.local_id;
        self.send(BuildCmd::Transform {
            handle,
            updates: vec![TransformUpdate {
                local_id,
                position: Some(position),
                rotation: Some(rotation),
                scale: size_changed.then_some(intended_size),
                linked: true,
                uniform: size_changed && {
                    let ratio = intended_size / o.scale;
                    same_dimensions(ratio, Vec3::splat(ratio.x))
                },
            }],
        });
        let r = self.object_placer.receipt.as_mut().unwrap();
        r.last_pose = Some((position, rotation, wire_size, now));
        if size_changed {
            r.confirmed_cost = None;
            r.cost_tag = None;
            r.awaiting_size = Some(intended_size);
            r.resize_sent = Some(now);
            self.object_placer.samples.get_mut(&aim.item).unwrap().shown_size = intended_size;
            self.costs.objects.remove(&root_id);
        }
        !size_changed
    }

    /// Recheck the full UUID, current owner, region-local identity and RLVa
    /// permission before every removal, including retries after reconnection.
    pub(super) fn remove_placer_root(&mut self, world: &World, idx: usize, root_id: Uuid, agent: Uuid) -> Removal {
        let Some(root) = world.objects.get(idx).filter(|o| o.full_id == root_id && o.parent_id == 0) else {
            return Removal::Foreign;
        };
        let Some(props) = self.props.get(&root_id).filter(|p| p.full) else {
            let requests = self.prim_properties_query(world, root.key);
            self.out.extend(requests);
            return Removal::Querying;
        };
        if props.object_id != root_id || props.owner_id != agent || (!root.owner_id.is_nil() && root.owner_id != agent) {
            return Removal::Foreign;
        }
        if !world.rlva_can_delete_or_return(idx) {
            return Removal::Restricted;
        }
        self.send(BuildCmd::DeRez {
            handle: root.key.region,
            local_ids: vec![root.key.local_id],
            destination: aurora_net::build::derez::TRASH,
            destination_id: Self::folder_of_type(world, 14),
            group_id: world.groups.active,
        });
        Removal::Sent
    }

    fn reconnect_placer_cleanup(&mut self, world: &World, now: Instant) {
        let p = &mut self.object_placer;
        if p.deferred.is_empty() || p.next_cleanup.is_some_and(|at| now < at) {
            return;
        }
        p.next_cleanup = Some(now + Duration::from_secs(1));
        let mut deferred = std::mem::take(&mut p.deferred);
        deferred.retain_mut(|copy| {
            if !world.regions.contains_key(&copy.region) {
                copy.sent = None;
                return true;
            }
            let Some(idx) = world.objects.index_of_uuid(&copy.root) else {
                // A region reconnects before its first scene updates arrive.
                return copy.sent.is_none();
            };
            if world
                .objects
                .get(idx)
                .is_none_or(|o| o.key.region != copy.region || o.key.local_id != copy.local)
            {
                return false;
            }
            if copy.sent.is_some_and(|sent| now.saturating_duration_since(sent) < REPLY_TIMEOUT) {
                return true;
            }
            match self.remove_placer_root(world, idx, copy.root, world.agent_id) {
                Removal::Sent => {
                    copy.sent = Some(now);
                    true
                }
                Removal::Querying | Removal::Restricted => true,
                Removal::Foreign => false,
            }
        });
        self.object_placer.deferred = deferred;
    }

    pub(super) fn update_placer_receipt(&mut self, world: &World, now: Instant) {
        self.object_info.poll();
        self.object_placer.select_account(world.agent_id);
        self.object_placer.offsets.flush_if_idle(now);
        self.reconnect_placer_cleanup(world, now);
        self.object_placer.sync_inventory(world);
        let Some(mut r) = self.object_placer.receipt.take() else { return };
        if r.agent != world.agent_id {
            return;
        }
        let items = &world.inventory.items;
        let same_version = items.get(&r.item).is_some_and(|it| it.asset_id == r.asset)
            && (!r.asset.is_nil()
                || items
                    .changed_since(r.inventory_revision)
                    .is_some_and(|mut ids| !ids.any(|id| id == r.item)));
        // Advance the cursor after each successful check. Busy inventories can
        // roll the journal over while this exact same untouched object is held.
        r.inventory_revision = items.revision();
        let sources = &self.object_placer.sources;
        r.cancelled |= !self.open
            || self.tool != Tool::ObjectPlacer
            || r.source != sources.selected
            || !same_version
            || super::object_placer_source::object(&world.inventory, r.item) != Some(r.item)
            || !sources.retains_offer(&world.inventory, r.item);
        if let Some(t) = r.transfer.as_mut() {
            t.detached |= r.cancelled || self.placement_group.enabled;
            r.cancelled = false;
        }
        // Start attribution on the actual arrival frame. The world journal
        // avoids polling every object at display rate while inventory rezzes.
        let new_birth = r.root.is_none()
            && !r.disputed
            && now < r.next_probe
            && world.objects.selected_creations_since(r.sent_at).any(|(_, o)| {
                o.key.region == r.handle
                    && o.parent_id == 0
                    && !o.full_id.is_nil()
                    && !o.is_client_preview()
                    && !r.old.contains(&o.full_id)
                    && !r.queried.contains(&o.full_id)
                    && world
                        .region_offset(r.handle)
                        .is_some_and(|off| r.possible_birth_position(o.position + off))
            });
        // Cleanup may need to run in the last frame before logout.
        let full_properties = if r.root.is_none() {
            r.queried.iter().filter(|id| self.props.get(id).is_some_and(|p| p.full)).count()
        } else {
            0
        };
        let reply_ready = !r.disputed
            && !r.cancelled
            && (full_properties > r.probed_properties
                || r.root.is_some_and(|id| {
                    r.confirmed_cost.is_none()
                        && r.awaiting_size.is_none()
                        && r.cost_tag.is_some()
                        && self.costs.objects.get(&id).is_some_and(|cost| measured(cost.linked_set).is_some())
                        && Self::preview_index(world, &r)
                            .and_then(|i| world.objects.get(i))
                            .zip(self.object_placer.samples.get(&r.item))
                            .is_some_and(|(o, sample)| same_dimensions(o.scale, sample.shown_size))
                }));
        r.probed_properties = full_properties;
        if now < r.next_probe && !new_birth && !reply_ready {
            self.object_placer.receipt = Some(r);
            return;
        }
        r.next_probe = now + PROBE_INTERVAL;
        if r.root.is_none() && !r.disputed {
            self.bind_preview(world, &mut r, now);
        }
        // These copies are user-authorized permanent placements. A failure
        // leaves their durable row for reconciliation, never preview cleanup.
        if r.publication_id.is_some() && (r.cancelled || !world.regions.contains_key(&r.handle)) {
            r.cancelled = true;
            self.object_placer.receipt = Some(r);
            return;
        }
        if let Some(uuid) = r.root {
            // A submitted transfer may already have succeeded. Even a circuit
            // loss or kill while waiting must never schedule a later DeRez.
            if let Some(t) = r.transfer
                && Self::preview_index(world, &r)
                    .filter(|_| world.regions.contains_key(&r.handle))
                    .is_none()
            {
                if !t.detached || now.saturating_duration_since(t.sent) < REPLY_TIMEOUT {
                    self.object_placer.receipt = Some(r);
                }
                self.object_placer.visual_pose = None;
                self.status = aurora_i18n::tr!("placer-transfer-unconfirmed").into();
                return;
            }
            if !world.regions.contains_key(&r.handle) {
                // Teleport or circuit loss must not block the new region. Keep
                // only the verified identity, never a transform or a pending click.
                if let Some(local) = r.local_id {
                    self.props.remove(&uuid);
                    self.object_placer.deferred.push(DeferredRemoval {
                        root: uuid,
                        region: r.handle,
                        local,
                        sent: None,
                    });
                }
                self.object_placer.released = None;
                self.object_placer.visual_pose = None;
                self.object_placer.parcel.invalidate();
                // Walking far enough to lose the original circuit does not start
                // a new rez on the newly visible land. Keep the offered item
                // until an explicit click or an intentional source change.
                if !r.cancelled {
                    self.wait_for_placer_retry(&r);
                }
                return;
            }
            let Some(idx) = Self::preview_index(world, &r) else {
                self.object_placer.released = None;
                self.object_placer.visual_pose = None;
                self.object_placer.parcel.invalidate();
                if r.removal_sent.is_none() && !r.cancelled {
                    self.wait_for_placer_retry(&r);
                } else if self.object_placer.retry_on_click.is_none() {
                    self.status.clear();
                }
                return;
            };
            let root = world.objects.get(idx).unwrap();
            if self.object_placer.parcel.contains(world, r.aim.contact, now) == Some(true)
                && let Some((used, _)) = self.object_placer.parcel.reading(now)
            {
                r.settled_used = Some(used);
            }
            if r.cancelled {
                if r.removal_sent
                    .is_some_and(|sent| now.saturating_duration_since(sent) < REPLY_TIMEOUT)
                {
                    self.object_placer.receipt = Some(r);
                    return;
                }
                match self.remove_placer_root(world, idx, uuid, r.agent) {
                    Removal::Sent => {
                        r.removal_sent = Some(now);
                        self.status = aurora_i18n::tr!("placer-removing").into();
                    }
                    Removal::Querying => r.next_probe = now + Duration::from_secs(1),
                    Removal::Restricted => self.status = aurora_i18n::tr!("rlva-blocked").into(),
                    Removal::Foreign => {
                        self.wait_for_placer_retry(&r);
                        return;
                    }
                }
            } else if let Some(t) = r.transfer {
                let owned = (root.owner_id.is_nil() || root.owner_id == r.agent)
                    && self
                        .props
                        .get(&uuid)
                        .is_some_and(|p| p.full && p.object_id == uuid && p.owner_id == r.agent);
                if owned && !world.objects.awaiting_transform(root.key) && t.accepted(root.position, root.rotation, root.scale) {
                    r.last_pose = Some((t.position, t.rotation, t.size, t.sent));
                    self.object_placer.receipt = Some(r);
                    self.keep_placer_copy(world, t.aim, now);
                    return;
                }
                if now.saturating_duration_since(t.sent) >= REPLY_TIMEOUT {
                    self.status = aurora_i18n::tr!("placer-transfer-unconfirmed").into();
                    if t.detached {
                        self.object_placer.visual_pose = None;
                        return;
                    }
                } else {
                    self.status = aurora_i18n::tr!("placer-transfer-wait").into();
                }
            } else if !self.props.contains_key(&uuid) {
                let requests = self.prim_properties_query(world, root.key);
                self.out.extend(requests);
                r.next_probe = now + Duration::from_secs(1);
            } else if r.awaiting_size.is_some_and(|size| same_dimensions(root.scale, size)) {
                r.awaiting_size = None;
                r.resize_sent = None;
                self.costs.objects.remove(&uuid);
                r.cost_tag = Some(self.ask_costs(r.handle, vec![uuid]));
                r.retry_cost_at = now + Duration::from_secs(4);
                if r.publication_reserve.is_none() {
                    self.object_placer.parcel.invalidate();
                }
            } else if r.resize_sent.is_some_and(|t| now.saturating_duration_since(t) >= REPLY_TIMEOUT) {
                r.cancelled = true;
                self.wait_for_placer_retry(&r);
            } else if r.awaiting_size.is_none()
                && let Some(profile) = self.object_placer.samples.get_mut(&r.item)
                && same_dimensions(root.scale, profile.shown_size)
                && let Some(resource_cost) = self.costs.objects.get(&uuid).map(|cost| cost.linked_set)
                && let Some(cost) = measured(resource_cost)
            {
                if (r.confirmed_cost.is_none() || r.measured_resource_cost != Some(resource_cost))
                    && profile.fresh_rez
                    && profile.root == uuid
                    && let Some(row) = items.get(&r.item)
                {
                    self.object_info.cost(row, profile.authored_size, root.scale, resource_cost);
                }
                r.measured_resource_cost = Some(resource_cost);
                if let Some(reserved) = r.publication_reserve {
                    let actual = i32::try_from(cost).unwrap_or(i32::MAX);
                    if actual > reserved {
                        self.object_placer.parcel.raise_reservation(r.origin_pool, actual - reserved, now);
                        r.publication_reserve = Some(actual);
                    }
                }
                r.confirmed_cost = Some(cost);
                profile.quotes.insert(dimension_key(profile.shown_size), cost);
            } else if r.awaiting_size.is_none() && now >= r.retry_cost_at && r.cost_tag.is_none_or(|tag| !self.caps.contains_key(&tag)) {
                r.cost_tag = Some(self.ask_costs(r.handle, vec![uuid]));
                r.retry_cost_at = now + Duration::from_secs(4);
            }
        } else if let Some(until) = r.cache_cleanup_until {
            // We just checked candidate UUIDs. An unacknowledged cache request
            // owns no object to remove. Release its lane after the grace period.
            // A verified UUID above continues through normal acknowledged cleanup.
            // An update on the last frame can still need full properties. Bound that
            // final query independently so a missing properties reply cannot wedge the lane.
            let until = if r.queried.is_empty() || r.disputed {
                until
            } else {
                until + Duration::from_secs(2)
            };
            if now >= until {
                return;
            }
        } else if now.saturating_duration_since(r.started) > REPLY_TIMEOUT || r.fresh_rez_refusal(world).is_some() {
            // A late unique reply can still supply this preview or finish its
            // cancellation. A silent simulator never causes automatic repeated rezzes.
            self.wait_for_placer_retry(&r);
            r.next_probe = now + Duration::from_secs(1);
        }
        self.object_placer.receipt = Some(r);
    }

    fn bind_preview(&mut self, world: &World, r: &mut Receipt, now: Instant) {
        let Some(off) = world.region_offset(r.handle) else { return };
        let mut matched = None;
        // Revisit candidates with outstanding replies even when their slot or
        // original announcement changes. A vanished unidentified UUID remains
        // in queried and still prevents an ambiguous match.
        let pending = r.queried.iter().filter_map(|id| {
            let i = world.objects.index_of_uuid(id)?;
            Some((i, world.objects.get(i)?))
        });
        let candidates: Vec<_> = world
            .objects
            .selected_creations_since(r.sent_at)
            .filter(|(_, o)| !r.queried.contains(&o.full_id))
            .chain(pending)
            .collect();
        for (idx, object) in candidates {
            let id = object.full_id;
            if object.key.region != r.handle || object.is_client_preview() || id.is_nil() || r.old.contains(&id) {
                continue;
            }
            if object.parent_id != 0 {
                // A link member can briefly arrive before its parent relation.
                r.queried.remove(&id);
                continue;
            }
            if !r.queried.contains(&id) && !object.created_selected.is_some_and(|at| at >= r.sent_at) {
                continue;
            }
            // An unrelated creation outside even the largest permitted birth
            // envelope cannot compete, including while its properties are missing.
            if !r.queried.contains(&id) && !r.possible_birth_position(object.position + off) {
                continue;
            }
            r.queried.insert(id);
            if !self.props.get(&id).is_some_and(|p| p.full) {
                self.request_placement_properties(world, id, object.key, now);
                continue;
            }
            let props = &self.props[&id];
            let provenance = props.item_id == r.item
                || (!r.require_item_id
                    && props.item_id.is_nil()
                    && !r.creator.is_nil()
                    && props.creator_id == r.creator
                    && !r.name.is_empty()
                    && props.name == r.name);
            if props.object_id != id
                || props.owner_id != r.agent
                || (!object.owner_id.is_nil() && object.owner_id != r.agent)
                || !props.from_task_id.is_nil()
                || !provenance
            {
                // An unrelated, positively identified update cannot compete with
                // this item. Leave it untouched while the actual birth catches up.
                r.queried.remove(&id);
                r.old.insert(id);
                continue;
            }
            let reach = bounds_of(world, &[object.key], false, now).map_or(object.scale.length(), |b| {
                (object.position + off - b.center).length() + b.half.length()
            });
            let position = object.position + off;
            let separation = r.birth_distance(position);
            let matches_birth = r
                .copy_birth
                .map_or(separation <= reach.clamp(2., MAX_INVENTORY_CONTACT_RADIUS), |copy| {
                    separation <= COPY_CONTACT_RADIUS
                        && same_dimensions(object.scale, copy.size)
                        && object.rotation.dot(copy.rotation).abs() >= 0.9999
                });
            if self.candidate_belongs_to_another_publication(r, world, id, object.position, reach) {
                r.queried.remove(&id);
                r.old.insert(id);
                continue;
            }
            if matches_birth {
                if matched.is_some() {
                    r.disputed = true;
                    self.status = aurora_i18n::tr!("placer-waiting-other").into();
                    return;
                }
                matched = Some((idx, object));
            }
        }
        // Never choose by arrival order, even if a still-unidentified candidate
        // disappears before its full properties become available.
        let Some((idx, object)) = matched.filter(|_| r.queried.len() == 1) else {
            return;
        };
        let id = object.full_id;
        r.birth_offset = object.position + off - r.aim.contact;
        r.old.clear();
        r.root = Some(id);
        r.local_id = Some(object.key.local_id);
        let authored_size = r.copy_birth.map_or(object.scale, |c| c.authored_size);
        let quotes = self
            .object_placer
            .samples
            .get(&r.item)
            .filter(|p| p.asset == r.asset && p.fresh_rez && same_dimensions(p.authored_size, authored_size))
            .map(|p| p.quotes.clone())
            .unwrap_or_default();
        self.object_placer.samples.insert(
            r.item,
            Sample {
                asset: r.asset,
                root: id,
                authored_rotation: r.copy_birth.map_or(object.rotation, |c| c.authored_rotation),
                authored_size,
                fresh_rez: true,
                prepared_scale: None,
                quotes,
                shown_size: object.scale,
            },
        );
        self.object_placer.retry_on_click = None;
        if !super::can_transform(world, idx, false, super::EditMode::Move) {
            r.cancelled = true;
            self.wait_for_placer_retry(r);
        } else if !r.cancelled {
            r.cost_tag = Some(self.ask_costs(r.handle, vec![id]));
            r.retry_cost_at = now + Duration::from_secs(4);
            if r.publication_reserve.is_none() {
                self.object_placer.parcel.invalidate();
            }
            self.status.clear();
        }
    }

    pub(super) fn placer_draw(&self, p: &mut Painter3d, world: &World, scene: &Scene, settings: &BuildSettings, mods: super::Mods) {
        if self.arrange_selecting() {
            return;
        }
        self.arrange_marker(p, world, settings.gizmo_scale());
        let placer = &self.object_placer;
        let Some(aim) = placer.aim else { return };
        let now = Instant::now();
        if settings.placement_highlights {
            self.placer_contact_guide(
                p,
                world,
                aim,
                now,
                settings.gizmo_scale(),
                !mods.ctrl && placer.press.is_some_and(|press| press.adjusting),
            );
        }
        if mods.alt || placer.sources.picker.is_some() || placer.released.is_some() {
            return;
        }
        if let Some((_, handle)) = placer.draft_input.handle {
            if let Some(guide) = placer.transform_guide(handle, mods, now)
                && (!matches!(guide, Guide::UniformScale | Guide::Dimension(_)) || placer.scale_available(world, aim.item))
                && let Some((_, transform)) = self.direct_draft_guide(world, scene)
            {
                transform.draw(p, guide, settings.gizmo_scale());
            }
            return;
        }
        let Some((root, pose)) = placer.visual_pose else { return };
        let Some(guide) = placer.transform_guide(root, mods, now) else {
            return;
        };
        if matches!(guide, Guide::UniformScale | Guide::Dimension(_)) && !placer.scale_available(world, aim.item) {
            return;
        }
        let Some(sample) = placer.samples.get(&aim.item).filter(|s| s.fresh_rez && s.root == root) else {
            return;
        };
        if placer
            .receipt
            .as_ref()
            .is_none_or(|r| r.root != Some(root) || r.cancelled || r.disputed || r.item != aim.item)
        {
            return;
        }
        let (dimensions, rotation, center) = pose.to_scale_rotation_translation();
        // Draw only what was admitted and is actually visible. A delayed
        // resize echo is fine; a denied resize, boundary, or stale aim is not.
        if !pose.is_finite()
            || !same_dimensions(dimensions, aim.dimensions(sample.authored_size))
            || !center.abs_diff_eq(aim.root, 0.002)
            || rotation.angle_between(aim.turn * sample.authored_rotation).abs() > 0.002
        {
            return;
        }
        let heading = placer.current_heading() + placer.press.map_or(0., |press| press.yaw.to_degrees());
        TransformGuide {
            bounds: super::Bounds {
                center,
                rotation,
                half: dimensions * 0.5,
            },
            turn: aim.turn,
            contact: aim.contact,
            heading,
            offset: placer.current_offset(aim.item),
            percent: aim.size,
        }
        .draw(p, guide, settings.gizmo_scale());
    }

    fn placer_contact_guide(&self, p: &Painter3d, world: &World, aim: Aim, now: Instant, size: f32, fine_move: bool) {
        let n = aim.normal;
        let a = n.any_orthonormal_vector();
        let b = n.cross(a);
        let c = aim.contact + n * 0.015;
        let valid = if self.local_mode || self.object_placer.receipt.is_some() {
            self.object_placer.legal_pose
        } else {
            self.apply_placer_gate(world, aim.item, now)
        };
        let color = if valid { p.pal.ink } else { p.pal.danger };
        let r = p.cam.meters_for_points(c, 11.5 * size).max(0.015);
        for i in 0..24 {
            let vertex = |k: usize| {
                let angle = k as f32 * std::f32::consts::TAU / 24.0;
                c + (a * angle.cos() + b * angle.sin()) * r
            };
            p.line_cased(vertex(i), vertex(i + 1), color, 2. * size);
        }

        if fine_move {
            p.line(c - a * r * 1.7, c + a * r * 1.7, super::draw::fade(p.pal.danger, 0.65), 1.);
            p.line(c - b * r * 1.7, c + b * r * 1.7, super::draw::fade(p.pal.success, 0.65), 1.);
            p.line(c, c + aim.turn * Vec3::X * r * 2., color, 1.25);
        }
    }
}

#[cfg(test)]
impl ObjectPlacer {
    fn reset_rotation(&mut self) {
        self.set_current_heading(0.);
    }

    fn current_dimensions(&self, item: Uuid) -> Option<Vec3> {
        let authored = self.samples.get(&item).filter(|sample| sample.fresh_rez)?.authored_size;
        self.variation.as_ref().filter(|v| v.item == item)?;
        Some(self.panel_transform(Some(item)).dimensions(authored))
    }

    fn current_axis_metres(&self, item: Uuid, axis: usize) -> Option<f32> {
        self.current_dimensions(item)?.to_array().get(axis).copied()
    }

    fn set_axis_metres(&mut self, item: Uuid, axis: usize, metres: f32) {
        let old = self.panel_transform(Some(item));
        let mut new = old;
        new.set_axis(axis, metres);
        self.apply_panel_transform(Some(item), old, new);
    }

    fn scale_changed(&self, item: Uuid) -> bool {
        self.current_dimensions(item)
            .zip(self.samples.get(&item))
            .is_some_and(|(size, sample)| self.current_scale_percent() != ORIGINAL || size != sample.authored_size)
    }

    fn reset_scale(&mut self) {
        let item = self.variation.as_ref().map(|variation| variation.item);
        let old = self.panel_transform(item);
        let mut new = old;
        new.reset_scale();
        self.apply_panel_transform(item, old, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::Mods;
    use crate::build::demo_sim::DemoSim;
    use aurora_net::{NetCommand, NetEvent, ParcelInfo};
    use std::sync::Arc;

    include!("object_placer/publish_tests.rs");
    include!("object_placer/line_tests.rs");
    include!("object_placer/prepare_tests.rs");
    include!("object_placer/selection_tests.rs");
    include!("object_placer/menu_tests.rs");

    struct Harness {
        world: World,
        tool: BuildTool,
        sim: DemoSim,
        now: Instant,
        first: Uuid,
        second: Uuid,
        source: Uuid,
        point: Vec3,
        sends: usize,
        duplicates: usize,
        transforms: Vec<TransformUpdate>,
        deletes: Vec<u32>,
    }

    impl Harness {
        fn new() -> Self {
            let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
            for event in crate::demo::events().into_iter().chain(crate::demo::action_events()) {
                world.apply(event);
            }
            crate::world::inventory::demo::seed(&mut world.inventory, world.agent_id);
            world.parcel = Some(Arc::new(ParcelInfo {
                local_id: 1,
                owner_id: world.agent_id,
                sim_total_prims: 340,
                sim_max_prims: 800,
                bitmap: vec![255; 512],
                ..Default::default()
            }));
            let first = Uuid::from_u128(8100);
            let second = Uuid::from_u128(91001);
            let mut other = world.inventory.items[&first].clone();
            other.id = second;
            other.name = "Z second demo object".into();
            world.inventory.add_items(vec![other]);
            let root = world.inventory.root;
            let system = Uuid::from_u128(92001);
            let packs = Uuid::from_u128(92002);
            let source = Uuid::from_u128(92003);
            for (parent, id, name) in [
                (root, system, crate::world::wearable_favorites::ROOT),
                (system, packs, "Asset Packs"),
                (packs, source, "Test trees"),
            ] {
                world.inventory.created_folders(vec![aurora_net::inventory::InvFolder {
                    id,
                    parent,
                    name: name.into(),
                    type_default: -1,
                    version: 1,
                    ..Default::default()
                }]);
            }
            for original in [first, second] {
                let mut link = world.inventory.items[&original].clone();
                link.id = Uuid::new_v4();
                link.parent = source;
                link.asset_type = 24;
                link.asset_id = original;
                world.inventory.add_items(vec![link]);
            }
            let mut tool = BuildTool::default();
            tool.open_build(Tool::ObjectPlacer);
            tool.object_placer.sources.select(&world.inventory, source);
            tool.object_placer.sources.refresh(&mut world.inventory);
            tool.object_placer.sources.apply_filter(vec![first, second]);
            let point = Vec3::new(140., 130., 32.);
            tool.cam.eye = point + Vec3::Z * 4.;
            Self {
                world,
                tool,
                sim: Default::default(),
                now: Instant::now(),
                first,
                second,
                source,
                point,
                sends: 0,
                duplicates: 0,
                transforms: vec![],
                deletes: vec![],
            }
        }
        fn aim(&mut self) {
            let item = self.tool.object_placer.sources.current_item(&self.world).unwrap();
            let aim = Aim {
                support: None,
                item,
                root: self.point,
                contact: self.point,
                normal: Vec3::Z,
                turn: Quat::from_rotation_z(1.),
                rotation: None,
                size: ORIGINAL,
                axes: AxisEdits::default(),
            };
            self.tool.object_placer.aim = Some(aim);
            if let Some(request) = self.tool.object_placer.parcel.track(&self.world, Some(self.point), self.now) {
                self.tool.send(request);
            }
            self.pump(None);
            self.tool.stage_at_aim(&self.world, &BuildSettings::default(), aim, self.now);
        }
        fn ready(&mut self) {
            for _ in 0..5 {
                self.tick(None);
                self.aim();
                self.pump(None);
            }
            assert!(self.tool.object_placer.receipt.as_ref().unwrap().root.is_some());
        }
        fn click(&mut self) {
            self.tool.placer_down(&self.world, (400., 300.), Mods::default());
            self.tool.commit_placer_press(&self.world, self.now);
            self.pump(None);
        }
        fn pump(&mut self, replace_item: Option<Uuid>) {
            for command in std::mem::take(&mut self.tool.out) {
                let NetCommand::Build(command) = command else { continue };
                match &command {
                    BuildCmd::RezInventory(rez) => {
                        self.sends += 1;
                        assert!(rez.selected && !rez.remove);
                    }
                    BuildCmd::Duplicate {
                        placement_source: Some(_), ..
                    } => {
                        assert!(
                            self.tool
                                .dispatch_draft_copy(&self.world, &BuildSettings::default(), &command, true)
                        );
                        self.duplicates += 1;
                    }
                    BuildCmd::Transform { updates, .. } => self.transforms.extend(updates.iter().cloned()),
                    BuildCmd::DeRez {
                        local_ids, destination, ..
                    } => {
                        assert_eq!(*destination, aurora_net::build::derez::TRASH);
                        self.deletes.extend_from_slice(local_ids);
                    }
                    _ => {}
                }
                for mut event in self.sim.reply(&self.world, &command) {
                    if let (Some(replacement), NetEvent::ObjectProperties(p)) = (replace_item, &mut event) {
                        for props in p {
                            props.item_id = replacement;
                        }
                    }
                    match self.world.apply(event) {
                        Some(NetEvent::ObjectProperties(props)) => self.tool.on_properties(&self.world, props),
                        Some(NetEvent::CapReply { tag, result }) => self.tool.on_cap_reply(&mut self.world, tag, result),
                        Some(NetEvent::SelectedParcel { handle, sequence, parcel }) => {
                            self.tool.object_placer.parcel.reply(handle, sequence, parcel, self.now)
                        }
                        _ => {}
                    }
                }
            }
        }
        fn tick(&mut self, replace_item: Option<Uuid>) {
            self.now += Duration::from_millis(600);
            self.tool.update_placer_receipt(&self.world, self.now);
            self.pump(replace_item);
        }
    }

    fn batch_fixture() -> (Harness, Scene, Vec<Vec3>) {
        let mut h = Harness::new();
        let handle = h.world.main_region.unwrap();
        let map = &mut h.world.regions.get_mut(&handle).unwrap().heightmap;
        for py in 7..10 {
            for px in 7..10 {
                map.apply_patch(px, py, 16, &[32.; 256]);
            }
        }
        h.tool.object_placer.mode = SurfaceMode::Terrain;
        h.tool.object_placer.direct.reset(h.tool.object_placer.sources.manual_revision);
        let points = vec![h.point, h.point + Vec3::X * 3.];
        let scene = crate::scene::picking::tests::indexed_scene_with_two_objects().1;
        (h, scene, points)
    }

    fn batch_frame(h: &mut Harness, scene: &Scene) {
        h.now += Duration::from_millis(250);
        h.tool.update_placer_receipt(&h.world, h.now);
        h.pump(None);
        h.tool.tick_arrange_batch(&h.world, &BuildSettings::default(), Some(scene), h.now);
        h.pump(None);
    }

    #[test]
    fn arrange_batch_two_copies_require_correlated_receipts_and_create_two_history_steps() {
        let (mut h, scene, points) = batch_fixture();
        assert!(h.tool.start_arrange_batch(&h.world, points.clone()));
        assert_eq!(h.sends, 0);
        let mut checked = Vec::new();
        for _ in 0..64 {
            let before = h.tool.batch_progress().unwrap().0;
            batch_frame(&mut h, &scene);
            let after = h.tool.batch_progress().map_or(2, |b| b.0);
            assert!(h.sends <= before + 1);
            if after > before {
                let Some((index, _)) = h.tool.take_committed_placer_pose(&h.world) else {
                    panic!("copy never committed: sends={}, status={}", h.sends, h.tool.status);
                };
                let o = h.world.objects.get(index).unwrap();
                assert!(o.position.truncate().distance(points[before].truncate()) < 0.01);
                assert!(
                    h.tool
                        .costs
                        .objects
                        .get(&o.full_id)
                        .is_some_and(|v| measured(v.linked_set).is_some())
                );
                assert_eq!(h.tool.props[&o.full_id].item_id, h.first);
                checked.push(o.full_id);
            }
            if !h.tool.arrange_batch_active() {
                break;
            }
        }
        assert_eq!(h.sends, 2);
        assert_eq!(checked.len(), 2, "{}", h.tool.status);
        assert_ne!(checked[0], checked[1]);
        pump_placement_history(&mut h, crate::keybinds::EditHistory::Undo);
        assert!(h.world.objects.index_of_uuid(&checked[0]).is_some());
        assert!(h.world.objects.index_of_uuid(&checked[1]).is_none());
        pump_placement_history(&mut h, crate::keybinds::EditHistory::Undo);
        assert!(h.world.objects.index_of_uuid(&checked[0]).is_none());
    }

    #[test]
    fn arrange_batch_cancel_after_second_request_retires_only_the_pending_copy() {
        let (mut h, scene, mut points) = batch_fixture();
        points.push(h.point + Vec3::Y * 3.);
        assert!(h.tool.start_arrange_batch(&h.world, points));
        let mut first = None;
        for _ in 0..64 {
            batch_frame(&mut h, &scene);
            if let Some((i, _)) = h.tool.take_committed_placer_pose(&h.world) {
                first = h.world.objects.get(i).map(|o| o.full_id);
            }
            if h.sends == 2 {
                break;
            }
        }
        assert_eq!(h.sends, 2, "{}", h.tool.status);
        h.tool.stop_arrange_batch(&h.world);
        assert!(!h.tool.arrange_batch_active());
        for _ in 0..28 {
            batch_frame(&mut h, &scene);
        }
        assert_eq!(h.sends, 2);
        assert_eq!(h.deletes.len(), 1);
        assert!(h.world.objects.index_of_uuid(&first.unwrap()).is_some());
    }

    #[test]
    fn arrange_batch_exhausted_parcel_never_rezzes() {
        let (mut h, scene, points) = batch_fixture();
        let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
        parcel.sim_total_prims = parcel.sim_max_prims;
        assert!(h.tool.start_arrange_batch(&h.world, points));
        for _ in 0..60 {
            batch_frame(&mut h, &scene);
        }
        assert!(!h.tool.arrange_batch_active());
        assert_eq!(h.sends, 0);
        assert!(h.deletes.is_empty());
    }

    // Exercise real Build commands, delayed property/parcel replies and kills.
    fn pump_placement_history(h: &mut Harness, key: crate::keybinds::EditHistory) {
        h.tool.placement_history_shortcut(&h.world, key, h.now);
        for _ in 0..28 {
            h.now += Duration::from_millis(350);
            h.tool.update_placer_receipt(&h.world, h.now);
            h.tool.advance_placement_history(&h.world, &BuildSettings::default(), h.now);
            h.pump(None);
            if !h.tool.object_placer.history.busy() {
                return;
            }
        }
        panic!("placement history did not settle: {}", h.tool.status);
    }

    #[test]
    fn arrange_history_interleaves_placements_and_moves_and_retargets_the_recreated_root() {
        use crate::keybinds::EditHistory::{Redo, Undo};
        let mut h = Harness::new();
        let scene = crate::scene::picking::tests::indexed_scene_with_two_objects().1;
        h.ready();
        let old = h.tool.staged_placer_root().unwrap();
        h.click();
        h.pump(None);
        let index = h.world.objects.index_of_uuid(&old).unwrap();
        let installed = h.world.objects.get(index).unwrap().position;
        h.tool.placement_group.enabled = true;
        assert!(h.tool.placement_group.select(&h.world, Some(index), false));
        h.now += Duration::from_secs(2);
        assert!(h.tool.placement_group.begin(&h.world, h.now));
        h.tool.placement_group.offset = 1.25;
        assert!(h.tool.placement_group.update_in_place(&h.world, &scene, None, false, h.now));
        assert!(h.tool.commit_placement_group_at(&h.world, h.now));
        h.pump(None);
        let moved = h.world.objects.get(index).unwrap().position;
        assert!((moved.z - installed.z - 1.25).abs() < 0.001);

        // Undo from Ready, redo from Editing: tool state must never choose
        // which operation is next in chronology.
        h.tool.placement_group.enabled = false;
        pump_placement_history(&mut h, Undo);
        assert!(h.world.objects.get(index).unwrap().position.abs_diff_eq(installed, 0.001));
        pump_placement_history(&mut h, Undo);
        assert!(h.world.objects.index_of_uuid(&old).is_none());
        h.tool.placement_group.enabled = true;
        pump_placement_history(&mut h, Redo);
        let (new_index, _) = h.tool.take_committed_placer_pose(&h.world).unwrap();
        let new_id = h.world.objects.get(new_index).unwrap().full_id;
        assert_ne!(old, new_id);
        pump_placement_history(&mut h, Redo);
        let replay = h.world.objects.get(new_index).unwrap();
        assert_eq!(replay.full_id, new_id);
        assert!(replay.position.abs_diff_eq(moved, 0.001));
    }

    #[test]
    fn placer_history_undo_redo_recreates_saved_pose_and_keeps_the_other_preview() {
        use crate::keybinds::EditHistory::{Redo, Undo};
        let mut h = Harness::new();
        h.ready();
        let first = h.tool.staged_placer_root().unwrap();
        h.click();
        h.pump(None);
        let saved = h.world.objects.get(h.world.objects.index_of_uuid(&first).unwrap()).unwrap();
        let (p, r, size) = (saved.position, saved.rotation, saved.scale);
        h.point.x += 4.;
        h.ready();
        let held = h.tool.staged_placer_root().unwrap();
        let count = h.sends;
        pump_placement_history(&mut h, Undo);
        assert!(h.world.objects.index_of_uuid(&first).is_none());
        assert_eq!(h.tool.staged_placer_root(), Some(held));
        pump_placement_history(&mut h, Redo);
        assert_eq!(h.sends, count + 1);
        let (i, _) = h.tool.take_committed_placer_pose(&h.world).unwrap();
        let replay = h.world.objects.get(i).unwrap();
        assert_ne!(replay.full_id, first);
        assert_ne!(replay.full_id, held);
        assert!(replay.position.abs_diff_eq(p, 0.001));
        assert!(replay.rotation.dot(r).abs() > 0.99999);
        assert!(same_dimensions(replay.scale, size));
        assert_eq!(h.tool.staged_placer_root(), Some(held));
        let restored_id = replay.full_id;
        pump_placement_history(&mut h, Undo);
        assert!(h.world.objects.index_of_uuid(&restored_id).is_none());
        assert!(h.world.objects.index_of_uuid(&held).is_some());
    }

    fn draft_gesture_fixture() -> (Harness, Scene, BuildSettings) {
        let (mut h, scene, _) = batch_fixture();
        let at = h.point;
        let eye = at + Vec3::Z * 45.;
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        h.tool.cam = super::super::geom::Cam::new(eye, at, projection, 1., 600., 600., 1.);
        h.tool.use_memory_draft(&h.world);
        (h, scene, BuildSettings::default())
    }

    #[test]
    fn scene_builder_manual_size_carries_only_to_same_original_and_random_draws_continue() {
        let mut p = ObjectPlacer::default();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let size = Vec3::new(1., 2., 3.);
        p.sample_angle(a);
        let old = p.panel_transform(Some(a));
        let mut edit = old;
        edit.scale_percent = 125;
        edit.set_axis(1, 4.);
        p.apply_panel_transform(Some(a), old, edit);
        p.variation = None;
        p.sample_angle(a);
        assert_eq!(p.sample_size(a), 125);
        assert_eq!(p.panel_transform(Some(a)).dimensions(size), Vec3::new(1.25, 4., 3.75));
        p.sample_angle(b);
        assert_eq!(p.panel_transform(Some(b)).dimensions(size), size);
        p.sample_angle(a);
        p.random_scale = true;
        p.min_scale_percent = 90;
        p.max_scale_percent = 90;
        assert_eq!(p.sample_size(a), 90);
        p.random_scale = false;
        assert_eq!(p.sample_size(a), 125);
    }

    #[test]
    fn scene_builder_select_offset_updates_one_instance_and_original_then_line_and_brush_read_it() {
        let (mut h, mut scene, settings) = draft_gesture_fixture();
        let at = (300., 300.);
        let click = |h: &mut Harness, scene: &Scene| {
            h.tool.arrange_down(&h.world, &settings, scene, at, Mods::default());
            h.tool.arrange_up(&h.world, &settings, Some(scene), at, Mods::default());
        };
        click(&mut h, &scene);
        h.tool.enter_arrange_select(&h.world);
        scene.load_test_arrange_instances(&h.world, &h.tool);
        click(&mut h, &scene);
        let entry = h.tool.single_calibration_entry().unwrap().clone();
        let before = h.tool.capture_scene_edit(&h.world);
        h.tool.set_selected_source_offset(&h.world, &scene, entry.id, -0.25);
        h.tool.finish_panel_history(&h.world, before, false);
        assert_eq!(h.tool.object_placer.prepare_offset(entry.item), Some(-0.25));
        assert_eq!(h.tool.single_calibration_entry().unwrap().position[2], entry.position[2] - 0.25);
        h.tool.scene_history_shortcut(&h.world, false);
        assert_eq!(h.tool.object_placer.prepare_offset(entry.item), Some(0.));
        assert_eq!(h.tool.single_calibration_entry(), Some(&entry));
        h.tool.scene_history_shortcut(&h.world, true);
        h.tool.object_placer.sources.random = false;
        h.tool.object_placer.sources.select(&h.world.inventory, entry.item);
        h.tool.object_placer.sources.refresh(&mut h.world.inventory);
        let ground = super::super::placer_surface::terrain(&h.world, h.point).unwrap();
        let first = h.tool.draft_at_hits(&h.world, &scene, &[ground], 1, 0, None, true, None);
        assert_eq!(first.len(), 1);
        for headings in [None, Some(&[0.0][..])] {
            let entries = h.tool.draft_at_hits(&h.world, &scene, &[ground], 1, 0, headings, false, None);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].position, first[0].position);
        }
        assert_eq!(h.tool.object_placer.prepare_offset(h.second), Some(0.));
    }

    #[test]
    fn scene_builder_stable_ground_checks_both_sides_of_the_scaled_base_and_the_actual_slope() {
        let (mut h, scene, _) = batch_fixture();
        let handle = h.world.main_region.unwrap();
        let mut patch = [32.; 256];
        for y in 0..16 {
            for x in 10..=12 {
                patch[y * 16 + x] = 34.;
            }
        }
        h.world.regions.get_mut(&handle).unwrap().heightmap.apply_patch(8, 8, 16, &patch);
        let hit = super::super::placer_surface::terrain(&h.world, Vec3::new(139., 132., 0.)).unwrap();
        let mut surfaces = super::super::placer_surface::GroupSurfaces::default();
        assert!(surfaces.supports_base(&h.world, &scene, hit, [Vec3::X * 0.3, Vec3::Y * 0.3], 60.));
        assert!(!surfaces.supports_base(&h.world, &scene, hit, [Vec3::X * 2., Vec3::Y * 0.3], 60.));
        let steep = super::super::placer_surface::terrain(&h.world, Vec3::new(137.5, 132., 0.)).unwrap();
        assert!(!surfaces.supports_base(&h.world, &scene, steep, [Vec3::X * 0.05, Vec3::Y * 0.05], 60.));
        assert!(surfaces.supports_base(&h.world, &scene, steep, [Vec3::X * 0.05, Vec3::Y * 0.05], 70.));
    }

    #[test]
    fn arrange_local_native_handle_previews_then_commits_one_undoable_edit() {
        let (mut h, mut scene, settings) = draft_gesture_fixture();
        let mods = Mods::default();
        let at = (300., 300.);
        h.tool.arrange_down(&h.world, &settings, &scene, at, mods);
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, mods);
        h.tool.enter_arrange_select(&h.world);
        scene.load_test_arrange_instances(&h.world, &h.tool);
        h.tool.arrange_down(&h.world, &settings, &scene, at, mods);
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, mods);
        let id = h.tool.selected_draft_ids()[0];
        let before = h.tool.draft_book.as_ref().unwrap().entry(id).unwrap().clone();
        let revision = h.tool.draft_book.as_ref().unwrap().revision();
        let grab = (10..65)
            .map(|n| (at.0 + n as f32, at.1))
            .find(|p| h.tool.draft_gizmo_down(&h.world, &settings, &scene, *p))
            .expect("native X handle");
        let to = (grab.0 + 22., grab.1);
        assert!(h.tool.draft_gizmo_hover(&h.world, &settings, Some(&scene), to, false));
        assert_eq!(h.tool.draft_book.as_ref().unwrap().revision(), revision);
        let mut previews = Vec::new();
        h.tool.arrange_preview_instances(&h.world, &mut previews);
        let visible = previews.iter().find(|e| e.entry_id == Some(id)).unwrap();
        assert!(visible.position.distance(Vec3::from_array(before.position)) > 0.1);
        let end = visible.position;
        assert!(h.tool.draft_gizmo_up(&h.world, Some(&scene), true));
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entry(id), Some(&before));
        assert!(h.tool.draft_gizmo_down(&h.world, &settings, &scene, grab));
        h.tool.draft_gizmo_hover(&h.world, &settings, Some(&scene), to, false);
        assert!(h.tool.draft_gizmo_up(&h.world, Some(&scene), false));
        let book = h.tool.draft_book.as_mut().unwrap();
        assert_eq!(book.revision(), revision + 1);
        assert!(Vec3::from_array(book.entry(id).unwrap().position).abs_diff_eq(end, 0.002));
        book.undo().unwrap();
        assert_eq!(book.entry(id), Some(&before));
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_selection_click_drag_modifiers_and_camera_cancel_leave_drafts_untouched() {
        let (mut h, mut scene, settings) = draft_gesture_fixture();
        let click = |h: &mut Harness, scene: &Scene, p, mods| {
            h.tool.arrange_down(&h.world, &settings, scene, p, mods);
            h.tool.arrange_up(&h.world, &settings, Some(scene), p, mods);
        };
        let plain = Mods::default();
        let shift = Mods { shift: true, ..plain };
        let ctrl = Mods { ctrl: true, ..plain };
        let a = (290.0, 300.0);
        let b = (342.0, 310.0);
        click(&mut h, &scene, a, plain);
        click(&mut h, &scene, b, plain);
        let ids: Vec<_> = h.tool.draft_book.as_ref().unwrap().entries().iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 2);
        h.tool.enter_arrange_select(&h.world);
        scene.load_test_arrange_instances(&h.world, &h.tool);
        h.tool.arrange_hover(&h.world, &settings, Some(&scene), a, plain, false);
        assert!(h.tool.arrange_local_highlighted(ids[0]));
        click(&mut h, &scene, a, plain);
        assert_eq!(h.tool.selected_draft_ids(), [ids[0]]);
        click(&mut h, &scene, a, shift);
        assert_eq!(h.tool.selected_draft_ids(), [ids[0]], "adding twice is idempotent");
        click(&mut h, &scene, b, shift);
        assert_eq!(h.tool.selected_draft_ids().len(), 2);
        click(&mut h, &scene, b, ctrl);
        assert_eq!(h.tool.selected_draft_ids(), [ids[0]]);
        let drag = |h: &mut Harness, from, to, mods| {
            h.tool.arrange_down(&h.world, &settings, &scene, from, mods);
            h.tool.arrange_hover(&h.world, &settings, Some(&scene), to, mods, false);
            h.tool.arrange_up(&h.world, &settings, Some(&scene), to, mods);
        };
        drag(&mut h, (275., 280.), (355., 325.), shift);
        assert_eq!(h.tool.selected_draft_ids().len(), 2);
        drag(&mut h, (280., 290.), (299., 309.), ctrl);
        assert_eq!(h.tool.selected_draft_ids(), [ids[1]]);
        h.tool.arrange_down(&h.world, &settings, &scene, a, shift);
        h.tool.suspend_arrange_pointer();
        h.tool.arrange_up(&h.world, &settings, Some(&scene), a, plain);
        assert_eq!(h.tool.selected_draft_ids(), [ids[1]]);
        h.tool.enter_arrange_select(&h.world);
        assert!(h.tool.selected_draft_ids().is_empty());
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 2);
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_local_gestures_stay_editable_while_the_automatic_sample_loads_and_alt_cancels_an_unfinished_click() {
        let (mut h, scene, settings) = draft_gesture_fixture();
        h.world.agent.position = h.point + Vec3::Z;
        let item = h.tool.object_placer.sources.current_item(&h.world).unwrap();
        let (sample, _) = wait_for_auto_sample(&mut h, &scene, item);
        let warming_births = h.sends;
        let cursor = (300., 300.);
        let mods = Mods::default();
        h.tool.arrange_hover(&h.world, &settings, Some(&scene), cursor, mods, false);
        assert!(h.tool.has_direct_draft());
        let engine = &mut h.tool.object_placer;
        assert!(engine.begin_adjustment(&h.world, PlacementAdjustment::Offset));
        engine.adjust_by(&h.world, PlacementAdjustment::Offset, 0., -15.);
        engine.finish_adjustment(false);
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, mods);
        h.tool.suspend_arrange_pointer();
        // Alt and LMB can both be released before another render tick.
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, mods);
        assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, mods);
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, mods);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
        assert!(h.tool.preparing_previews());
        assert!(h.world.objects.index_of_uuid(&sample).is_some());
        h.pump(None);
        assert_eq!(h.sends, warming_births, "the local gestures must not send another rez");
    }

    #[test]
    fn arrange_local_gestures_show_rotation_and_height_on_each_direct_preview_without_a_rezzed_sample() {
        let (mut h, scene, s) = draft_gesture_fixture();
        let cursor = (300., 300.);
        let mods = Mods::default();
        let mut previous = None;
        for _ in 0..2 {
            h.tool.arrange_hover(&h.world, &s, Some(&scene), cursor, mods, false);
            let (id, before) = h.tool.direct_draft_guide(&h.world, &scene).unwrap();
            assert_ne!(Some(id), previous);
            if previous.is_some() {
                assert_eq!(before.heading, 90., "the next placed asset inherits the manual rotation");
            }
            let start_offset = before.offset;
            assert!(h.tool.object_placer.visual_pose.is_none());
            for mode in [PlacementAdjustment::Rotation, PlacementAdjustment::Offset] {
                let p = &mut h.tool.object_placer;
                assert!(p.begin_adjustment(&h.world, mode));
                p.adjust_by(&h.world, mode, 30., -20.);
                h.tool.arrange_hover(&h.world, &s, Some(&scene), (450., 340.), mods, false);
                let (same, shown) = h.tool.direct_draft_guide(&h.world, &scene).unwrap();
                let guide = if mode == PlacementAdjustment::Rotation {
                    Guide::Rotation
                } else {
                    Guide::Offset
                };
                assert_eq!(same, id);
                assert_eq!(h.tool.object_placer.transform_guide(same, mods, Instant::now()), Some(guide));
                assert_eq!(before.contact, shown.contact, "the transform uses the original support");
                if mode == PlacementAdjustment::Rotation {
                    assert!(shown.bounds.rotation.angle_between(before.bounds.rotation).abs() > 0.01);
                } else {
                    assert!(shown.offset > start_offset);
                    assert!(shown.bounds.center.z > before.bounds.center.z);
                }
                h.tool.object_placer.finish_adjustment(false);
            }
            h.tool.object_placer.set_current_heading(90.);
            h.tool.object_placer.show_panel_guide(Guide::Rotation);
            assert_eq!(
                h.tool.object_placer.transform_guide(id, mods, Instant::now()),
                Some(Guide::Rotation)
            );
            h.tool.arrange_hover(&h.world, &s, Some(&scene), (520., 135.), mods, true);
            let (_, panel) = h.tool.direct_draft_guide(&h.world, &scene).unwrap();
            assert_eq!(panel.contact, before.contact);
            assert!(
                panel
                    .bounds
                    .rotation
                    .angle_between(Quat::from_rotation_z(90_f32.to_radians()))
                    .abs()
                    < 0.001
            );
            h.tool.arrange_down(&h.world, &s, &scene, cursor, mods);
            h.tool.arrange_up(&h.world, &s, Some(&scene), cursor, mods);
            assert!(h.tool.direct_draft_guide(&h.world, &scene).is_none());
            previous = Some(id);
        }
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 2);
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_local_gestures_prepared_single_keeps_scale_after_cleanup_and_rechecks_permissions() {
        let mut h = Harness::new();
        h.ready();
        let item = h.tool.object_placer.receipt.as_ref().unwrap().item;
        let root = h.tool.object_placer.samples[&item].root;
        let idx = h.world.objects.index_of_uuid(&root).unwrap();
        let key = h.world.objects.get(idx).unwrap().key;
        assert!(h.tool.object_placer.draft_scalable(&h.world, item));
        h.tool.object_placer.remember_draft_scale(&h.world, item);
        h.world.objects.remove(&key);
        assert!(h.tool.object_placer.draft_scalable(&h.world, item));
        h.world.inventory.items.get_mut(&item).unwrap().owner_mask &= !crate::world::inventory::actions::MODIFY;
        assert!(!h.tool.object_placer.draft_scalable(&h.world, item));
    }

    #[test]
    fn arrange_local_gestures_leave_between_press_and_release_preserves_region_draft() {
        let (mut h, scene, s) = draft_gesture_fixture();
        let cursor = (300., 300.);
        let mods = Mods::default();
        h.tool.arrange_down(&h.world, &s, &scene, cursor, mods);
        h.tool.arrange_up(&h.world, &s, Some(&scene), cursor, mods);
        h.tool.arrange_down(&h.world, &s, &scene, cursor, mods);
        h.world.teleporting = true;
        h.tool.arrange_up(&h.world, &s, Some(&scene), cursor, mods);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
        h.tool.reset_draft_gestures();
        h.world.teleporting = false;
        h.tool.arrange_up(&h.world, &s, Some(&scene), cursor, mods);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_local_gestures_place_line_are_local_and_use_displayed_poses() {
        let (mut h, scene, s) = draft_gesture_fixture();
        let origin = (300., 300.);
        let end = (412., 300.);
        let mods = Mods::default();
        let mut instances = Vec::new();
        h.tool.arrange_hover(&h.world, &s, Some(&scene), origin, mods, false);
        h.tool.arrange_preview_instances(&h.world, &mut instances);
        assert_eq!(instances.len(), 1);
        let shown = instances[0];
        assert!((shown.position.z - 32.5).abs() < 0.002, "cold 1m box rests on the known terrain");
        assert!(h.tool.object_placer.toggle_position_lock(&h.world));
        h.tool.arrange_down(&h.world, &s, &scene, end, mods);
        h.tool.arrange_up(&h.world, &s, Some(&scene), end, mods);
        let entries = h.tool.draft_book.as_ref().unwrap().entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(Vec3::from_array(entries[0].position), shown.position);
        assert_eq!(entries[0].rotation, shown.rotation.to_array());
        assert!(h.tool.out.is_empty());

        h.tool.begin_arrange_line(&h.world);
        h.tool.arrange_down(&h.world, &s, &scene, origin, mods);
        h.tool.arrange_up(&h.world, &s, Some(&scene), origin, mods);
        for x in 320..412 {
            h.tool.arrange_hover(&h.world, &s, Some(&scene), (x as f32, 300.), mods, false);
        }
        instances.clear();
        h.tool.append_draft_aims(&h.world, &mut instances);
        assert!(instances.len() > 1, "one anchor and a moving cursor extend the live row");
        h.tool.arrange_down(&h.world, &s, &scene, end, mods);
        h.tool.arrange_up(&h.world, &s, Some(&scene), end, mods);
        instances.clear();
        h.tool.arrange_preview_instances(&h.world, &mut instances);
        instances.remove(0); // The previously placed direct asset.
        assert!(h.tool.active_line_id().is_none(), "the finished line releases its editor");
        assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 1);
        h.tool.apply_arrange_line(&h.world, &scene);
        let entries = h.tool.draft_book.as_ref().unwrap().entries();
        assert!(instances.len() > 1);
        assert_eq!(entries.len(), instances.len() + 1);
        for (entry, preview) in entries[1..].iter().zip(instances) {
            assert_eq!(entry.position, preview.position.to_array());
            assert_eq!(entry.item, preview.item);
        }
        assert!(h.tool.out.is_empty(), "zero outbound commands during local gestures");
        assert!(!h.tool.draft_publishing());
        h.tool.draft_book.as_mut().unwrap().undo().unwrap();
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
    }

    fn last_saved_line(tool: &BuildTool) -> Uuid {
        tool.draft_book.as_ref().unwrap().lines().max_by_key(|line| line.number).unwrap().id
    }

    #[test]
    fn arrange_line_next_line_and_member_edit_replace_source_and_rules_without_moving_neighbors() {
        let (mut h, mut scene, settings) = draft_gesture_fixture();
        let draw = |tool: &mut BuildTool, y| {
            for px in [(280., y), (400., y)] {
                tool.arrange_down(&h.world, &settings, &scene, px, Mods::default());
                tool.arrange_up(&h.world, &settings, Some(&scene), px, Mods::default());
            }
        };
        h.tool.object_placer.sources.select(&h.world.inventory, h.first);
        h.tool.begin_arrange_line(&h.world);
        draw(&mut h.tool, 300.);
        let first = last_saved_line(&h.tool);
        assert!(h.tool.active_line_id().is_none());
        assert!(h.tool.arrange_line.as_ref().unwrap().points.is_empty());
        draw(&mut h.tool, 365.);
        let book = h.tool.draft_book.as_ref().unwrap();
        let original = book.line(first).unwrap().clone();
        let other = book.line(last_saved_line(&h.tool)).unwrap().clone();
        assert_ne!(first, other.id);
        // The new-line tool owns ordinary clicks immediately after finishing the
        // second line. A Shift-click on an actual rendered member must take
        // the selection path before any first point can be pinned.
        let member = original.members[1];
        let position =
            Vec3::from_array(book.entry(member).unwrap().position) + h.world.region_offset(h.world.main_region.unwrap()).unwrap();
        let cursor = h.tool.cam.project_px(position).unwrap();
        scene.load_test_arrange_instances(&h.world, &h.tool);
        h.tool.object_placer.sources.select(&h.world.inventory, h.second);
        let shift = Mods {
            shift: true,
            ..Default::default()
        };
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, shift);
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, shift);
        assert_eq!(h.tool.selected_draft_ids(), [member]);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 2);
        assert_eq!(h.tool.active_line_id(), Some(first));
        assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.first));
        // This is the actual inventory search and scene eyedropper acceptance route.
        h.tool.use_sample(&h.world, h.second);
        h.tool.line_refresh(&h.world, &scene);
        let changed = h.tool.draft_book.as_ref().unwrap().line(first).unwrap().clone();
        assert_eq!(changed.anchors, original.anchors);
        assert_eq!(changed.members, original.members);
        assert!(changed.slots.iter().all(|s| s.item == h.second));
        assert!(
            changed
                .members
                .iter()
                .all(|id| h.tool.draft_book.as_ref().unwrap().entry(*id).unwrap().item == h.second)
        );
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(other.id), Some(&other));
        h.tool.object_placer.max_li = Some(1);
        h.tool.object_placer.allow_unmeasured = false;
        h.tool.line_refresh(&h.world, &scene);
        assert!(
            !h.tool.arrange_line.as_ref().unwrap().valid,
            "unmeasured asset cannot pass a hard cap"
        );
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(first), Some(&changed));
        h.tool.object_placer.max_li = None;
        h.tool.object_placer.allow_unmeasured = true;
        h.tool.object_placer.sources.select(&h.world.inventory, h.source);
        h.tool.object_placer.sources.random = true;
        h.tool.object_placer.sources.include_subpacks = true;
        h.tool.object_placer.sources.refresh(&mut h.world.inventory);
        h.tool.object_placer.sources.apply_filter(vec![h.first, h.second]);
        h.tool.line_refresh(&h.world, &scene);
        let packed = h.tool.draft_book.as_ref().unwrap().line(first).unwrap().clone();
        let recipe = packed.source.unwrap();
        assert_eq!(recipe.row, h.source);
        assert!(recipe.random && recipe.include_subpacks && recipe.allow_unmeasured);
        assert_eq!(packed.anchors, original.anchors);
        assert_eq!(packed.members, original.members);
        h.tool.arrange_ready(&h.world);
        h.tool.object_placer.sources.select(&h.world.inventory, h.first);
        h.tool.object_placer.sources.random = false;
        h.tool.object_placer.allow_unmeasured = false;
        assert!(h.tool.edit_arrange_line_member(&h.world, packed.members[1]));
        h.tool.object_placer.sources.refresh(&mut h.world.inventory);
        h.tool.object_placer.sources.apply_filter(vec![h.first, h.second]);
        assert_eq!(h.tool.object_placer.sources.selected, Some(h.source));
        assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(packed.slots[1].item));
        assert!(h.tool.object_placer.sources.random && h.tool.object_placer.allow_unmeasured);
        h.tool.draft_book.as_mut().unwrap().undo().unwrap();
        h.tool.line_refresh(&h.world, &scene);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(first), Some(&changed));
        assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.second));
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn scene_builder_history_unwinds_each_pin_and_reopens_the_completed_curve() {
        use crate::build::arrange_line::LineMode;
        let (mut h, scene, settings) = draft_gesture_fixture();
        h.tool.begin_arrange_line(&h.world);
        h.tool.set_line_mode(&h.world, LineMode::Complex);
        let mut pins = vec![vec![]];
        for px in [(246., 303.), (278., 219.), (367., 243.), (401., 326.)] {
            h.tool.arrange_down(&h.world, &settings, &scene, px, Mods::default());
            h.tool.arrange_up(&h.world, &settings, Some(&scene), px, Mods::default());
            pins.push(h.tool.arrange_line.as_ref().unwrap().points.clone());
        }
        let complete = h.tool.draft_book.as_ref().unwrap().lines().next().unwrap().clone();
        assert_eq!(complete.anchors.len(), 4);
        for n in (0..4).rev() {
            h.tool.scene_history_shortcut(&h.world, false);
            h.tool.line_refresh(&h.world, &scene);
            assert_eq!(h.tool.arrange_line.as_ref().unwrap().points, pins[n]);
            assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
        }
        for expected in &pins[1..=4] {
            h.tool.scene_history_shortcut(&h.world, true);
            h.tool.line_refresh(&h.world, &scene);
            assert_eq!(&h.tool.arrange_line.as_ref().unwrap().points, expected);
        }
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(complete.id), Some(&complete));
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn scene_builder_history_interleaves_persistent_place_edits_stamps_and_brush_drags() {
        let (mut h, scene, settings) = draft_gesture_fixture();
        let before = h.tool.capture_scene_edit(&h.world);
        let item = h.tool.object_placer.sources.current_item(&h.world).unwrap();
        h.tool.object_placer.set_current_offset(item, 12.);
        h.tool.object_placer.set_current_heading(123.);
        h.tool.object_placer.prime_panel_variation(item);
        h.tool.object_placer.set_current_scale_percent(150);
        h.tool.finish_panel_history(&h.world, before, false);
        let at = (300., 300.);
        h.tool.arrange_down(&h.world, &settings, &scene, at, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, Mods::default());
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
        h.tool.set_brush_enabled(&h.world, true);
        let initial = h.tool.arrange_brush.radius;
        for radius in [8., 12., 24.] {
            let before = h.tool.capture_scene_edit(&h.world);
            h.tool.arrange_brush.radius = radius;
            h.tool.finish_panel_history(&h.world, before, true);
        }
        h.tool.finish_panel_history(&h.world, None, false);
        h.tool.scene_history_shortcut(&h.world, false);
        assert_eq!(h.tool.arrange_brush.radius, initial);
        h.tool.scene_history_shortcut(&h.world, false);
        assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
        h.tool.scene_history_shortcut(&h.world, false);
        assert_eq!(h.tool.object_placer.current_heading(), 0.);
        assert_eq!(h.tool.object_placer.current_offset(item), 0.);
        assert_eq!(h.tool.object_placer.current_scale_percent(), 100);
        h.tool.scene_history_shortcut(&h.world, true);
        assert_eq!(h.tool.object_placer.current_heading(), 123.);
        assert_eq!(h.tool.object_placer.current_offset(item), 12.);
        assert_eq!(h.tool.object_placer.current_scale_percent(), 150);
        let before = h.tool.capture_scene_edit(&h.world);
        h.tool.arrange_brush.height = -2.;
        h.tool.finish_panel_history(&h.world, before, false);
        h.tool.scene_history_shortcut(&h.world, true);
        assert!(h.tool.draft_book.as_ref().unwrap().entries().is_empty());
        assert_eq!(h.tool.arrange_brush.radius, initial);
    }

    #[test]
    fn scene_builder_history_keys_work_after_a_focused_control_in_both_modes() {
        let (mut h, _, mut settings) = draft_gesture_fixture();
        let ctx = egui::Context::default();
        let mut text = "Search".to_owned();
        for local in [true, false] {
            h.tool.local_mode = local;
            h.tool.set_brush_enabled(&h.world, true);
            let before = h.tool.capture_scene_edit(&h.world);
            h.tool.arrange_brush.radius = 11.;
            h.tool.finish_panel_history(&h.world, before, false);
            for (key, shift, typing, expected) in [
                (egui::Key::Z, false, true, 11.),
                (egui::Key::Z, false, false, 3.),
                (egui::Key::Z, true, false, 11.),
                (egui::Key::Z, false, false, 3.),
                (egui::Key::Y, false, false, 11.),
                (egui::Key::Z, false, false, 3.),
            ] {
                let modifiers = egui::Modifiers {
                    ctrl: true,
                    shift,
                    ..Default::default()
                };
                let key_event = |pressed| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                };
                // Focus the intended widget before delivering its keyboard gesture,
                // like a click followed by Ctrl+Z in the actual panel.
                for events in [
                    vec![],
                    vec![egui::Event::ModifiersChanged(modifiers), key_event(true), key_event(false)],
                ] {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            h.tool.ui.scene_panel_layer = Some(ui.layer_id());
                            let search = ui.text_edit_singleline(&mut text);
                            let step = ui.button("Offset");
                            if typing {
                                search.request_focus();
                            } else {
                                step.request_focus();
                            }
                            crate::build::ui::shortcuts(ui.ctx(), &mut h.tool, &mut h.world, &mut settings);
                        },
                    );
                    output.textures_delta.clear();
                }
                assert_eq!(
                    h.tool.arrange_brush.radius, expected,
                    "local={local} {key:?} shift={shift} typing={typing}"
                );
            }
        }
    }

    #[test]
    fn scene_builder_history_queued_rows_are_protected_but_brush_settings_stay_editable() {
        let (mut h, scene, settings) = draft_gesture_fixture();
        let at = (300., 300.);
        h.tool.arrange_down(&h.world, &settings, &scene, at, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), at, Mods::default());
        h.tool.publish_region_draft(&h.world);
        h.tool.set_brush_enabled(&h.world, true);
        let before = h.tool.capture_scene_edit(&h.world);
        let initial = h.tool.arrange_brush.spacing;
        h.tool.arrange_brush.spacing = 10.;
        h.tool.finish_panel_history(&h.world, before, false);
        h.tool.scene_history_shortcut(&h.world, false);
        assert_eq!(h.tool.arrange_brush.spacing, initial);
        h.tool.scene_history_shortcut(&h.world, false);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
        h.tool.scene_history_shortcut(&h.world, true);
        assert_eq!(h.tool.arrange_brush.spacing, 10.);
    }

    #[test]
    fn arrange_line_construction_clicks_preserve_the_partial_chain_and_camera_owns_its_release() {
        use crate::build::arrange_line::{LineMode, LineSnapKind};
        let (mut h, scene, settings) = draft_gesture_fixture();
        let click = |tool: &mut BuildTool, px| {
            tool.arrange_down(&h.world, &settings, &scene, px, Mods::default());
            tool.arrange_up(&h.world, &settings, Some(&scene), px, Mods::default());
        };
        let (start, guide, end) = ((265., 300.), (355., 300.), (355., 230.));
        h.tool.begin_arrange_line(&h.world);
        h.tool.set_line_mode(&h.world, LineMode::Continuous);
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), start, Mods::default(), false);
        let draft = h.tool.arrange_line.as_ref().unwrap();
        assert!(draft.points.is_empty() && draft.tentative.is_some(), "one floating point on entry");
        click(&mut h.tool, start);
        click(&mut h.tool, guide);
        assert!(h.tool.active_line_id().is_none(), "the first bend guide alone cannot save a curve");
        h.tool.arrange_hover(&h.world, &settings, Some(&scene), end, Mods::default(), false);
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, Some(LineSnapKind::RightAngle));
        h.tool.arrange_line.as_mut().unwrap().guides.angle = crate::build::arrange_line::snapping::AngleStep::Off;
        h.tool.arrange_hover(&h.world, &settings, Some(&scene), end, Mods::default(), false);
        assert!(h.tool.arrange_line.as_ref().unwrap().snapped.is_none());
        h.tool.arrange_line.as_mut().unwrap().guides.angle = crate::build::arrange_line::snapping::AngleStep::Diagonal;
        h.tool.arrange_down(&h.world, &settings, &scene, end, Mods::default());
        h.tool.suspend_arrange_pointer();
        h.tool.arrange_up(&h.world, &settings, Some(&scene), end, Mods::default());
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().points.len(), 2);
        // The click is inside the handle's dead zone. The pinned reach becomes a straight span.
        click(&mut h.tool, (guide.0 + 3., guide.1 - 1.));
        let id = h.tool.active_line_id().unwrap();
        let line = h.tool.draft_book.as_ref().unwrap().line(id).unwrap();
        let anchor = |i: usize| Vec3::from_array(line.anchors[i]);
        assert!(anchor(1).abs_diff_eq(anchor(0).midpoint(anchor(2)), 0.001));
        click(&mut h.tool, end);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap().anchors.len(), 3);
        click(&mut h.tool, (420., 230.));
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap().anchors.len(), 5);
        click(&mut h.tool, (445., 210.));
        h.tool.escape_line(&h.world);
        let draft = h.tool.arrange_line.as_ref().unwrap();
        assert!(draft.drawing && draft.points.is_empty());
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(id).unwrap().anchors.len(), 5);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 1);
        h.tool.set_line_mode(&h.world, LineMode::Straight);
        click(&mut h.tool, (205., 365.));
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), guide, Mods::default(), false);
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, Some(LineSnapKind::Node));
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_line_complex_commits_on_fourth_click_and_another_line_can_snap_to_its_curve() {
        use crate::build::arrange_line::{LineMode, LineSnapKind};
        let (mut h, scene, settings) = draft_gesture_fixture();
        let click = |tool: &mut BuildTool, px| {
            tool.arrange_down(&h.world, &settings, &scene, px, Mods::default());
            tool.arrange_up(&h.world, &settings, Some(&scene), px, Mods::default());
        };
        h.tool.begin_arrange_line(&h.world);
        h.tool.set_line_mode(&h.world, LineMode::Complex);
        for p in [(245., 340.), (245., 230.), (355., 230.)] {
            click(&mut h.tool, p);
            assert!(h.tool.active_line_id().is_none());
        }
        click(&mut h.tool, (355., 340.));
        let curve = last_saved_line(&h.tool);
        let anchors = &h.tool.draft_book.as_ref().unwrap().line(curve).unwrap().anchors;
        let pts: Vec<_> = anchors.iter().copied().map(Vec3::from_array).collect();
        let middle = (pts[0] + 3. * pts[1] + 3. * pts[2] + pts[3]) / 8.;
        let (x, y) = h.tool.cam.project_px(middle).unwrap();
        h.tool.set_line_mode(&h.world, LineMode::Curve);
        click(&mut h.tool, (200., 365.));
        let near = (x, y + 2.);
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), near, Mods::default(), false);
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, Some(LineSnapKind::Path));
        click(&mut h.tool, near);
        let (x, y) = h.tool.cam.project_px(pts[3]).unwrap();
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), (x + 1., y + 2.), Mods::default(), false);
        assert_eq!(h.tool.arrange_line.as_ref().unwrap().snapped, Some(LineSnapKind::Endpoint));
        h.tool.arrange_line.as_mut().unwrap().snap_lines = false;
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), (x + 1., y + 2.), Mods::default(), false);
        assert!(h.tool.arrange_line.as_ref().unwrap().snapped.is_none());
        h.tool.arrange_line.as_mut().unwrap().snap_lines = true;
        click(&mut h.tool, (x + 1., y + 2.));
        let row = h.tool.draft_book.as_ref().unwrap().line(last_saved_line(&h.tool)).unwrap();
        assert!(Vec3::from_array(row.anchors[1]).distance(middle) < 0.1);
        assert_eq!(row.anchors[2], pts[3].to_array());
        assert_eq!(h.tool.draft_book.as_ref().unwrap().lines().count(), 2);
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_local_gestures_saved_curves_reopen_after_source_changes_and_edit_only_the_selected_line() {
        let (mut h, scene, settings) = draft_gesture_fixture();
        let mods = Mods::default();
        h.tool.begin_arrange_line(&h.world);
        h.tool.set_line_mode(&h.world, crate::build::arrange_line::LineMode::Curve);
        let click = |tool: &mut BuildTool, px| {
            tool.arrange_down(&h.world, &settings, &scene, px, mods);
            tool.arrange_up(&h.world, &settings, Some(&scene), px, mods);
        };
        for px in [(305., 300.), (388., 300.), (420., 250.)] {
            click(&mut h.tool, px);
        }
        h.tool.line_refresh(&h.world, &scene);
        let first = last_saved_line(&h.tool);
        let original = h.tool.draft_book.as_ref().unwrap().line(first).unwrap().clone();
        assert_eq!(original.mode, crate::build::arrange_line::LineMode::Curve);
        assert_eq!(original.anchors.len(), 3);
        h.tool.set_line_mode(&h.world, crate::build::arrange_line::LineMode::Straight);
        for px in [(270., 355.), (376., 355.)] {
            click(&mut h.tool, px);
        }
        let second = last_saved_line(&h.tool);
        assert_ne!(first, second);
        let unchanged = h.tool.draft_book.as_ref().unwrap().line(second).unwrap().clone();
        h.tool.arrange_ready(&h.world);
        h.tool.object_placer.sources.clear_source();
        h.tool.begin_arrange_line(&h.world);
        assert!(h.tool.active_line_id().is_none());
        click(&mut h.tool, (240., 420.));
        assert!(h.tool.arrange_line.as_ref().unwrap().points.is_empty());
        click(&mut h.tool, (305., 300.));
        assert_eq!(h.tool.active_line_id(), Some(first));
        h.tool.arrange_down(&h.world, &settings, &scene, (388., 300.), mods);
        h.tool.arrange_hover(&h.world, &settings, Some(&scene), (385., 250.), mods, false);
        let mut previews = vec![];
        h.tool.arrange_preview_instances(&h.world, &mut previews);
        assert_eq!(
            previews.len(),
            unchanged.members.len() + h.tool.arrange_line.as_ref().unwrap().repeat_count,
            "during a drag only the replacement row and the other line should render"
        );
        h.tool.arrange_up(&h.world, &settings, Some(&scene), (385., 250.), mods);
        let book = h.tool.draft_book.as_ref().unwrap();
        let updated = book.line(first).unwrap();
        assert_ne!(updated.anchors[1], original.anchors[1]);
        assert_eq!(updated.anchors[0], original.anchors[0]);
        assert_eq!(updated.slots, original.slots);
        assert_eq!(updated.members[0], original.members[0]);
        assert_eq!(book.line(second), Some(&unchanged));
        h.tool.draft_book.as_mut().unwrap().undo().unwrap();
        h.tool.line_refresh(&h.world, &scene);
        assert_eq!(h.tool.draft_book.as_ref().unwrap().line(first), Some(&original));
        assert_eq!(
            h.tool.arrange_line.as_ref().unwrap().points[1],
            Vec3::from_array(original.anchors[1])
        );
        h.tool.select_saved_line(&h.world, second);
        assert_eq!(h.tool.active_line_id(), Some(second));
        assert!(h.tool.out.is_empty());
    }

    #[test]
    fn arrange_local_gestures_brush_click_is_immediate_distance_based_and_one_undo() {
        let (mut h, scene, s) = draft_gesture_fixture();
        let mods = Mods::default();
        let start = (300., 300.);
        h.tool.set_brush_enabled(&h.world, true);
        h.tool.arrange_brush.density = 1;
        h.tool.arrange_brush.spacing = 1.;
        h.tool.arrange_hover(&h.world, &s, Some(&scene), start, mods, false);
        let mut hover = Vec::new();
        h.tool.append_draft_aims(&h.world, &mut hover);
        assert_eq!(hover.len(), 1);
        h.tool.arrange_down(&h.world, &s, &scene, start, mods);
        let first = &h.tool.draft_book.as_ref().unwrap().entries()[0];
        assert_eq!(first.position, hover[0].position.to_array());
        for _ in 0..60 {
            h.tool.arrange_hover(&h.world, &s, Some(&scene), start, mods, false);
        }
        assert_eq!(h.tool.draft_book.as_ref().unwrap().entries().len(), 1);
        h.tool.arrange_hover(&h.world, &s, Some(&scene), (406., 300.), mods, false);
        h.tool.arrange_up(&h.world, &s, Some(&scene), (406., 300.), mods);
        let book = h.tool.draft_book.as_mut().unwrap();
        let count = book.entries().len();
        assert!(count > 2);
        book.undo().unwrap();
        assert!(book.entries().is_empty());
        book.redo().unwrap();
        assert_eq!(book.entries().len(), count);
        assert!(h.tool.out.is_empty());
        assert!(!h.tool.draft_publishing());
    }

    #[test]
    fn arrange_ready_hover_never_rezzes_first_surface_click_stages_and_later_click_commits() {
        let mut h = Harness::new();
        let scene = Scene::new(std::env::temp_dir(), h.world.avatar_lib.clone());
        let at = Vec3::new(140., 130., 25.);
        let eye = at + Vec3::Z * 45.;
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        h.tool.cam = super::super::geom::Cam::new(eye, at, projection, 1., 600., 600., 1.);
        let cursor = (300., 300.);
        let settings = BuildSettings::default();
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
        h.pump(None);
        assert_eq!(h.sends, 0);
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
        h.pump(None);
        assert_eq!(h.sends, 0, "Ready cursor requests no previews");
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
        h.pump(None);
        assert!(h.tool.arrange_placing());
        assert_eq!(h.sends, 1);
        assert!(h.tool.object_placer.released.is_none());
        h.point = h.tool.object_placer.aim.unwrap().contact;
        h.ready();
        let root = h.tool.staged_placer_root().unwrap();
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
        assert_eq!(h.tool.staged_placer_root(), Some(root), "identity alone is not a displayed preview");
        h.tool.arrange_frame_pose(&h.world).expect("preview published to the renderer");
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        assert!(h.tool.object_placer.press.is_some(), "the visible copy can accept a fresh click");
        h.tool.object_placer.release_capture();
        let initial = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap().position;
        h.point.x += 1.0;
        h.now += Duration::from_millis(100);
        h.aim();
        h.pump(None);
        let moved = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap();
        assert!((moved.position.x - initial.x - 1.).abs() < 0.05);
        let local = moved.key.local_id;
        h.click();
        assert_eq!(h.sends, 1);
        assert!(h.deletes.is_empty());
        assert_eq!(h.tool.staged_placer_root(), None);
        let (index, final_matrix) = h.tool.take_committed_placer_pose(&h.world).expect("handoff after commit");
        assert_eq!(h.world.objects.get(index).unwrap().full_id, root);
        let (size, rotation, position) = final_matrix.to_scale_rotation_translation();
        let last = &h.transforms.last().unwrap();
        assert!(
            last.position
                .unwrap()
                .abs_diff_eq(position - h.world.region_offset(h.world.main_region.unwrap()).unwrap(), 0.001)
        );
        assert!(last.rotation.unwrap().angle_between(rotation).abs() < 0.001);
        assert!(same_dimensions(size, h.world.objects.get(index).unwrap().scale));
        assert!(h.tool.take_committed_placer_pose(&h.world).is_none());
        assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.second));
        assert_eq!(
            h.world
                .objects
                .get(h.world.objects.index_of_uuid(&root).unwrap())
                .unwrap()
                .key
                .local_id,
            local
        );
        h.now += Duration::from_millis(500);
        h.aim();
        h.pump(None);
        assert_eq!(h.sends, 2);
        h.ready();
        let second = h.tool.staged_placer_root().unwrap();
        assert_ne!(second, root);
        h.tool.object_placer.exit_tool();
        h.tick(None);
        h.tick(None);
        assert_eq!(h.deletes.len(), 1);
        assert_ne!(h.deletes[0], local);
        assert!(h.world.objects.index_of_uuid(&root).is_some());
        assert!(h.world.objects.index_of_uuid(&second).is_none());
    }

    fn lock_fixture() -> (Harness, Scene, BuildSettings) {
        let mut h = Harness::new();
        let at = Vec3::new(140., 130., 25.);
        let eye = at + Vec3::Z * 45.;
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        h.tool.cam = super::super::geom::Cam::new(eye, at, projection, 1., 600., 600., 1.);
        let scene = Scene::new(std::env::temp_dir(), h.world.avatar_lib.clone());
        let settings = BuildSettings::default();
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), (300., 300.), Mods::default(), false);
        assert!(!h.tool.object_placer.can_lock_position(&h.world));
        h.point = h.tool.object_placer.aim.unwrap().contact;
        h.pump(None);
        h.ready();
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), (300., 300.), Mods::default(), false);
        assert!(h.tool.object_placer.toggle_position_lock(&h.world));
        (h, scene, settings)
    }

    #[test]
    fn arrange_cycle_replaces_only_an_active_preview_and_never_commits_the_old_copy() {
        let (mut h, scene, settings) = lock_fixture();
        let cursor = (300., 300.);
        let previous = h.tool.staged_placer_root().unwrap();
        h.tool.object_placer.direct.reset(h.tool.object_placer.sources.manual_revision);
        h.tool.arrange_start_here(&h.world, &settings, &scene, cursor);
        assert!(h.tool.arrange_placing());
        h.tool.arrange_frame_pose(&h.world).expect("previous preview is visible");
        h.tool.object_placer.sources.choose_member(&h.world.inventory, h.second);
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        assert!(h.tool.arrange_placing());
        assert!(h.tool.object_placer.press.is_none());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
        for _ in 0..6 {
            h.tick(None);
            h.aim();
            h.pump(None);
        }
        assert!(h.world.objects.index_of_uuid(&previous).is_none());
        assert_ne!(h.tool.staged_placer_root().unwrap(), previous);
        assert_eq!(h.tool.object_placer.receipt.as_ref().unwrap().item, h.second);
        assert!(h.tool.object_placer.committed_pose.is_none());
        h.tool.arrange_ready(&h.world);
        let sends = h.sends;
        h.tool.object_placer.sources.choose_member(&h.world.inventory, h.first);
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
        h.tick(None);
        assert!(!h.tool.arrange_placing());
        assert_eq!(h.sends, sends);
    }

    #[test]
    fn arrange_explicit_source_change_returns_to_ready_and_never_rezzes_its_replacement() {
        let (mut h, scene, settings) = lock_fixture();
        let previous = h.tool.staged_placer_root().unwrap();
        let sends = h.sends;
        h.tool.object_placer.sources.select(&h.world.inventory, h.second);
        let cursor = (300., 300.);
        for _ in 0..5 {
            h.tool
                .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
            h.tick(None);
        }
        assert_eq!(h.tool.object_placer.sources.current_item(&h.world), Some(h.second));
        assert!(!h.tool.arrange_placing());
        assert_eq!(h.sends, sends);
        assert!(h.world.objects.index_of_uuid(&previous).is_none());
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        h.tool.placement_group_blocked_release();
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
        h.pump(None);
        assert_eq!(h.sends, sends, "a camera/menu release must consume the gesture");
        assert!(!h.tool.arrange_placing());
    }

    #[test]
    fn arrange_surface_click_on_a_known_no_build_parcel_stays_ready() {
        let (mut h, scene, settings) = lock_fixture();
        h.tool.arrange_ready(&h.world);
        for _ in 0..5 {
            h.tick(None);
        }
        let sends = h.sends;
        let parcel = Arc::make_mut(h.world.parcel.as_mut().unwrap());
        parcel.owner_id = Uuid::new_v4();
        parcel.group_id = Uuid::nil();
        parcel.flags = 0;
        h.tool.object_placer.parcel = Default::default();
        let cursor = (300., 300.);
        h.tool
            .arrange_hover(&h.world, &settings, Some(&scene), cursor, Mods::default(), false);
        h.pump(None);
        h.tool.arrange_down(&h.world, &settings, &scene, cursor, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), cursor, Mods::default());
        h.pump(None);
        assert!(!h.tool.arrange_placing());
        assert_eq!(h.sends, sends);
        assert_eq!(h.tool.status, aurora_i18n::tr!("placer-no-build-rights"));
    }

    #[test]
    fn arrange_drag_on_terrain_and_click_on_sky_do_not_arm_placement() {
        let (mut h, scene, settings) = lock_fixture();
        h.tool.arrange_ready(&h.world);
        for _ in 0..5 {
            h.tick(None);
        }
        let sends = h.sends;
        let start = (300., 300.);
        h.tool.arrange_down(&h.world, &settings, &scene, start, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), (340., 360.), Mods::default());
        assert!(!h.tool.arrange_placing());
        h.tool.arrange_ready(&h.world);
        let eye = h.point + Vec3::Z * 45.;
        let pv = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, eye + Vec3::Z, Vec3::Y);
        h.tool.cam = super::super::geom::Cam::new(eye, eye + Vec3::Z, pv, 1., 600., 600., 1.);
        h.tool.placement_aim = Default::default();
        h.tool.arrange_down(&h.world, &settings, &scene, start, Mods::default());
        h.tool.arrange_up(&h.world, &settings, Some(&scene), start, Mods::default());
        h.pump(None);
        assert!(!h.tool.arrange_placing());
        assert_eq!(h.sends, sends);
    }

    #[test]
    fn placer_orbit_keeps_the_unlocked_copy_and_commits_the_visible_pose_after_cursor_return() {
        let (mut h, scene, settings) = lock_fixture();
        assert!(h.tool.object_placer.toggle_position_lock(&h.world));
        assert!(!h.tool.object_placer.position_locked());
        h.pump(None);
        let (idx, visible) = h.tool.placer_visual_pose(&h.world).unwrap();
        let contact = h.tool.object_placer.aim.unwrap().contact;
        let sent = (h.sends, h.transforms.len());
        let hidden = (473., 256.);
        let returned = (210., 341.);
        h.tool.placement_aim.camera_down((300., 300.));
        h.tool.placement_aim.pointer(hidden, true);
        let eye = contact + Vec3::new(11., 18., 6.);
        let pv = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, contact, Vec3::Z);
        h.tool.cam = super::super::geom::Cam::new(eye, contact, pv, 1., 600., 600., 1.);
        for _ in 0..120 {
            h.tool.placer_hover(
                &h.world,
                &settings,
                Some(&scene),
                hidden,
                Mods {
                    alt: true,
                    ..Default::default()
                },
                true,
            );
        }
        h.pump(None);
        assert_eq!((h.sends, h.transforms.len()), sent);
        assert_eq!(h.tool.placer_visual_pose(&h.world).unwrap(), (idx, visible));
        h.tool.placement_aim.camera_warp(returned);
        for pixel in [returned, hidden, returned] {
            h.tool.placement_aim.pointer(pixel, false);
            h.tool
                .placer_hover(&h.world, &settings, Some(&scene), pixel, Mods::default(), false);
            assert!(h.tool.object_placer.aim.unwrap().contact.abs_diff_eq(contact, 0.001));
        }
        h.tool.placer_down(&h.world, returned, Mods::default());
        h.tool.placer_up(&h.world, &settings, Some(&scene), returned, Mods::default());
        let (placed, final_pose) = h.tool.take_committed_placer_pose(&h.world).unwrap();
        assert_eq!(placed, idx);
        assert!(final_pose.abs_diff_eq(visible, 0.001));
    }

    #[test]
    fn placer_locked_contact_survives_world_motion_camera_and_im_then_commits_panel_edits() {
        let (mut h, scene, settings) = lock_fixture();
        let other = (420., 220.);
        let anchor = h.tool.object_placer.aim.unwrap();
        let (idx, before) = h.tool.placer_visual_pose(&h.world).unwrap();
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), other, Mods::default(), false);
        assert_eq!(h.tool.object_placer.aim.unwrap().contact, anchor.contact);
        h.tool.placer_down(&h.world, other, Mods::default());
        h.tool.placer_hover(&h.world, &settings, Some(&scene), other, Mods::default(), true);
        assert!(h.tool.object_placer.press.is_none());
        h.tool.object_placer.blur();
        h.tool.placer_hover(
            &h.world,
            &settings,
            Some(&scene),
            other,
            Mods {
                alt: true,
                ..Default::default()
            },
            true,
        );
        assert!(h.tool.object_placer.position_locked());
        let initial_offset = h.tool.object_placer.current_offset(h.first);
        h.tool.object_placer.set_current_offset(h.first, initial_offset + 0.73);
        h.tool.object_placer.set_current_heading(84.);
        h.tool.placer_hover(&h.world, &settings, Some(&scene), other, Mods::default(), true);
        let edited = h.tool.object_placer.aim.unwrap();
        assert_eq!((edited.contact, edited.normal), (anchor.contact, anchor.normal));
        let (same, after) = h.tool.placer_visual_pose(&h.world).unwrap();
        assert_eq!(idx, same);
        assert!(before.w_axis.truncate().distance(after.w_axis.truncate()) > 0.5);
        assert!((h.tool.object_placer.current_heading() - 84.).abs() < 0.01);
        h.click();
        assert!(!h.tool.object_placer.position_locked());
        assert!(h.tool.object_placer.receipt.is_none());
        let (placed, final_matrix) = h.tool.take_committed_placer_pose(&h.world).unwrap();
        assert_eq!(placed, idx);
        assert!(final_matrix.abs_diff_eq(after, 0.001));
        assert_eq!(h.sends, 1);
    }

    #[test]
    fn placer_unlock_resumes_following_and_lock_never_transfers_to_another_asset() {
        let (mut h, scene, settings) = lock_fixture();
        let anchor = h.tool.object_placer.aim.unwrap().contact;
        let other = (360., 320.);
        assert!(h.tool.object_placer.toggle_position_lock(&h.world));
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), other, Mods::default(), false);
        assert!(h.tool.object_placer.aim.unwrap().contact.distance(anchor) > 0.5);
        assert!(h.tool.object_placer.toggle_position_lock(&h.world));
        h.tool.object_placer.sources.choose_member(&h.world.inventory, h.second);
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), other, Mods::default(), false);
        assert!(!h.tool.object_placer.position_locked());
        assert!(!h.tool.object_placer.can_lock_position(&h.world));
    }

    #[test]
    fn placer_switch_source_during_birth_removes_old_uuid_before_replacement() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.tool.object_placer.sources.select(&h.world.inventory, h.second);
        h.aim();
        h.pump(None);
        assert_eq!(h.sends, 1);
        for _ in 0..4 {
            h.tick(None);
        }
        assert_eq!(h.deletes.len(), 1);
        assert!(h.tool.object_placer.receipt.is_none());
        h.aim();
        h.pump(None);
        h.ready();
        assert_eq!(h.sends, 2);
        let live = h.tool.staged_placer_root().unwrap();
        assert_eq!(h.tool.props[&live].item_id, h.second);
        h.tool.close(&mut h.world, &mut BuildSettings::default());
        for _ in 0..3 {
            h.tick(None);
        }
        assert!(h.world.objects.index_of_uuid(&live).is_none());
        assert_eq!(h.deletes.len(), 2);
    }

    #[test]
    fn scene_builder_an_unidentified_distant_creation_cannot_hold_a_nearby_inventory_birth() {
        let mut h = Harness::new();
        h.aim();
        let rez = h
            .tool
            .out
            .iter()
            .find_map(|c| match c {
                NetCommand::Build(BuildCmd::RezInventory(r)) => Some(r),
                _ => None,
            })
            .unwrap();
        let mut other = crate::demo::inventory_rez(rez);
        other.full_id = Uuid::new_v4();
        let unrelated = other.full_id;
        other.local_id = 700_001;
        other.position = h.point + Vec3::Z * 160.;
        other.update_flags |= super::super::FLAGS_CREATE_SELECTED;
        h.world.apply(NetEvent::ObjectUpdates {
            handle: rez.handle,
            objects: vec![other],
        });
        h.pump(None);
        for _ in 0..5 {
            h.tick(None);
        }
        let receipt = h.tool.object_placer.receipt.as_ref().unwrap();
        assert!(receipt.root.is_some_and(|root| root != unrelated));
        assert!(!receipt.queried.contains(&unrelated));
        assert!(!h.tool.placement_property_requests.contains_key(&unrelated));
        assert!(h.deletes.is_empty());
    }

    #[test]
    fn placer_unrelated_or_ambiguous_object_may_not_be_transformed_or_removed() {
        for conflict in [false, true] {
            let mut h = Harness::new();
            h.aim();
            h.pump(None);
            if conflict {
                h.tool.another_rez_started();
            }
            for _ in 0..4 {
                h.tick(Some(h.second));
            }
            h.tool.object_placer.exit_tool();
            h.tick(None);
            assert_eq!(h.tool.object_placer.receipt.as_ref().unwrap().disputed, conflict);
            assert!(h.tool.object_placer.receipt.as_ref().unwrap().root.is_none());
            assert!(h.deletes.is_empty() && h.transforms.is_empty());
            assert_eq!(h.sends, 1);
        }
    }

    #[test]
    fn placer_rapid_clicks_before_identity_are_discarded_and_only_a_fresh_click_commits() {
        let mut h = Harness::new();
        let scene = Scene::new(std::env::temp_dir(), h.world.avatar_lib.clone());
        let at = Vec3::new(140., 130., 25.);
        let eye = at + Vec3::Z * 45.;
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        h.tool.cam = super::super::geom::Cam::new(eye, at, projection, 1., 600., 600., 1.);
        let hover = |h: &mut Harness| {
            h.tool.placer_hover(
                &h.world,
                &BuildSettings::default(),
                Some(&scene),
                (300., 300.),
                Mods::default(),
                false,
            )
        };
        hover(&mut h);
        h.pump(None);
        hover(&mut h);
        h.point = h.tool.object_placer.aim.unwrap().contact;
        h.pump(None);
        for _ in 0..8 {
            h.click();
        }
        assert!(
            h.tool.object_placer.released.is_none(),
            "a missing preview cannot receive a queued placement"
        );
        assert_eq!(h.sends, 1);
        h.ready();
        let expected = h.tool.staged_placer_root().unwrap();
        hover(&mut h);
        assert!(h.tool.object_placer.released.is_none());
        assert!(h.tool.object_placer.receipt.is_some());
        h.click();
        assert!(h.tool.object_placer.receipt.is_none());
        let (index, _) = h.tool.take_committed_placer_pose(&h.world).unwrap();
        assert_eq!(h.world.objects.get(index).unwrap().full_id, expected);
        h.tick(None);
        h.aim();
        h.pump(None);
        assert_eq!(h.sends, 2, "normal hover requests exactly one successor");
        assert!(h.deletes.is_empty());
    }

    #[test]
    fn placer_timeout_does_not_spam_and_late_birth_still_recovers() {
        let mut h = Harness::new();
        h.aim();
        // Hold back the outbound request: the simulated birth is still in flight.
        let delayed = std::mem::take(&mut h.tool.out);
        h.now += REPLY_TIMEOUT + Duration::from_secs(1);
        for _ in 0..6 {
            h.tick(None);
            h.aim();
        }
        assert!(h.tool.object_placer.retry_on_click.is_some());
        assert_eq!(h.sends, 0);
        h.tool.out.extend(delayed);
        h.pump(None);
        h.ready();
        assert!(h.tool.object_placer.retry_on_click.is_none());
        assert_eq!(h.sends, 1);
        h.click();
        assert!(h.tool.object_placer.receipt.is_none());
    }

    #[test]
    fn placer_silent_rez_refusal_can_retry_on_an_ordinary_click() {
        let mut h = Harness::new();
        h.aim();
        h.tool.out.clear(); // no birth on the live circuit
        h.world
            .recent_alerts
            .push_back((1, "Unable to rez the object: not enough land resources".into()));
        h.tick(None);
        assert!(h.tool.object_placer.retry_on_click.is_some());
        h.click();
        assert!(h.tool.object_placer.receipt.is_none());
        h.aim();
        h.pump(None);
        h.ready();
        assert_eq!(h.sends, 1);
        assert!(h.tool.object_placer.retry_on_click.is_none());
    }

    #[test]
    fn placer_disconnected_cleanup_does_not_block_placement_and_rechecks_the_exact_uuid() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let id = h.tool.staged_placer_root().unwrap();
        let region = h.world.main_region.unwrap();
        let offline = h.world.regions.remove(&region).unwrap();
        h.tick(None);
        assert!(!h.tool.placer_cleanup_pending());
        assert_eq!(h.tool.object_placer.deferred.len(), 1);
        assert!(h.deletes.is_empty());
        assert!(h.tool.object_placer.retry_on_click.is_some());
        h.world.regions.insert(region, offline);
        for _ in 0..8 {
            h.tick(None);
            h.aim();
            h.pump(None);
        }
        assert_eq!(h.sends, 1, "a circuit loss and a new target must not rez a replacement");
        assert!(h.world.objects.index_of_uuid(&id).is_none());
        assert!(h.tool.object_placer.deferred.is_empty());
        assert_eq!(h.deletes.len(), 1);
    }

    #[test]
    fn arrange_object_measurement_from_a_real_receipt_survives_relogin_without_granting_admission() {
        let dir = std::env::temp_dir().join(format!("arrange-receipt-{}", Uuid::new_v4()));
        let mut h = Harness::new();
        h.tool.load_object_measurements(&dir, h.world.agent_id, "grid");
        h.aim();
        h.pump(None);
        h.ready();
        let item = h.tool.object_placer.receipt.as_ref().unwrap().item;
        let row = &h.world.inventory.items[&item];
        assert_eq!(h.tool.object_info.get(row).unwrap().cost.unwrap().displayed_li(), 1);

        let mut next = Harness::new();
        next.world.inventory.add_items(vec![row.clone()]);
        // Login inventory responses advance the generation after pack selection.
        // Refresh the pack as the real browser does before asking it for an offer.
        next.tool.object_placer.sources.refresh(&mut next.world.inventory);
        next.tool.object_placer.sources.apply_filter(vec![item]);
        assert_eq!(next.tool.object_placer.sources.current_item(&next.world), Some(item));
        next.tool.load_object_measurements(&dir, next.world.agent_id, "grid");
        let deadline = Instant::now() + Duration::from_secs(5);
        while next.tool.object_info.get(&next.world.inventory.items[&item]).is_none() {
            next.tool.update_placer_receipt(&next.world, next.now);
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(next.tool.historical_arrange_bounds(&next.world, item).is_some());
        assert_eq!(next.tool.object_placer.admission_estimate(item), None);
        next.tool.object_placer.max_li = Some(8);
        next.aim();
        next.pump(None);
        assert_eq!(next.sends, 0, "a historical measurement cannot authorize a strict-limit rez");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn placer_unknown_first_use_limit_and_held_copy_capacity_are_distinct() {
        let mut h = Harness::new();
        h.tool.object_placer.max_li = Some(8);
        h.aim();
        h.pump(None);
        assert_eq!(h.sends, 0);
        h.tool.object_placer.max_li = None;
        h.aim();
        h.pump(None);
        h.ready();
        let r = h.tool.object_placer.receipt.as_ref().unwrap();
        assert_eq!(h.tool.object_placer.estimate(r.item), Some(1));
        assert_eq!(h.tool.placer_receipt_budget(), Some((340, Some(1))));
        h.tool.object_placer.max_li = Some(1);
        h.click();
        assert_eq!(h.sends, 1);
        assert!(h.tool.object_placer.receipt.is_none());
    }

    #[test]
    fn placer_delayed_ack_after_exit_only_removes_the_bound_copy() {
        let mut h = Harness::new();
        h.aim();
        // The request is in flight when the user switches away.
        h.tool.object_placer.exit_tool();
        h.pump(None);
        for _ in 0..5 {
            h.tick(None);
        }
        assert_eq!(h.sends, 1);
        assert_eq!(h.deletes.len(), 1);
        assert!(h.transforms.is_empty() && h.tool.object_placer.receipt.is_none());
    }

    #[test]
    fn placer_move_has_stable_birth_offset_and_coalesces_identical_frames() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        h.point.x += 0.5;
        h.now += Duration::from_millis(200);
        h.aim();
        h.pump(None);
        let n = h.transforms.len();
        let position = h.transforms.last().unwrap().position;
        h.now += Duration::from_millis(1000);
        h.aim();
        h.pump(None);
        h.aim();
        h.pump(None);
        assert_eq!(h.transforms.len(), n);
        assert_eq!(h.transforms.last().unwrap().position, position);
    }
    #[test]
    fn selected_verified_world_reference_loads_without_a_second_calibration_rez() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        h.click();
        let root = h.tool.object_placer.samples[&h.first].root;
        let key = h.world.objects.get(h.world.objects.index_of_uuid(&root).unwrap()).unwrap().key;
        h.tool.object_placer = Default::default();
        let index = h.world.objects.index_of_uuid(&root).unwrap();
        h.world.objects.get_mut(index).unwrap().scale *= 0.5; // pre-existing edited copy
        h.tool.selection = vec![key];
        let mut props = h.tool.props.remove(&root).unwrap();
        let cost = h.tool.costs.objects.remove(&root).unwrap();
        let owner = props.owner_id;
        props.owner_id = Uuid::new_v4();
        h.tool.props.insert(root, props);
        h.tool.observe_selected_placer_sources(&h.world);
        assert!(h.tool.object_placer.samples.is_empty());
        h.tool.props.get_mut(&root).unwrap().owner_id = owner;
        h.tool.object_placer.next_observation = None;
        h.tool.observe_selected_placer_sources(&h.world);
        assert_eq!(h.tool.object_placer.samples[&h.first].root, root);
        assert_eq!(h.tool.object_placer.estimate(h.first), None);
        h.tool.costs.objects.insert(root, cost);
        h.tool.object_placer.next_observation = None;
        h.tool.observe_selected_placer_sources(&h.world);
        assert_eq!(h.tool.object_placer.estimate(h.first), Some(1));
        assert_eq!(h.tool.object_placer.admission_estimate(h.first), None);
        assert!(!h.tool.object_placer.scale_available(&h.world, h.first));
        h.tool.object_placer.sources.select(&h.world.inventory, h.first);
        h.tool.object_placer.max_li = Some(8);
        h.tool.object_placer.allow_unmeasured = true;
        h.tick(None);
        h.aim();
        h.pump(None);
        assert_eq!(h.sends, 1);
    }

    #[test]
    fn overwritten_inventory_with_hidden_asset_ids_loses_its_size_quotes() {
        let mut h = Harness::new();
        h.world.inventory.items.get_mut(&h.first).unwrap().asset_id = Uuid::nil();
        h.tool.object_placer.sources.select(&h.world.inventory, h.first);
        h.aim();
        h.pump(None);
        h.ready();
        h.click();
        assert_eq!(h.tool.object_placer.admission_estimate(h.first), Some(1));
        let row = h.world.inventory.items[&h.first].clone();
        h.world.inventory.items.insert(h.first, row); // same visible metadata, a fresh server row
        h.tool.object_placer.max_li = Some(8);
        h.tick(None);
        h.aim();
        h.pump(None);
        assert_eq!(h.tool.object_placer.admission_estimate(h.first), None);
        assert_eq!(h.sends, 1);
    }
    #[test]
    fn placer_panel_applies_heading_offset_and_random_rotation_to_the_held_uuid() {
        let mut h = Harness::new();
        let at = Vec3::new(140., 130., 25.);
        let eye = at + Vec3::Z * 45.;
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1., 1., 0.1)
            * glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        h.tool.cam = super::super::geom::Cam::new(eye, at, projection, 1., 600., 600., 1.);
        let scene = Scene::new(std::env::temp_dir(), h.world.avatar_lib.clone());
        let settings = BuildSettings::default();
        let viewport = (300., 300.);
        let panel = (550., 50.);
        h.tool.object_placer.set_current_heading(45.);
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), viewport, Mods::default(), false);
        h.point = h.tool.object_placer.aim.unwrap().contact;
        h.pump(None);
        h.ready();
        h.tool
            .placer_hover(&h.world, &settings, Some(&scene), viewport, Mods::default(), false);
        let (idx, initial) = h.tool.placer_visual_pose(&h.world).unwrap();
        let normal = h.tool.object_placer.aim.unwrap().normal;
        h.tool.object_placer.set_current_offset(h.first, 1.25);
        h.tool.placer_hover(&h.world, &settings, Some(&scene), panel, Mods::default(), true);
        let (same, edited) = h.tool.placer_visual_pose(&h.world).unwrap();
        let authored = h.tool.object_placer.samples[&h.first].authored_rotation;
        assert_eq!(idx, same);
        let aim = h.tool.object_placer.aim.unwrap();
        assert!(aim.contact.abs_diff_eq(h.point, 0.001));
        assert!(initial.w_axis.truncate().distance(edited.w_axis.truncate()) > 0.5);
        assert!(
            edited
                .to_scale_rotation_translation()
                .1
                .angle_between(Quat::from_rotation_z(45_f32.to_radians()) * authored)
                .abs()
                < 0.001
        );
        h.tool.object_placer.random_rotation = true;
        h.tool.object_placer.follow_slope = true;
        h.tool.placer_hover(&h.world, &settings, Some(&scene), panel, Mods::default(), true);
        let (_, random_pose) = h.tool.placer_visual_pose(&h.world).unwrap();
        let chosen = h.tool.object_placer.variation.as_ref().unwrap().angle;
        let aligned = Quat::from_rotation_arc(Vec3::Z, normal) * Quat::from_rotation_z(chosen) * authored;
        assert!(random_pose.to_scale_rotation_translation().1.angle_between(aligned).abs() < 0.001);

        // No scaled cost has been measured for this item. With enough
        // headroom and no LI cap its first resize already appears on screen.
        h.tool.object_placer.random_scale = true;
        h.tool.object_placer.previous_variation = Some((chosen, ORIGINAL));
        if let Some((_, _, _, sent)) = h.tool.object_placer.receipt.as_mut().unwrap().last_pose.as_mut() {
            *sent = Instant::now() - Duration::from_millis(100);
        }
        h.tool.placer_hover(&h.world, &settings, Some(&scene), panel, Mods::default(), true);
        let size = h.tool.object_placer.aim.unwrap().size;
        assert_ne!(size, ORIGINAL);
        let expected = h.tool.object_placer.samples[&h.first].authored_size * factor(size);
        assert_eq!(h.tool.object_placer.receipt.as_ref().unwrap().awaiting_size, Some(expected));
        let drawn = h.tool.placer_visual_pose(&h.world).unwrap().1;
        assert!(drawn.to_scale_rotation_translation().0.abs_diff_eq(expected, 0.001));
        h.tool.placer_hover(&h.world, &settings, Some(&scene), panel, Mods::default(), true);
        assert!(h.tool.placer_visual_pose(&h.world).unwrap().1.abs_diff_eq(drawn, 0.001));
        assert_eq!(h.sends, 1);
    }

    #[test]
    fn placer_scale_feedback_belongs_to_the_held_copy() {
        let mut h = Harness::new();
        assert_eq!(h.tool.object_placer.scale_availability(&h.world, h.first), PlacementScale::Waiting);
        h.aim();
        h.pump(None);
        h.ready();
        assert_eq!(h.tool.object_placer.scale_availability(&h.world, h.first), PlacementScale::Ready);
        let uuid = h.tool.staged_placer_root().unwrap();
        let root = h.world.objects.index_of_uuid(&uuid).unwrap();
        h.world.objects.get_mut(root).unwrap().update_flags &= !crate::ui::context::flags::OBJECT_MODIFY;
        assert_eq!(
            h.tool.object_placer.scale_availability(&h.world, h.first),
            PlacementScale::Restricted
        );
        h.tool.object_placer.receipt = None;
        assert_eq!(h.tool.object_placer.scale_availability(&h.world, h.first), PlacementScale::Waiting);
    }

    #[test]
    fn placer_variation_is_stable_during_aim_and_changes_only_on_the_next_draw() {
        let item = Uuid::new_v4();
        let mut p = ObjectPlacer {
            random_rotation: true,
            random_scale: true,
            ..Default::default()
        };
        p.set_current_heading(70.);
        let first = p.sample_angle(item);
        let size = p.sample_size(item);
        for _ in 0..20 {
            assert_eq!(p.sample_angle(item), first);
            assert_eq!(p.sample_size(item), size);
        }
        p.random_scale = false;
        p.random_rotation = false;
        assert_eq!(p.sample_angle(item), 70_f32.to_radians());
        assert_eq!(p.sample_size(item), ORIGINAL);
        p.random_scale = true;
        p.random_rotation = true;
        assert_eq!(p.sample_angle(item), first);
        assert_eq!(p.sample_size(item), size);
        p.previous_variation = Some((first, size));
        p.variation = None;
        let next = p.sample_angle(item);
        let separation = (next - first).rem_euclid(std::f32::consts::TAU).to_degrees();
        assert!((14.99..=345.01).contains(&separation));
        assert_ne!(p.sample_size(item), size);
        p.min_scale_percent = ORIGINAL;
        p.max_scale_percent = ORIGINAL;
        assert_eq!(p.sample_size(item), ORIGINAL);
    }

    #[test]
    fn placer_manual_heading_survives_stamps_and_source_changes_until_reset() {
        let mut p = ObjectPlacer::default();
        let first = Uuid::new_v4();
        let next = Uuid::new_v4();
        p.set_current_heading(35.);
        assert_eq!(p.current_heading(), 35.);
        assert_eq!(p.sample_angle(first), 35_f32.to_radians());
        p.random_rotation = true;
        let random = p.sample_angle(first);
        p.random_rotation = false;
        assert_eq!(p.sample_angle(first), 35_f32.to_radians());
        p.random_rotation = true;
        assert_eq!(p.sample_angle(first), random);
        p.random_rotation = false;
        assert_eq!(p.sample_angle(next), 35_f32.to_radians());
        p.variation = None;
        p.set_current_heading(52.);
        assert_eq!(p.sample_angle(first), 52_f32.to_radians());
        p.variation = None; // a committed copy drops its draw
        assert_eq!(p.sample_angle(first), 52_f32.to_radians());
        p.reset_rotation();
        p.variation = None;
        assert_eq!(p.sample_angle(first), 0.);
    }

    #[test]
    fn layout_locked_axes_survive_seeded_draws_and_saved_recipe_roundtrip() {
        let authored = Vec3::new(2., 4., 6.);
        let mut recipe = LayoutTransform {
            scale_percent: 150,
            random_scale: true,
            random_rotation: true,
            min_scale_percent: 62,
            max_scale_percent: 225,
            ..Default::default()
        };
        recipe.set_axis(0, 4.);
        recipe.toggle_lock(2, recipe.dimensions(authored).z);
        let saved = serde_json::to_string(&recipe).unwrap();
        let restored: LayoutTransform = serde_json::from_str(&saved).unwrap();
        assert!(restored.valid());
        let samples: Vec<_> = (0..12).map(|slot| recipe.slot_pose(123, slot, authored)).collect();
        assert!(samples.windows(2).any(|s| s[0].0 != s[1].0 && s[0].1.y != s[1].1.y));
        for (slot, &(angle, size)) in samples.iter().enumerate() {
            assert_eq!(restored.slot_pose(123, slot, authored), (angle, size));
            assert_eq!(size.z, 9.);
        }
        recipe.reset_scale();
        assert_eq!(recipe.dimensions(authored), Vec3::new(2., 4., 9.));
        recipe.set_axis(2, 12.);
        assert_eq!(recipe.dimensions(authored).z, 9.);
        recipe.toggle_lock(2, 9.);
        recipe.scale_percent = 200;
        assert_eq!(recipe.dimensions(authored), Vec3::new(4., 8., 18.));
    }

    #[test]
    fn group_stretch_rescales_saved_line_recipe_and_locked_dimensions() {
        let mut recipe = LayoutTransform {
            scale_percent: 150,
            random_scale: true,
            random_rotation: true,
            min_scale_percent: 70,
            max_scale_percent: 230,
            ..Default::default()
        };
        let authored = Vec3::new(3., 4., 5.);
        recipe.set_axis(0, 9.);
        recipe.toggle_lock(2, 7.5);
        let stretched = recipe.rescaled_for_group(2.);
        assert!(stretched.valid());
        assert_eq!(stretched.scale_percent, 300);
        assert_eq!((stretched.min_scale_percent, stretched.max_scale_percent), (140, 460));
        assert_eq!(stretched.axes.dimensions_at_percent[0], Some((18., 300)));
        assert_eq!(stretched.axes.locked_metres[2], Some(15.));
        assert_eq!(stretched.dimensions(authored), recipe.dimensions(authored) * 2.);
        for slot in 0..24 {
            let (angle, before) = recipe.slot_pose(230, slot, authored);
            let (after_angle, after) = stretched.slot_pose(230, slot, authored);
            assert_eq!(angle, after_angle);
            assert_eq!(after.z, before.z * 2.);
            // Both endpoints and the chosen value are represented as integer percentages.
            assert!((after - 2. * before).abs().max_element() <= 0.061);
        }
    }

    #[test]
    fn placer_axis_lock_applies_to_live_aim_and_next_copy_and_can_undo() {
        let item = Uuid::new_v4();
        let authored = Vec3::new(2., 3., 4.);
        let mut p = ObjectPlacer::default();
        p.sample_angle(item);
        let before = p.preview_edit_state();
        let old = p.panel_transform(Some(item));
        let mut edit = old;
        edit.toggle_lock(1, 3.);
        p.apply_panel_transform(Some(item), old, edit);
        p.finish_preview_edit(before, None);
        assert!(p.undo_preview_edit(false));
        assert!(!p.panel_transform(Some(item)).locked(1));
        assert!(p.undo_preview_edit(true));
        p.set_current_scale_percent(180);
        p.set_axis_metres(item, 1, 8.);
        assert_eq!(p.effective_axes(Some(item)).dimensions(authored, 180).y, 3.);
        p.variation = None;
        p.random_scale = true;
        p.min_scale_percent = 200;
        p.max_scale_percent = 200;
        p.sample_angle(item);
        let size = p.sample_size(item);
        assert_eq!(p.effective_axes(Some(item)).dimensions(authored, size), Vec3::new(4., 3., 8.));
    }

    #[test]
    fn placer_axis_edits_preserve_proportions_and_reset_each_copy_to_its_inventory_transform() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let p = &mut h.tool.object_placer;
        let item = h.first;
        let authored = p.samples[&item].authored_size;
        p.random_rotation = true;
        p.random_scale = true;
        p.min_scale_percent = 125;
        p.max_scale_percent = 125;
        p.sample_angle(item);
        let size = p.sample_size(item);
        p.aim.as_mut().unwrap().size = size;
        assert_eq!(p.current_axis_metres(item, 2), Some(authored.z * 1.25));
        p.set_axis_metres(item, 2, 2.5);
        p.set_current_scale_percent(150);
        assert_eq!(p.current_axis_metres(item, 2), Some(3.));
        assert_eq!(p.current_axis_metres(item, 0), Some(authored.x * 1.50));
        assert!(p.scale_changed(item));
        p.set_current_heading(42.);
        p.reset_rotation();
        assert_eq!(p.current_heading(), 0.);
        p.reset_scale();
        assert_eq!(p.current_dimensions(item), Some(authored));
        assert!(!p.scale_changed(item));
        assert!(p.random_rotation && p.random_scale);
        p.random_rotation = false;
        p.random_scale = false;
        p.set_current_heading(37.);
        p.variation = None;
        p.sample_angle(item);
        assert_eq!(p.current_heading(), 37.);
        assert_eq!(p.sample_size(item), ORIGINAL);
    }

    #[test]
    fn placer_rejects_out_of_region_size_and_restores_authored_rotation_on_the_slope() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let item = h.first;
        let p = &mut h.tool.object_placer;
        let authored = Quat::from_rotation_y(0.65) * Quat::from_rotation_x(0.2);
        p.samples.get_mut(&item).unwrap().authored_rotation = authored;
        p.sample_angle(item);
        p.set_current_heading(80.);
        p.set_axis_metres(item, 0, h.world.prim_limits().max * 2.);
        let mut aim = p.aim.unwrap();
        aim.axes = p.variation.as_ref().unwrap().edits.axes;
        assert!(!h.tool.follow_preview(&h.world, aim, h.now, true));
        assert!(h.tool.object_placer.receipt.as_ref().unwrap().awaiting_size.is_none());
        let p = &mut h.tool.object_placer;
        p.reset_scale();
        p.reset_rotation();
        let slope = Quat::from_rotation_x(0.44);
        aim.turn = slope * Quat::from_rotation_z(p.sample_angle(item));
        aim.rotation = None;
        aim.axes = p.variation.as_ref().unwrap().edits.axes;
        aim.size = p.sample_size(item);
        assert!(h.tool.follow_preview(&h.world, aim, h.now, true));
        let (_, rotation, _) = h.tool.object_placer.visual_pose.unwrap().1.to_scale_rotation_translation();
        assert!(rotation.angle_between((slope * authored).normalize()).abs() < 0.001);
        assert!(h.tool.status.is_empty());
    }

    #[test]
    fn placer_quote_for_a_uniform_size_does_not_authorize_a_stretched_axis() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let p = &mut h.tool.object_placer;
        let id = h.first;
        p.sample_angle(id);
        p.set_current_scale_percent(110);
        let authored = p.samples[&id].authored_size;
        let original_size = authored * factor(110);
        p.samples.get_mut(&id).unwrap().quotes.insert(dimension_key(original_size), 7);
        p.aim.as_mut().unwrap().size = 110;
        assert_eq!(p.admission_estimate(id), Some(7));
        p.set_axis_metres(id, 0, authored.x * 0.75);
        p.aim.as_mut().unwrap().axes = p.variation.as_ref().unwrap().edits.axes;
        assert_eq!(p.admission_estimate(id), None);
        let stretched = p.current_dimensions(id).unwrap();
        p.samples.get_mut(&id).unwrap().quotes.insert(dimension_key(stretched), 18);
        assert_eq!(p.admission_estimate(id), Some(18));
        assert_eq!(p.samples[&id].quote(original_size), Some(7));
    }

    #[test]
    fn placer_final_resize_echo_preserves_the_manually_adjusted_live_matrix() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let id = h.tool.object_placer.staged_item().unwrap();
        let r = h.tool.object_placer.receipt.as_ref().unwrap();
        let root = r.root.unwrap();
        let authored = h.tool.object_placer.samples[&id].authored_size;
        let p = &mut h.tool.object_placer;
        p.random_rotation = true;
        p.random_scale = true;
        p.min_scale_percent = 115;
        p.max_scale_percent = 115;
        let mut first = p.aim.unwrap();
        first.rotation = Some(Quat::from_rotation_z(p.sample_angle(id)));
        first.size = p.sample_size(id);
        p.last_world = Some(((first.contact + Vec3::Z, -Vec3::Z), p.sources.selected, id));
        h.now += Duration::from_millis(200);
        assert!(!h.tool.follow_preview(&h.world, first, h.now, false));
        assert_eq!(h.tool.object_placer.receipt.as_ref().unwrap().awaiting_size, Some(authored * 1.15));
        h.tool.object_placer.set_current_heading(81.);
        h.tool.object_placer.set_current_scale_percent(122);
        let changed_y = authored.y * 0.67;
        h.tool.object_placer.set_axis_metres(id, 1, changed_y);
        let mut edited = first;
        edited.rotation = Some(Quat::from_rotation_z(h.tool.object_placer.sample_angle(id)));
        edited.size = h.tool.object_placer.sample_size(id);
        edited.axes = h.tool.object_placer.variation.as_ref().unwrap().edits.axes;
        edited.root += Vec3::Z * 0.08;
        h.now += Duration::from_millis(100);
        h.tool.follow_preview(&h.world, edited, h.now, false);
        h.tool.object_placer.aim = Some(edited);
        h.tool.placer_down(&h.world, (400., 300.), Mods::default());
        h.tool.commit_placer_press(&h.world, h.now);
        let pinned = h.tool.object_placer.released.expect("click waits for the first resize");
        assert_eq!(pinned.aim.size, 122);
        assert_eq!(pinned.aim.rotation, edited.rotation);
        assert!(h.tool.object_placer.receipt.is_some());
        // Deliver the initial resize, then flush the final pinned size.
        h.pump(None);
        for _ in 0..8 {
            h.tick(None);
            if let Some(cmd) = h.tool.object_placer.parcel.track(&h.world, Some(edited.root), h.now) {
                h.tool.send(cmd);
                h.pump(None);
            }
            if h.tool.follow_preview(&h.world, pinned.aim, h.now, true) {
                h.tool.keep_placer_copy(&h.world, pinned.aim, h.now);
                break;
            }
            h.pump(None);
        }
        h.pump(None);
        assert!(
            h.tool.object_placer.receipt.is_none(),
            "final size, parcel and object identity acknowledged"
        );
        let (index, pose) = h.tool.take_committed_placer_pose(&h.world).unwrap();
        let object = h.world.objects.get(index).unwrap();
        let (size, rotation, position) = pose.to_scale_rotation_translation();
        assert_eq!(object.full_id, root);
        let expected = Vec3::new(authored.x * 1.22, changed_y, authored.z * 1.22);
        assert!(same_dimensions(size, expected));
        assert!(
            h.transforms
                .iter()
                .any(|update| update.scale.is_some_and(|s| same_dimensions(s, expected)) && !update.uniform)
        );
        assert!(same_dimensions(size, object.scale));
        assert!(edited.rotation.unwrap().angle_between(rotation).abs() < 0.001);
        assert!(object.rotation.angle_between(rotation).abs() < 0.001);
        assert!(position.abs_diff_eq(edited.root, 0.001));
        assert!(h.tool.object_placer.variation.is_none());
    }

    #[test]
    fn placer_axis_uses_world_z_or_the_unit_surface_normal_for_both_offset_directions() {
        let normal = Vec3::new(0.6, 0.0, 0.8);
        for height in [0.01, -0.01, 1.75, -1.75] {
            assert_eq!(placement_axis(false, normal) * height, Vec3::Z * height);
            assert!((placement_axis(true, normal * 2.) * height).abs_diff_eq(normal * height, 1e-6));
        }
        assert!(!same_dimensions(Vec3::splat(0.01), Vec3::splat(0.0101)));
    }

    #[test]
    fn placer_random_pose_overrides_survive_release_and_escape_only_reverts_the_active_gesture() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let p = &mut h.tool.object_placer;
        p.random_rotation = true;
        p.random_scale = true;
        p.min_scale_percent = 117;
        p.max_scale_percent = 117;
        let first = p.sample_angle(h.first).to_degrees();
        let size = p.sample_size(h.first);
        assert_eq!(size, 117);
        p.aim.as_mut().unwrap().size = size;
        let anchor = p.aim.unwrap().contact;
        p.last_world = Some(((anchor + Vec3::Z, -Vec3::Z), p.sources.selected, h.first));
        assert!(p.begin_adjustment(&h.world, PlacementAdjustment::Rotation));
        p.adjust_by(&h.world, PlacementAdjustment::Rotation, 32., 500.);
        p.finish_adjustment(false);
        let edited = (first - 16.).rem_euclid(360.);
        assert!((p.current_heading() - edited).abs() < 0.001);
        assert!(p.begin_adjustment(&h.world, PlacementAdjustment::Offset));
        assert_eq!(p.adjustment_contact(), Some(anchor));
        p.adjust_by(&h.world, PlacementAdjustment::Offset, 100., -8.);
        assert!((p.current_offset(h.first) - 0.08).abs() < 0.0001);
        p.finish_adjustment(false);
        assert!(p.begin_adjustment(&h.world, PlacementAdjustment::Scale));
        p.adjust_by(&h.world, PlacementAdjustment::Scale, 0., -20.);
        assert_eq!(p.sample_size(h.first), 127);
        p.finish_adjustment(true);
        assert_eq!(p.sample_size(h.first), 117);
        assert!((p.current_offset(h.first) - 0.08).abs() < 0.0001);
        p.set_current_scale_percent(122);
        p.random_rotation = false;
        p.random_scale = false;
        assert_eq!(p.sample_angle(h.first), 0., "return to the manual heading");
        assert_eq!(p.sample_size(h.first), 122);
        p.random_rotation = true;
        p.random_scale = true;
        assert!((p.sample_angle(h.first).to_degrees() - edited).abs() < 0.001);
        assert_eq!(p.sample_size(h.first), 122);
        assert!(!p.adjusting());
    }

    #[test]
    fn placer_uses_original_inventory_offsets_for_pack_links_and_only_saves_accepted_edits() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let p = &mut h.tool.object_placer;
        let id = h.first;
        let alias = h.world.inventory.folders[&h.source]
            .items
            .iter()
            .find(|&&row| super::super::object_placer_source::object(&h.world.inventory, row) == Some(id))
            .copied()
            .unwrap();
        p.set_current_offset(id, -0.12);
        p.sample_angle(id);
        let contact = p.aim.unwrap().contact;
        p.last_world = Some(((contact + Vec3::Z, -Vec3::Z), p.sources.selected, id));
        assert!(p.begin_adjustment(&h.world, PlacementAdjustment::Offset));
        p.adjust_by(&h.world, PlacementAdjustment::Offset, 0., 5.);
        assert!((p.current_offset(id) + 0.17).abs() < 1e-6);
        p.finish_adjustment(true);
        assert_eq!(p.current_offset(id), -0.12);

        assert!(p.begin_adjustment(&h.world, PlacementAdjustment::Offset));
        p.adjust_by(&h.world, PlacementAdjustment::Offset, 0., -2.);
        p.finish_adjustment(false);
        p.variation = None;
        p.sources.choose_member(&h.world.inventory, h.second);
        assert_eq!(p.sources.current_item(&h.world), Some(h.second));
        assert_eq!(p.prepare_offset(h.second), Some(0.));
        p.sources.select(&h.world.inventory, alias);
        p.sources.refresh(&mut h.world.inventory);
        let original = p.sources.current_item(&h.world).unwrap();
        assert_eq!(original, id);
        assert!((p.prepare_offset(original).unwrap() + 0.10).abs() < 1e-6);
    }

    #[test]
    fn placer_capped_random_requires_a_quote_for_the_exact_scale_and_rejects_stale_cost_replies() {
        let mut h = Harness::new();
        h.aim();
        h.pump(None);
        h.ready();
        let p = &mut h.tool.object_placer;
        p.max_li = Some(8);
        p.random_scale = true;
        p.min_scale_percent = 110;
        p.max_scale_percent = 150;
        p.sample_angle(h.first);
        let sample = p.samples.get_mut(&h.first).unwrap();
        sample.quotes.extend([
            (dimension_key(sample.authored_size * factor(110)), 12),
            (dimension_key(sample.authored_size * factor(127)), 8),
        ]);
        assert_eq!(p.sample_size(h.first), 127);
        let r = p.receipt.as_mut().unwrap();
        let id = r.root.unwrap();
        r.cost_tag = Some(37);
        assert!(!p.accepts_cost_reply(id, 36));
        assert!(p.accepts_cost_reply(id, 37));
        p.receipt.as_mut().unwrap().awaiting_size = Some(Vec3::splat(1.27));
        assert!(!p.accepts_cost_reply(id, 37));
    }

    #[test]
    fn held_input_uses_precision_move_rotate_and_bounded_scale_steps() {
        let time = Instant::now();
        let mut press = Press {
            item: Uuid::new_v4(),
            down: (200., 100.),
            last: (200., 100.),
            aim: (200., 100.),
            at: time,
            yaw: 0.,
            adjusting: false,
            stretch: 0.,
        };
        let mut fast = press;
        assert!(!fast.update((212., 100.), 1., false, false, time + Duration::from_millis(10)));
        let held = time + Duration::from_millis(320);
        assert!(press.update((200., 100.), 1., false, false, held));
        assert!(press.adjusting);
        assert!(press.update((240., 120.), 1., false, false, held));
        assert_eq!(press.aim, (210., 105.));
        assert!(press.update((260., 120.), 1., true, false, held));
        assert!((press.yaw.to_degrees() - 10.).abs() < 0.001);
        assert!(press.update((360., 120.), 1., true, true, held));
        assert_eq!(press.stretch, 50.);
        assert!(press.update((100., 120.), 1., true, true, held));
        assert_eq!(press.stretch, -50.);
        assert_eq!(press.aim, (210., 105.));
    }

    // The seam runs north to south at x=144. Parcel IDs differ even when
    // two parcels share the same landowner's regional capacity pool.
    fn parcel_side(h: &mut Harness, east: bool, owner: Uuid, flags: u32, used: i32, limit: i32) {
        let mut bitmap = vec![0; 512];
        for y in 0..64 {
            for x in 0..64 {
                if (x >= 36) == east {
                    let bit = x + y * 64;
                    bitmap[bit / 8] |= 1 << (bit % 8);
                }
            }
        }
        h.world.parcel = Some(Arc::new(ParcelInfo {
            local_id: if east { 2 } else { 1 },
            owner_id: owner,
            flags,
            sim_total_prims: used,
            sim_max_prims: limit,
            bitmap,
            ..Default::default()
        }));
        h.point.x = if east { 148. } else { 140. };
        h.tool.object_placer.parcel.invalidate();
        h.now += Duration::from_secs(1);
    }

    #[test]
    fn placer_parcel_hover_preserves_identity_across_sixty_crossings_and_cancel_removes_only_that_copy() {
        let mut h = Harness::new();
        let owner = h.world.agent_id;
        parcel_side(&mut h, false, owner, 0, 340, 800);
        h.ready();
        let root = h.tool.staged_placer_root().unwrap();
        let local = h
            .world
            .objects
            .get(h.world.objects.index_of_uuid(&root).unwrap())
            .unwrap()
            .key
            .local_id;
        let flags = aurora_net::parcel_flags::CREATE_OBJECTS | aurora_net::parcel_flags::ALLOW_ALL_OBJECT_ENTRY;
        let other = Uuid::new_v4();
        for step in 0..60 {
            let east = step % 2 == 0;
            parcel_side(&mut h, east, if east { other } else { owner }, flags, 340, 800);
            h.aim();
            h.tick(None);
            assert_eq!(h.tool.staged_placer_root(), Some(root));
            assert_eq!(h.sends, 1);
            assert!(h.deletes.is_empty());
        }
        assert!(
            h.transforms.iter().all(|t| t.position.is_none_or(|p| p.x < 144.)),
            "hover only draws the copy over the neighboring parcel"
        );
        h.tool.cancel_placer_for_exit_at(&h.world, h.now);
        // Drop the first DeRez as though its circuit lost the packet. Verify
        // both the frame immediately following exit and an overdue retry on
        // the same monotonic timeline used for the sixty crossings above.
        let mut dropped = Vec::new();
        h.tool.out.retain(|command| {
            if let NetCommand::Build(BuildCmd::DeRez { local_ids, .. }) = command {
                dropped.extend_from_slice(local_ids);
                return false;
            }
            true
        });
        assert_eq!(dropped, [local]);
        h.tick(None);
        assert!(h.deletes.is_empty());
        assert!(h.world.objects.index_of_uuid(&root).is_some());
        h.now += REPLY_TIMEOUT;
        h.tick(None);
        assert_eq!(h.deletes, [local]);
        assert!(h.world.objects.index_of_uuid(&root).is_none());
        assert_eq!(h.sends, 1);
    }

    #[test]
    fn placer_parcel_click_requires_build_and_entry_rights_and_available_destination_capacity() {
        let mut h = Harness::new();
        let owner = h.world.agent_id;
        let other = Uuid::new_v4();
        let build = aurora_net::parcel_flags::CREATE_OBJECTS;
        let entry = aurora_net::parcel_flags::ALLOW_ALL_OBJECT_ENTRY;
        parcel_side(&mut h, false, owner, 0, 340, 800);
        h.ready();
        let root = h.tool.staged_placer_root().unwrap();
        for (flags, used, limit) in [(build, 20, 800), (entry, 20, 800), (build | entry, 800, 800)] {
            parcel_side(&mut h, true, other, flags, used, limit);
            h.aim();
            h.click();
            assert_eq!(h.tool.staged_placer_root(), Some(root));
            assert_eq!(h.sends, 1);
            assert!(h.deletes.is_empty());
            assert!(h.transforms.iter().all(|u| u.position.is_none_or(|p| p.x < 144.)));
        }
        parcel_side(&mut h, false, owner, 0, 340, 800);
        h.aim();
        h.click();
        assert!(h.tool.staged_placer_root().is_none());
        assert!(h.world.objects.index_of_uuid(&root).is_some());
        assert_eq!(h.sends, 1);
        assert!(h.deletes.is_empty());
    }

    #[test]
    fn placer_parcel_footer_prices_the_target_size_without_charging_the_staging_parcel_twice() {
        let mut h = Harness::new();
        let owner = h.world.agent_id;
        parcel_side(&mut h, false, owner, 0, 340, 800);
        h.ready();
        let entry = aurora_net::parcel_flags::ALLOW_ALL_OBJECT_ENTRY | aurora_net::parcel_flags::CREATE_OBJECTS;
        parcel_side(&mut h, true, Uuid::new_v4(), entry, 80, 800);
        h.aim();
        let before = h.tool.object_placer.parcel.display_reading().unwrap().0;
        let p = &mut h.tool.object_placer;
        let aim = p.aim.as_mut().unwrap();
        aim.size = 175;
        let sample = p.samples.get_mut(&aim.item).unwrap();
        let size = dimension_key(aim.dimensions(sample.authored_size));
        sample.quotes.remove(&size);
        assert_eq!(h.tool.placer_receipt_budget(), Some((before, None)));
        h.tool.object_placer.samples.get_mut(&h.first).unwrap().quotes.insert(size, 13);
        assert_eq!(h.tool.placer_receipt_budget(), Some((before, Some(13))));
    }

    #[test]
    fn placer_parcel_change_during_a_delayed_birth_never_requests_another_copy() {
        let mut h = Harness::new();
        let owner = h.world.agent_id;
        parcel_side(&mut h, false, owner, 0, 340, 800);
        h.aim();
        let sent = std::mem::take(&mut h.tool.out);
        assert!(sent.iter().any(|c| matches!(c, NetCommand::Build(BuildCmd::RezInventory(_)))));
        h.now += REPLY_TIMEOUT + Duration::from_secs(1);
        h.tool.update_placer_receipt(&h.world, h.now);
        assert!(h.tool.object_placer.retry_on_click.is_some());
        let birth_request = h.tool.object_placer.receipt.as_ref().unwrap().sent_at;
        for east in [true, false, true] {
            parcel_side(&mut h, east, owner, 0, 340, 800);
            h.aim();
            h.tick(None);
            assert_eq!(h.sends, 0, "no replacement before delivering the original request");
            assert!(h.deletes.is_empty());
            assert_eq!(h.tool.object_placer.receipt.as_ref().unwrap().sent_at, birth_request);
        }
        h.tool.out.extend(sent);
        h.pump(None);
        for _ in 0..4 {
            h.tick(None);
            h.aim();
        }
        assert_eq!(h.sends, 1);
        assert!(h.deletes.is_empty());
        assert!(h.tool.staged_placer_root().is_some());
    }

    #[test]
    fn placer_parcel_transfer_commits_the_same_uuid_once_after_the_simulator_reports_the_clicked_pose() {
        let entry = aurora_net::parcel_flags::ALLOW_ALL_OBJECT_ENTRY | aurora_net::parcel_flags::CREATE_OBJECTS;
        for (shared_pool, close) in [(false, false), (true, false), (false, true)] {
            let mut h = Harness::new();
            let mine = h.world.agent_id;
            parcel_side(&mut h, false, mine, 0, 340, 800);
            h.ready();
            let uuid = h.tool.staged_placer_root().unwrap();
            let i = h.world.objects.index_of_uuid(&uuid).unwrap();
            let local = h.world.objects.get(i).unwrap().key.local_id;
            let dest_owner = if shared_pool { mine } else { Uuid::new_v4() };
            parcel_side(&mut h, true, dest_owner, entry, if shared_pool { 340 } else { 610 }, 800);
            h.aim();
            h.pump(None);
            let used = h.tool.object_placer.parcel.display_reading().unwrap().0;
            let expected_before = if shared_pool { used - 1 } else { used };
            assert_eq!(h.tool.placer_receipt_budget(), Some((expected_before, Some(1))));
            let before = h.transforms.len();
            let original = h.world.objects.get(i).unwrap().position;
            h.tool.placer_down(&h.world, (400., 300.), Mods::default());
            h.tool.commit_placer_press(&h.world, h.now);
            // Hold the real command before the demo simulator can acknowledge it.
            let queued = std::mem::take(&mut h.tool.out);
            assert_eq!(
                queued
                    .iter()
                    .filter(|c| matches!(c, NetCommand::Build(BuildCmd::Transform { .. })))
                    .count(),
                1
            );
            assert_eq!(h.tool.staged_placer_root(), Some(uuid));
            h.tick(None);
            assert_eq!(h.tool.staged_placer_root(), Some(uuid));
            assert_eq!(h.world.objects.get(i).unwrap().position, original);
            // A stale network report can fill the viewer object store with its
            // optimistic outgoing pose. Only a matching actual report can commit.
            let (region, edits) = queued
                .iter()
                .find_map(|cmd| match cmd {
                    NetCommand::Build(BuildCmd::Transform { handle, updates }) => Some((*handle, updates)),
                    _ => None,
                })
                .unwrap();
            let obj = h.world.objects.get(i).unwrap();
            let key = obj.key;
            let stale = crate::build::replace::demo_update(obj);
            h.world.objects.note_sent_transforms(region, edits, Instant::now());
            h.world.apply(NetEvent::ObjectUpdates {
                handle: region,
                objects: vec![stale],
            });
            assert!(h.world.objects.awaiting_transform(key));
            assert!(
                h.world
                    .objects
                    .get(i)
                    .unwrap()
                    .position
                    .abs_diff_eq(edits[0].position.unwrap(), 0.001)
            );
            h.tick(None);
            assert_eq!(h.tool.staged_placer_root(), Some(uuid));
            h.click();
            assert_eq!(
                h.transforms.len(),
                before,
                "a second click while the first transfer waits cannot issue another move"
            );
            if close {
                h.tool.set_tool(Tool::Edit);
                h.tool.cancel_placer_for_exit(&h.world);
                h.tick(None);
                assert!(
                    h.deletes.is_empty(),
                    "closing after a transfer click cannot retract the submitted move"
                );
            }
            h.tool.out.extend(queued);
            h.pump(None);
            h.tick(None);
            assert!(h.tool.staged_placer_root().is_none());
            if !close {
                let (placed, _) = h.tool.take_committed_placer_pose(&h.world).unwrap();
                assert_eq!(h.world.objects.get(placed).unwrap().full_id, uuid);
            }
            assert!(h.world.objects.get(i).is_some_and(|o| o.full_id == uuid && o.position.x >= 144.));
            assert_eq!(h.sends, 1);
            assert!(h.deletes.is_empty());
            assert_eq!(h.transforms.len(), before + 1);
            let final_move = h.transforms.last().unwrap();
            assert_eq!(final_move.local_id, local);
            assert!(final_move.position.is_some_and(|v| v.x >= 144.));
        }
    }

    #[test]
    fn unmeasured_click_and_capacity_guards() {
        assert!(!fits(None, None, false, 0, 800));
        assert!(!fits(None, Some(8), true, 0, 800));
        assert!(!fits(None, None, true, 737, 800));
        assert!(fits(None, None, true, 736, 800));
        assert!(fits(Some(8), Some(8), false, 792, 800));
        assert!(!fits(Some(9), Some(8), false, 0, 800));
        assert!(!fits(Some(8), None, false, 793, 800));
        assert!(!fits(Some(1), None, false, -1, 800));
        assert_eq!(measured(f32::NAN), None);
        assert_eq!(measured(4.1), Some(5));
    }
}
