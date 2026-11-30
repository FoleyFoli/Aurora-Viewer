//! The scene pick only looks up objects already in the resident's inventory.
//! Full properties follow the same selection-preserving query as Area Search.
use super::{BuildTool, menu_selectable, object_placer_source, root_of};
use crate::app::inventory_drag::placer_cargo;
use crate::ui::inventory::{RezzedOrigin, rezzed_origin};
use crate::world::World;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Context {
    agent: Uuid,
    region: Option<u64>,
}

impl Context {
    fn current(world: &World) -> Self {
        Self {
            agent: world.agent_id,
            region: world.main_region,
        }
    }
}

#[derive(Default)]
pub(crate) enum Sampler {
    #[default]
    Idle,
    Armed(Context),
    Waiting {
        context: Context,
        root: Uuid,
        deadline: Instant,
    },
    Choose {
        context: Context,
        matches: Vec<Uuid>,
        query: Option<String>,
        revision: Option<(String, u64)>,
    },
}

fn eligible(world: &World, id: Uuid) -> bool {
    object_placer_source::object(&world.inventory, id) == Some(id) && placer_cargo(world, id).is_some()
}

fn candidates(world: &World, name: &str, creator: Uuid) -> Vec<Uuid> {
    // Deliberately omit ItemID here. Even one inferred match needs confirmation.
    let mut ids = match rezzed_origin(&world.inventory, Uuid::nil(), name, creator) {
        RezzedOrigin::None => Vec::new(),
        RezzedOrigin::Item(id) => vec![id],
        RezzedOrigin::Items(ids) => ids,
    };
    ids.retain(|id| eligible(world, *id));
    ids
}

impl BuildTool {
    pub(crate) fn arrange_selection_summary(&mut self, world: &World) {
        let roots = self.placement_group.roots();
        let id = (roots.len() == 1).then(|| roots[0]);
        if self.object_placer.sources.summary_root == id || self.arrange_sample_busy() {
            return;
        }
        self.object_placer.sources.summary_root = id;
        if let Some(id) = id
            && !world.rlva.has("showinv")
            && let Some(i) = world.objects.index_of_uuid(&id).filter(|i| menu_selectable(world, *i, false))
            && let Some(o) = world.objects.get(i)
        {
            self.request_sample_properties(world, id, o.key);
        }
    }

    fn request_sample_properties(&mut self, world: &World, id: Uuid, key: crate::world::objects::ObjKey) {
        let now = Instant::now();
        if self.props.get(&id).is_some_and(|p| p.full)
            || self
                .object_placer
                .sources
                .properties_requested
                .is_some_and(|(last, when)| last == id && now.duration_since(when) < Duration::from_secs(4))
        {
            return;
        }
        self.object_placer.sources.properties_requested = Some((id, now));
        let commands = self.prim_properties_query(world, key);
        self.out.extend(commands);
    }

    pub(crate) fn arrange_sample_armed(&self) -> bool {
        matches!(self.object_placer.sources.sample, Sampler::Armed(_))
    }

    pub(crate) fn arrange_sample_busy(&self) -> bool {
        !matches!(self.object_placer.sources.sample, Sampler::Idle)
    }

    pub(crate) fn arrange_sample_cancel(&mut self) -> bool {
        self.clear_sample_hover();
        !matches!(std::mem::take(&mut self.object_placer.sources.sample), Sampler::Idle)
    }

    pub(in crate::build) fn arrange_sample_local(&mut self, world: &World, item: Uuid) {
        if let Sampler::Armed(context) = self.object_placer.sources.sample {
            if context != Context::current(world) || world.rlva.has("showinv") {
                self.arrange_sample_cancel();
                return;
            }
            self.clear_sample_hover();
            self.use_sample(world, item);
        }
    }

    pub(crate) fn can_use_scene_source(&self, world: &World, id: Uuid) -> bool {
        if !self.open
            || self.tool != super::Tool::ObjectPlacer
            || self.arrange_sample_busy()
            || world.teleporting
            || world.rlva.has("showinv")
            || world.rlva_drops_picks()
        {
            return false;
        }
        let Some(idx) = world.objects.index_of_uuid(&id) else {
            return false;
        };
        let root = root_of(world, idx);
        menu_selectable(world, root, false)
            && world.objects.get(root).is_some_and(|o| {
                o.parent_id == 0 && !o.is_avatar() && !o.full_id.is_nil() && !self.staged_placer_roots().any(|root| root == o.full_id)
            })
    }

    pub(crate) fn can_use_draft_source(&self, world: &World, item: Uuid) -> bool {
        self.open
            && self.local_mode
            && self.draft_context_matches(world)
            && !self.arrange_sample_busy()
            && !world.rlva.has("showinv")
            && !world.rlva_drops_picks()
            && eligible(world, item)
    }

