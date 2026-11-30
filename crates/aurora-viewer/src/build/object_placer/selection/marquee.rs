//! Live feedback and release use the same box intersection and whole-line promotion.
use super::*;
use glam::Vec3;

#[derive(Default, Debug)]
pub(super) struct Marquee {
    pub(super) objects: HashSet<Uuid>,
    pub(super) world: HashSet<Uuid>,
    lines: HashSet<Uuid>,
    cursor: Option<(Pixel, glam::Mat4, Instant)>,
    remove: bool,
}

impl Marquee {
    pub(super) fn clear(&mut self) {
        self.objects.clear();
        self.world.clear();
        self.lines.clear();
        self.cursor = None;
    }
}

impl BuildTool {
    pub(super) fn selection_box_hits(&self, world: &World, s: &BuildSettings, scene: &Scene, press: Press, cursor: Pixel) -> Vec<Target> {
        let rect = egui::Rect::from_two_pos(press.start.into(), cursor.into());
        let reach = world.rlva_select_limit().into_iter().chain(s.select_limit()).reduce(f32::min);
        let local = scene.box_arrange_local(world, &self.cam, rect, s.select_surrounding, reach);
        let live = self.arrange_box_hits(world, s, Some(scene), press.start, cursor);
        local
            .into_iter()
            .filter(|id| {
                (press.mods.ctrl || self.row_within_selection_reach(world, *id, reach))
                    && self
                        .draft_book
                        .as_ref()
                        .and_then(|b| b.entry(*id))
                        .is_some_and(|e| e.status == DraftStatus::Local)
            })
            .map(Target::Draft)
            .chain(live.into_iter().map(Target::World))
            .collect()
    }

    pub(super) fn preview_selection_box(&mut self, world: &World, s: &BuildSettings, scene: &Scene, press: Press, cursor: Pixel) {
        let m = &self.arrange_select.marquee;
        if m.cursor
            .is_some_and(|(p, v, t)| p == cursor && v == self.cam.view_proj && t.elapsed() < Duration::from_millis(80))
        {
            return;
        }
        let mut m = std::mem::take(&mut self.arrange_select.marquee);
        m.clear();
        m.cursor = Some((cursor, self.cam.view_proj, Instant::now()));
        m.remove = press.mods.ctrl;
        for hit in self.selection_box_hits(world, s, scene, press, cursor) {
            match hit {
                Target::World(id) => {
                    let selected = self.placement_group.roots().contains(&id);
                    if (!press.mods.shift && !press.mods.ctrl) || selected == press.mods.ctrl {
                        m.world.insert(id);
                    }
                }
                Target::Draft(id) => {
                    let Some(book) = &self.draft_book else { continue };
                    let line = book
                        .line_for_member(id)
                        .filter(|l| self.arrange_selecting() && self.editable_selection_line(l));
                    let key = line.map_or(LocalSelection::Object(id), |l| LocalSelection::Line(l.id));
                    if (press.mods.shift || press.mods.ctrl) && self.arrange_select.local.contains(&key) != press.mods.ctrl {
                        continue;
                    }
                    if let Some(line) = line {
                        if m.lines.insert(line.id) {
                            m.objects.extend(line.members.iter().copied());
                        }
                    } else {
                        m.objects.insert(id);
                    }
                }
            }
        }
        self.arrange_select.marquee = m;
    }

    pub(in crate::build) fn selection_box_removal(&self) -> Option<bool> {
        self.arrange_select.press.map(|press| press.mods.ctrl)
    }

    pub(in crate::build) fn preview_box_lines(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.arrange_select.marquee.lines.iter().copied()
    }
    pub(in crate::build) fn draw_selection_box_feedback(&self, p: &crate::build::draw::Painter3d, world: &World) {
        let m = &self.arrange_select.marquee;
        let Some((cursor, _, _)) = m.cursor else { return };
        let Some(press) = self.arrange_select.press else { return };
        let sign = if m.remove { "−" } else { "+" };
        let count = m.objects.len() + m.world.len();
        if press.mods.ctrl || press.mods.shift {
            crate::build::placement_gizmos::screen_readout(
                p,
                egui::pos2(cursor.0 / self.cam.ppp, cursor.1 / self.cam.ppp),
                &format!("{sign}{count}"),
            );
            let color = if m.remove { p.pal.danger } else { p.pal.violet_light };
            if let (Some(book), Some(off)) = (&self.draft_book, world.main_region.and_then(|region| world.region_offset(region))) {
                for id in &m.objects {
                    if let Some(e) = book.entry(*id) {
                        p.text(off + Vec3::from_array(e.position), sign, 15., color);
                    }
                }
            }
            for id in &m.world {
                if let Some((pos, _, _)) = world
                    .objects
                    .index_of_uuid(id)
                    .and_then(|idx| Scene::object_transform(world, idx, Instant::now(), 0))
                {
                    p.text(pos, sign, 15., color);
                }
            }
        }
    }
}
