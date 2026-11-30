use super::*;
use crate::build::object_placer_source::tests::{id, inventory};

struct Manager {
    ctx: egui::Context,
    inv: Inventory,
    tool: BuildTool,
    frame: u32,
    inline: bool,
}

impl Manager {
    fn new() -> Self {
        let inv = inventory();
        let mut tool = BuildTool::default();
        tool.object_placer.sources.select(&inv, id(4));
        tool.object_placer.sources.browse(&inv);
        let mut this = Self {
            ctx: Default::default(),
            inv,
            tool,
            frame: 0,
            inline: false,
        };
        this.draw(vec![], 340., 300.);
        this
    }

    fn draw(&mut self, events: Vec<egui::Event>, w: f32, h: f32) {
        let p = crate::theme::Theme::default().palette();
        self.frame += 1;
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                time: Some(f64::from(self.frame) / 30.),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
                events,
                ..Default::default()
            },
            |ui| {
                if self.inline {
                    self.tool.object_placer.sources.refresh(&mut self.inv);
                    let s = &mut self.tool.object_placer.sources;
                    s.apply_filter(s.candidates.clone());
                    inline_objects(ui, &p, &mut self.tool, &mut self.inv, None);
                } else {
                    picker(ui, &p, &mut self.tool, &mut self.inv, None);
                }
            },
        );
        output.textures_delta.clear();
    }

    fn rect(&self, key: impl std::hash::Hash + std::fmt::Debug) -> egui::Rect {
        self.ctx.data(|d| d.get_temp(egui::Id::unique(key))).expect("widget was drawn")
    }

    fn click(&mut self, pos: egui::Pos2, button: egui::PointerButton) {
        self.draw(vec![egui::Event::PointerMoved(pos)], 340., 300.);
        for pressed in [true, false] {
            self.draw(
                vec![egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Default::default(),
                }],
                340.,
                300.,
            );
        }
        self.draw(vec![], 340., 300.);
    }
}

#[test]
fn disclosure_drafts_an_object_and_the_bottom_check_commits_it() {
    let mut m = Manager::new();
    let pack = m.rect(("pack-tree-row", id(4)));
    let caret = egui::pos2(pack.left() + 22., pack.center().y);
    m.click(caret, egui::PointerButton::Primary);
    // Child rows appear below the parent at the same depth as other siblings.
    let sub = m.rect(("pack-tree-row", id(5)));
    let oak = m.rect(("pack-tree-row", id(20)));
    assert!(pack.bottom() <= sub.top() && sub.bottom() <= oak.top());
    m.click(oak.center(), egui::PointerButton::Primary);
    assert_eq!(m.tool.object_placer.sources.picker_item, Some(id(20)));
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(4)));
    let confirm = m.rect("pack-tree-confirm");
    m.click(confirm.center(), egui::PointerButton::Primary);
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(20)));
    assert_eq!(m.tool.object_placer.sources.pack_scope(&m.inv), Some(id(4)));
    assert!(m.tool.object_placer.sources.picker.is_none());
}

#[test]
fn footer_tracks_window_bottom_and_remains_reachable_at_both_sizes() {
    let mut m = Manager::new();
    for (w, h) in [(228., 200.), (420., 475.)] {
        m.draw(vec![], w, h);
        let confirm = m.rect("pack-tree-confirm");
        let add = m.rect("pack-tree-import");
        let folder = m.rect("pack-tree-add-folder");
        assert!(folder.right() < add.left() && add.right() < confirm.left());
        assert!((confirm.center().y - add.center().y).abs() < 1.);
        assert!(
            (confirm.right() - w).abs() < 1. && (confirm.bottom() - h).abs() < 1.,
            "rect {confirm:?}, window {w} × {h}"
        );
    }
}

#[test]
fn right_clicking_rows_or_blank_space_routes_to_the_correct_collection_destination() {
    let mut m = Manager::new();
    let pack = m.rect(("pack-tree-row", id(4)));
    m.click(pack.center(), egui::PointerButton::Secondary);
    assert!(matches!(m.tool.ui.requests.pop(), Some(Request::PlacerMenu{item,..}) if item==id(4)));
    m.click(egui::pos2(80., 175.), egui::PointerButton::Secondary);
    assert!(matches!(m.tool.ui.requests.pop(), Some(Request::PlacerMenu{item,..}) if item==id(3)));
}

#[test]
fn add_folder_and_import_open_without_switching_the_committed_pack() {
    let mut m = Manager::new();
    m.click(m.rect("pack-tree-add-folder").center(), egui::PointerButton::Primary);
    assert!(m.tool.object_placer.sources.creating);
    m.tool.object_placer.sources.creating = false;
    m.draw(vec![], 340., 300.);
    m.click(m.rect("pack-tree-import").center(), egui::PointerButton::Primary);
    assert!(matches!(m.tool.object_placer.sources.picker, Some(Picker::Inventory { to:Some(folder),.. }) if folder==id(4)));
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(4)));
}