    pub(crate) fn arrange_sample_begin(&mut self, world: &World) {
        if !world.rlva.has("showinv") {
            self.object_placer.sources.sample = Sampler::Armed(Context::current(world));
        }
    }

    fn choose_sample(&mut self, world: &World, matches: Vec<Uuid>) {
        self.object_placer.sources.sample = Sampler::Choose {
            context: Context::current(world),
            matches,
            query: None,
            revision: None,
        };
    }

    pub(crate) fn use_sample(&mut self, world: &World, id: Uuid) {
        if world.rlva.has("showinv") || !eligible(world, id) {
            self.choose_sample(world, Vec::new());
            return;
        }
        // Local tools consume the new source in place. Resetting to Ready here
        // would drop the Brush action, current guide or world selection.
        if self.local_mode {
            self.object_placer.sources.select_inline_sample(&world.inventory, id);
        } else {
            self.arrange_ready(world);
            self.object_placer.sources.select_sample(&world.inventory, id);
        }
    }

    pub(crate) fn arrange_sample_click(&mut self, world: &World, pick: Option<usize>) {
        let Sampler::Armed(context) = self.object_placer.sources.sample else {
            return;
        };
        if context != Context::current(world) || world.rlva.has("showinv") {
            self.arrange_sample_cancel();
            return;
        }
        let Some(index) = pick.map(|i| root_of(world, i)).filter(|i| menu_selectable(world, *i, false)) else {
            return;
        };
        let Some(o) = world
            .objects
            .get(index)
            .filter(|o| o.parent_id == 0 && !o.is_avatar() && !o.full_id.is_nil())
        else {
            return;
        };
        let id = o.full_id;
        if self.staged_placer_roots().any(|root| root == id) {
            return;
        }
        if let Some(item) = self
            .object_placer
            .recorded_source(world, id, o.key.region)
            .filter(|i| eligible(world, *i))
        {
            self.remember_eyedropper_visual(world, id);
            self.use_sample(world, item);
            return;
        }
        self.object_placer.sources.sample = Sampler::Waiting {
            context,
            root: id,
            deadline: Instant::now() + Duration::from_secs(5),
        };
        self.request_sample_properties(world, id, o.key);
        self.poll_arrange_sample(world);
    }

    pub(crate) fn poll_arrange_sample(&mut self, world: &World) {
        let context = match &self.object_placer.sources.sample {
            Sampler::Idle => return,
            Sampler::Armed(c) | Sampler::Waiting { context: c, .. } | Sampler::Choose { context: c, .. } => *c,
        };
        if context != Context::current(world) || world.rlva.has("showinv") {
            self.arrange_sample_cancel();
            return;
        }
        let Sampler::Waiting { root, deadline, .. } = self.object_placer.sources.sample else {
            return;
        };
        let Some(o) = world.objects.index_of_uuid(&root).and_then(|i| world.objects.get(i)) else {
            self.arrange_sample_cancel();
            return;
        };
        if let Some(props) = self.props.get(&root).filter(|p| p.full || Instant::now() >= deadline) {
            // Reuse a direct inventory identity only for the resident's own root.
            // Other owners' creator/name metadata describes candidates, never an entitlement.
            if props.full && props.owner_id == world.agent_id && o.owner_id == world.agent_id && eligible(world, props.item_id) {
                let item = props.item_id;
                self.remember_eyedropper_visual(world, root);
                self.use_sample(world, item);
            } else {
                let ids = candidates(world, &props.name, props.creator_id);
                self.choose_sample(world, ids);
            }
        } else if Instant::now() >= deadline {
            self.choose_sample(world, Vec::new());
        }
    }
}

pub(crate) fn search_inventory(world: &World, query: &str) -> Vec<Uuid> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut ids: Vec<_> = world
        .inventory
        .items
        .values()
        .filter(|it| it.asset_type == 6 && it.name.to_lowercase().contains(&q) && eligible(world, it.id))
        .map(|it| it.id)
        .collect();
    ids.sort_by_cached_key(|id| (world.inventory.items[id].name.to_lowercase(), *id));
    ids
}

