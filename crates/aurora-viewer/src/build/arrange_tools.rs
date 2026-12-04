//! Explicit Scene Builder modes shared by the panel, viewport strip and keys.
use super::{BuildTool, Tool, arrange_line::MAX_ROOTS};
use crate::{keybinds::Action, world::World};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SceneBuilderTool {
    Select,
    Place,
    Line,
    Brush,
}

impl SceneBuilderTool {
    pub(crate) const ALL: [Self; 4] = [Self::Select, Self::Place, Self::Line, Self::Brush];

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Select => "pointer-filled",
            Self::Place => "cube",
            Self::Line => "line",
            Self::Brush => "brush",
        }
    }

    pub(crate) fn action(self) -> Action {
        match self {
            Self::Select => Action::SceneBuilderSelect,
            Self::Place => Action::SceneBuilderPlace,
            Self::Line => Action::SceneBuilderLine,
            Self::Brush => Action::SceneBuilderBrush,
        }
    }

    pub(crate) fn from_action(action: Action) -> Option<Self> {
        match action {
            Action::SceneBuilderSelect => Some(Self::Select),
            Action::SceneBuilderPlace => Some(Self::Place),
            Action::SceneBuilderLine => Some(Self::Line),
            Action::SceneBuilderBrush => Some(Self::Brush),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Select => aurora_i18n::tr!("arrange-tool-select"),
            Self::Place => aurora_i18n::tr!("arrange-direct-layout"),
            Self::Line => aurora_i18n::tr!("arrange-line-layout"),
            Self::Brush => aurora_i18n::tr!("arrange-brush-layout"),
        }
    }
}

impl BuildTool {
    /// The exact, already filtered pool used for placement. A folder or range
    /// stays visible as one collection while random dabs advance its offer.
    pub(crate) fn scene_builder_preview_items(&self, world: &World) -> Vec<uuid::Uuid> {
        let sources = &self.object_placer.sources;
        let Some(current) = sources.current_item(world) else {
            return Vec::new();
        };
        if self.scene_builder_tool() == SceneBuilderTool::Brush && sources.random && sources.has_pool(&world.inventory) {
            let items: Vec<_> = sources.warm_candidates().collect();
            if !items.is_empty() {
                return items;
            }
        }
        vec![current]
    }

    pub(crate) fn scene_builder_tool(&self) -> SceneBuilderTool {
        if self.arrange_selecting() {
            SceneBuilderTool::Select
        } else if self.arrange_line.is_some() {
            SceneBuilderTool::Line
        } else if self.brush_enabled() {
            SceneBuilderTool::Brush
        } else {
            SceneBuilderTool::Place
        }
    }

    pub(crate) fn scene_builder_tool_available(&self, world: &World, choice: SceneBuilderTool) -> bool {
        if !self.open || self.tool != Tool::ObjectPlacer || world.rlva.has("showinv") || world.rlva_drops_picks() {
            return false;
        }
        if choice == SceneBuilderTool::Select {
            return true;
        }
        if self.arrange_batch_active()
            || self.arrange_sample_busy()
            || (!self.local_mode && self.preparing_previews() && !self.auto_preparing())
        {
            return false;
        }
        let inventory = self.object_placer.sources.current_item(world).is_some();
        let can_switch = !self.arrange_placing() || self.draft_inventory_input();
        match choice {
            SceneBuilderTool::Select | SceneBuilderTool::Place => true,
            SceneBuilderTool::Line => {
                (self.arrange_line.is_some()
                    || inventory
                    || (!self.local_mode && (2..=MAX_ROOTS).contains(&self.placement_group.count()))
                    || self.draft_book.as_ref().is_some_and(|book| book.lines().next().is_some()))
                    && can_switch
                    && (!self.placement_group.active() || self.arrange_line.is_some())
            }
            SceneBuilderTool::Brush => {
                can_switch && (inventory || self.draft_book.as_ref().is_some_and(|book| book.brush_entries().next().is_some()))
            }
        }
    }

    pub(crate) fn set_scene_builder_tool(&mut self, world: &World, choice: SceneBuilderTool) -> bool {
        if self.scene_builder_tool() == choice || !self.scene_builder_tool_available(world, choice) {
            return false;
        }
        if choice == SceneBuilderTool::Select {
            self.enter_arrange_select(world);
            return true;
        }
        let selected_line = self.arrange_selecting().then(|| self.active_line_id()).flatten();
        self.leave_arrange_select();
        if self.draft_inventory_input() && self.arrange_placing() {
            self.arrange_ready(world);
        }
        if choice != SceneBuilderTool::Line {
            self.cancel_arrange_line();
        }
        if choice != SceneBuilderTool::Brush {
            self.set_brush_enabled(world, false);
        }
        match choice {
            SceneBuilderTool::Line => match selected_line {
                Some(id) => self.set_line_tool_selection(Some(id)),
                None => self.begin_arrange_line(world),
            },
            SceneBuilderTool::Brush => self.set_brush_enabled(world, true),
            SceneBuilderTool::Select | SceneBuilderTool::Place => {}
        }
        self.scene_builder_tool() == choice
    }
}