#[test]
fn dropping_inventory_targets_the_hovered_folder_link_parent_or_collection() {
    for (target, expected) in [(Some(5), 5), (Some(20), 4), (None, 3)] {
        let mut m = Manager::new();
        let pack = m.rect(("pack-tree-row", id(4)));
        m.click(egui::pos2(pack.left() + 22., pack.center().y), egui::PointerButton::Primary);
        let pos = target
            .map(|n| m.rect(("pack-tree-row", id(n))).center())
            .unwrap_or(egui::pos2(80., 175.));
        m.draw(vec![egui::Event::PointerMoved(pos)], 340., 300.);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        m.draw(vec![button(true)], 340., 300.);
        crate::ui::inventory::drag::demo_carry(&m.ctx, vec![id(10)]);
        m.draw(vec![button(false)], 340., 300.);
        assert_eq!(
            m.tool.object_placer.sources.next_edit(Instant::now()),
            Some(PackEdit::Add {
                folder: Some(id(expected)),
                items: vec![id(10)]
            })
        );
        assert_eq!(m.tool.object_placer.sources.selected, Some(id(4)));
    }
}

#[test]
fn focused_tree_owns_f2_and_keyboard_disclosure() {
    let mut m = Manager::new();
    m.click(m.rect(("pack-tree-row", id(4))).center(), egui::PointerButton::Primary);
    let key = |key| {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]
    };
    m.draw(key(egui::Key::F2), 340., 300.);
    assert!(matches!(m.tool.ui.requests.pop(),Some(Request::PlacerCommand{item,..}) if item==id(4)));
    m.draw(key(egui::Key::ArrowRight), 340., 300.);
    m.draw(vec![], 340., 300.);
    assert!(m.rect(("pack-tree-row", id(5))).top() > m.rect(("pack-tree-row", id(4))).top());
    m.draw(key(egui::Key::ArrowDown), 340., 300.);
    assert_eq!(m.tool.object_placer.sources.picker_item, Some(id(5)));
}

#[test]
fn arrange_inline_disclosure_browses_but_clicking_an_object_commits_without_a_picker() {
    let mut m = Manager::new();
    m.inline = true;
    m.tool.object_placer.sources.close_picker();
    m.draw(vec![], 340., 300.);
    let pack = m.rect(("pack-tree-row", id(4)));
    m.click(egui::pos2(pack.left() + 22., pack.center().y), egui::PointerButton::Primary);
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(4)));
    let oak = m.rect(("pack-tree-row", id(20)));
    m.click(oak.center(), egui::PointerButton::Primary);
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(20)));
    assert!(m.tool.object_placer.sources.picker.is_none());
    assert_eq!(m.tool.object_placer.sources.candidates, [id(10)]);
}

#[test]
fn arrange_inline_folder_and_cycle_clicks_keep_brush_and_its_selected_folder() {
    let mut m = Manager::new();
    m.inline = true;
    m.tool.object_placer.sources.close_picker();
    m.tool.local_mode = true;
    let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
    std::mem::swap(&mut world.inventory, &mut m.inv);
    m.tool.set_brush_enabled(&world, true);
    std::mem::swap(&mut world.inventory, &mut m.inv);
    let erasing = m.tool.arrange_brush.erasing;
    m.draw(vec![], 340., 300.);

    let root = m.rect(("pack-tree-row", id(1)));
    m.click(egui::pos2(root.left() + 8., root.center().y), egui::PointerButton::Primary);
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(4)));
    m.click(m.rect(("pack-tree-row", id(6))).center(), egui::PointerButton::Primary);
    let src = &m.tool.object_placer.sources;
    assert_eq!((src.selected, src.display_row(&m.inv)), (Some(id(6)), Some(id(12))));
    let revision = src.explicit_revision;
    m.click(m.rect(("arrange-inline-cycle", true)).center(), egui::PointerButton::Primary);
    let src = &m.tool.object_placer.sources;
    assert_eq!((src.selected, src.display_row(&m.inv)), (Some(id(6)), Some(id(10))));
    assert_eq!(src.explicit_revision, revision);
    assert_eq!((m.tool.brush_enabled(), m.tool.arrange_brush.erasing), (true, erasing));
}