impl BuildTool {
    pub(crate) fn arrange_inventory_search(&mut self, world: &World) {
        if world.rlva.has("showinv") {
            return;
        }
        self.object_placer.sources.sample = Sampler::Choose {
            context: Context::current(world),
            matches: Vec::new(),
            query: Some(String::new()),
            revision: None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurora_net::build::ObjectProps;

    fn workshop() -> (World, BuildTool, usize, Uuid) {
        let (mut world, mut tool, _) = crate::build::selection_tests::seated_fixture(false);
        crate::world::inventory::demo::seed(&mut world.inventory, world.agent_id);
        let index = world.objects.iter().find(|(_, o)| o.key.local_id == 950).unwrap().0;
        let agent = world.agent_id;
        world.objects.get_mut(index).unwrap().owner_id = agent;
        tool.open_build(crate::build::Tool::ObjectPlacer);
        (world, tool, index, Uuid::from_u128(8100))
    }

    #[test]
    fn arrange_local_entry_and_object_choices_preserve_the_intended_tool() {
        use crate::build::Tool;
        let (world, mut tool, _, item) = workshop();
        tool.use_memory_draft(&world);
        tool.set_tool(Tool::Edit);
        tool.open_build(Tool::ObjectPlacer);
        assert!(tool.arrange_selecting());
        tool.use_sample(&world, item);
        assert!(tool.arrange_selecting());
        assert_eq!(tool.object_placer.sources.current_item(&world), Some(item));

        tool.leave_arrange_select();
        tool.set_brush_enabled(&world, true);
        assert!(tool.begin_brush_erase());
        tool.use_sample(&world, item);
        assert!(tool.brush_enabled());
        assert!(tool.arrange_brush.erasing);

        tool.set_brush_enabled(&world, false);
        tool.begin_arrange_line(&world);
        tool.use_sample(&world, item);
        assert!(tool.arrange_line.is_some());
        assert!(!tool.arrange_selecting());
        tool.set_tool(Tool::Edit);
        tool.set_tool(Tool::ObjectPlacer);
        assert!(tool.arrange_selecting());
        assert!(tool.arrange_line.is_none());

        tool.leave_arrange_select();
        tool.open = false;
        tool.open_build(Tool::ObjectPlacer);
        assert!(tool.arrange_selecting());
    }

    fn metadata(world: &World, index: usize, item: Uuid) -> ObjectProps {
        let o = world.objects.get(index).unwrap();
        let row = &world.inventory.items[&item];
        ObjectProps {
            full: true,
            object_id: o.full_id,
            owner_id: o.owner_id,
            item_id: item,
            name: row.name.clone(),
            creator_id: row.creator,
            ..Default::default()
        }
    }

    #[test]
    fn arrange_sample_exact_owned_root_returns_to_cursor_without_rez() {
        let (world, mut tool, index, item) = workshop();
        let props = metadata(&world, index, item);
        tool.on_properties(&world, vec![props]);
        let child = world.objects.iter().find(|(_, o)| o.key.local_id == 951).unwrap().0;
        tool.arrange_sample_begin(&world);
        tool.arrange_sample_click(&world, Some(child));
        assert_eq!(tool.object_placer.sources.current_item(&world), Some(item));
        assert_eq!(
            tool.arrange_visual_source(&world, item).map(|s| s.0),
            Some(world.objects.get(index).unwrap().full_id)
        );
        assert!(!tool.arrange_placing());
        assert!(!tool.arrange_sample_busy());
        assert!(tool.staged_placer_root().is_none());
    }

    #[test]
    fn arrange_sample_foreign_root_offers_even_a_single_candidate_and_cancellation_is_inert() {
        let (mut world, mut tool, index, item) = workshop();
        world.objects.get_mut(index).unwrap().owner_id = Uuid::from_u128(999_732);
        let mut props = metadata(&world, index, item);
        let mut local = world.inventory.items[&item].clone();
        local.name = "Arrange source sample".into();
        props.name = local.name.clone();
        world.inventory.add_items(vec![local]);
        tool.on_properties(&world, vec![props]);
        tool.arrange_sample_begin(&world);
        tool.arrange_sample_click(&world, Some(index));
        assert!(matches!(&tool.object_placer.sources.sample, Sampler::Choose { matches, .. } if matches == &[item]));
        assert!(tool.arrange_visual_source(&world, item).is_none());
        assert!(tool.arrange_sample_cancel());
        assert!(tool.object_placer.sources.selected.is_none());
        assert!(!tool.arrange_placing());
    }

    #[test]
    fn arrange_sample_ignores_properties_after_cancel_and_region_change() {
        let (mut world, mut tool, index, item) = workshop();
        let props = metadata(&world, index, item);
        tool.arrange_sample_begin(&world);
        tool.arrange_sample_click(&world, Some(index));
        assert!(matches!(tool.object_placer.sources.sample, Sampler::Waiting { .. }));
        assert!(tool.arrange_sample_cancel());
        tool.on_properties(&world, vec![props.clone()]);
        tool.poll_arrange_sample(&world);
        assert!(tool.object_placer.sources.selected.is_none());
        tool.props.remove(&props.object_id);
        tool.arrange_sample_begin(&world);
        tool.arrange_sample_click(&world, Some(index));
        world.main_region = None;
        tool.on_properties(&world, vec![props]);
        tool.poll_arrange_sample(&world);
        assert!(!tool.arrange_sample_busy());
        assert!(tool.object_placer.sources.selected.is_none());
    }
}