#[test]
fn arrange_inline_empty_collection_keeps_inventory_visible() {
    let mut m = Manager::new();
    m.inline = true;
    m.tool.object_placer.sources.close_picker();
    m.tool.object_placer.sources.clear_source();
    m.inv.folders.get_mut(&id(2)).unwrap().children.clear();
    m.draw(vec![], 228., 200.);
    let personal = m.rect(("pack-tree-row", id(1)));
    assert!(personal.width() < 228. && personal.width() > 150.);
    assert!(m.tool.object_placer.sources.selected.is_none());
}

#[test]
fn arrange_browser_search_collapse_and_arrow_geometry_preserve_the_active_source() {
    let mut m = Manager::new();
    m.inline = true;
    m.tool.local_mode = true;
    {
        let s = &mut m.tool.object_placer.sources;
        s.close_picker();
        s.select_inline(&m.inv, id(6));
    }
    m.draw(vec![], 340., 300.);
    let original = m.tool.object_placer.sources.display_row(&m.inv);
    let positions = [false, true].map(|forward| m.rect(("arrange-inline-cycle", forward)));
    assert!(positions[1].left() - positions[0].right() > 150.);
    {
        let tree = &mut m.tool.ui.placer_tree;
        tree.query = "pine".into();
        tree.invalidate();
    }
    m.draw(vec![], 340., 300.);
    assert!(m.rect(("pack-tree-row", id(11))).width() > 100.);
    assert!(m.rect(("pack-tree-row", id(21))).width() > 100.);
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(6)));
    assert_eq!(m.tool.object_placer.sources.display_row(&m.inv), original);
    assert_eq!(positions, [false, true].map(|forward| m.rect(("arrange-inline-cycle", forward))));
    m.tool.ui.placer_tree.collapsed = true;
    m.draw(vec![], 340., 300.);
    let compact = [false, true].map(|forward| m.rect(("arrange-inline-cycle", forward)));
    assert_eq!((positions[0].left(), positions[1].right()), (compact[0].left(), compact[1].right()));
    assert!(compact[0].top() < positions[0].top());
    m.click(compact[1].center(), egui::PointerButton::Primary);
    assert_ne!(m.tool.object_placer.sources.display_row(&m.inv), original);
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(6)));
}

#[test]
fn arrange_browser_hidden_subtree_leaves_aliases_native_inventory_and_selection_untouched() {
    let mut m = Manager::new();
    m.inline = true;
    m.tool.local_mode = true;
    let s = &mut m.tool.object_placer.sources;
    s.close_picker();
    s.select_inline(&m.inv, id(6));
    s.browser.change(None, Some(true));
    let revision = s.explicit_revision;
    m.tool.ui.placer_tree.ask_remove(&m.inv, s, id(6));
    s.refresh(&mut m.inv);
    s.apply_filter(s.candidates.clone());
    assert!(s.candidates.is_empty());
    assert!(s.browser.hidden(&m.inv, id(10)));
    assert!(!s.browser.hidden(&m.inv, id(20)));
    assert_eq!(s.explicit_revision, revision);
    assert_eq!(s.selected, Some(id(6)));
    assert!(m.inv.folders[&id(6)].items.contains(&id(10)));
    s.set_hidden(&m.inv, id(6), false);
    s.refresh(&mut m.inv);
    assert!(s.candidates.contains(&id(10)));
    m.tool.ui.placer_tree.ask_remove(&m.inv, s, id(20));
    assert!(s.is_queued(&PackEdit::RemoveLink {
        item: id(20),
        parent: id(4)
    }));
    assert!(m.inv.items.contains_key(&id(10)));
}

#[test]
fn arrange_browser_dragging_a_pack_link_moves_only_that_link_without_activating_it() {
    let mut m = Manager::new();
    m.inline = true;
    m.tool.local_mode = true;
    m.tool.object_placer.sources.close_picker();
    m.draw(vec![], 340., 300.);
    let pack = m.rect(("pack-tree-row", id(4)));
    m.click(egui::pos2(pack.left() + 22., pack.center().y), egui::PointerButton::Primary);
    let src = m.rect(("pack-tree-row", id(20))).center();
    let dest = m.rect(("pack-tree-row", id(5))).center();
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    m.draw(vec![egui::Event::PointerMoved(src)], 340., 300.);
    m.draw(vec![press(src, true)], 340., 300.);
    m.draw(vec![egui::Event::PointerMoved(src + egui::vec2(8., 0.))], 340., 300.);
    m.draw(vec![egui::Event::PointerMoved(dest)], 340., 300.);
    m.draw(vec![press(dest, false)], 340., 300.);
    assert!(m.tool.object_placer.sources.is_queued(&PackEdit::MoveLink {
        item: id(20),
        folder: id(5)
    }));
    assert_eq!(m.tool.object_placer.sources.selected, Some(id(4)));
}
