//! Personal wave placement. All coordinates are local to the saved region.
//! The grid supplies normal region transforms and water levels, never commands.
use crate::{build::geom::Cam, scene::Scene, settings::Settings, world::World};
use aurora_i18n::tr;
use aurora_render::{
    shore_zones::{LIMIT, Zone, Zones},
    shoreward::Chart,
};
use egui::{Color32, Sense, Stroke};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    Gentle,
    Spilling,
    Sheltered,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    account: Uuid,
    grid: String,
    region: Uuid,
    handle: u64,
    center: [f32; 2],
    angle: f32, // degrees, counterclockwise from world east
    along: f32,
    width: f32,
    style: Style,
    strength: f32,
}

fn grid(s: &Settings, demo: bool) -> &str {
    use crate::settings::GridChoice;
    if demo {
        return "offline-demo";
    }
    match s.grid {
        GridChoice::SecondLife => aurora_net::login::SL_MAIN_GRID,
        GridChoice::SecondLifeBeta => aurora_net::login::SL_BETA_GRID,
        GridChoice::Custom => s.custom_login_uri.trim(),
    }
}

fn region_matches(zone: &Saved, world: &World) -> Option<(Vec2, f32)> {
    let r = world.regions.get(&zone.handle)?;
    let info = r.info.as_ref()?;
    (info.region_id == zone.region).then_some((world.region_offset(r.handle)?.truncate(), info.water_height))
}

impl Saved {
    fn render(&self, origin: Vec2, level: f32) -> Option<Zone> {
        let center = Vec2::from_array(self.center) + origin;
        if !center.is_finite()
            || ![self.angle, self.strength, self.along, self.width, level]
                .into_iter()
                .all(f32::is_finite)
        {
            return None;
        }
        let strength = self.strength.clamp(0., 2.);
        let (gain, spill) = match self.style {
            Style::Gentle => (0.65 * strength, 0.),
            Style::Spilling => ((1.8 * strength).min(3.), strength.min(1.)),
            Style::Sheltered => ((1. - strength).max(0.), 0.),
        };
        Some(Zone {
            center,
            level,
            travel: Vec2::from_angle(self.angle.to_radians()),
            half_size: 0.5 * Vec2::new(self.along.clamp(4., 128.), self.width.clamp(4., 96.)),
            gain,
            spill,
        })
    }
}

pub fn active(s: &Settings, world: &World, offline_authoring: bool, chart: &Chart, focus: Vec2) -> Zones {
    let mut out = Zones::default();
    if !offline_authoring || s.surf_zones.is_empty() || world.agent_id.is_nil() {
        return out;
    }
    let grid = grid(s, offline_authoring);
    // Pick up to eight overlapping the resident chart. Results have a stable
    // draw order (newer wins) even when interest moves within the same coast.
    let mut picks = [(0usize, 0.0f32, Zone::default()); LIMIT];
    let mut count = 0usize;
    for (index, z) in s
        .surf_zones
        .iter()
        .enumerate()
        .filter(|(_, z)| z.account == world.agent_id && z.grid == grid)
    {
        let Some(zone) = region_matches(z, world).and_then(|(off, l)| z.render(off, l)) else {
            continue;
        };
        let nearest = zone.center.clamp(chart.origin, chart.origin + Vec2::splat(chart.extent));
        if nearest.distance_squared(zone.center) > zone.half_size.length_squared() {
            continue;
        }
        let key = zone.center.distance_squared(focus);
        let pos = picks[..count].partition_point(|(i, d, _)| (*d, *i) < (key, index));
        if pos < LIMIT {
            count = (count + 1).min(LIMIT);
            picks.copy_within(pos..count - 1, pos + 1);
            picks[pos] = (index, key, zone);
        }
    }
    picks[..count].sort_unstable_by_key(|x| x.0);
    for &(_, _, z) in &picks[..count] {
        out.push(z);
    }
    out
}

fn shore_direction(chart: Option<&Chart>, p: Vec2, level: f32) -> Option<Vec2> {
    use aurora_render::shoreward::SIDE;
    let chart = chart?;
    let q = ((p - chart.origin) * (SIDE as f32 / chart.extent)).floor().as_ivec2();
    let gap = |x: i32, y: i32| {
        if !(0..SIDE as i32).contains(&x) || !(0..SIDE as i32).contains(&y) {
            return None;
        }
        let c = chart.cells.get(x as usize + y as usize * SIDE)?;
        let packed = (c[3] as u32) & 0x007f_ffff;
        (c[1] == level && (packed & 255) > 64).then_some((packed >> 8) as f32 / 128.)
    };
    Vec2::new(gap(q.x + 1, q.y)? - gap(q.x - 1, q.y)?, gap(q.x, q.y + 1)? - gap(q.x, q.y - 1)?).try_normalize()
}

struct Place {
    handle: u64,
    region: Uuid,
    name: String,
    offset: Vec2,
    size: Vec2,
    level: f32,
}

fn at(world: &World, p: Vec2) -> Option<Place> {
    world.regions.values().find_map(|r| {
        let info = r.info.as_ref()?;
        let offset = world.region_offset(r.handle)?.truncate();
        let size = Vec2::new(r.heightmap.size_x as f32, r.heightmap.size_y as f32);
        let local = p - offset;
        (local.cmpge(Vec2::ZERO).all() && local.cmplt(size).all()).then(|| Place {
            handle: r.handle,
            region: info.region_id,
            name: info.name.clone(),
            offset,
            size,
            level: info.water_height,
        })
    })
}

pub fn prim_placement(world: &World, selection: &[crate::world::objects::ObjKey]) -> Option<(Vec2, f32, Vec2)> {
    let idx = world.objects.index_of(selection.last()?)?;
    let object = world.objects.get(idx)?;
    if object.is_avatar() || object.is_attachment() {
        return None;
    }
    let (pos, rot, hud) = Scene::object_transform(world, idx, std::time::Instant::now(), 0)?;
    if hud {
        return None;
    }
    let dir = (rot * Vec3::X).truncate().try_normalize()?;
    Some((
        pos.truncate(),
        dir.to_angle().to_degrees(),
        Vec2::new(object.scale.y.abs(), object.scale.x.abs()),
    ))
}

#[derive(Default)]
pub struct Editor {
    pub open: bool,
    selected: Option<usize>,
    dirty: bool,
}

impl Editor {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        cam: &Cam,
        s: &mut Settings,
        world: &World,
        demo: bool,
        focus: Vec2,
        chart: Option<&Chart>,
        prim: Option<(Vec2, f32, Vec2)>,
    ) -> bool {
        if !self.open {
            return false;
        }
        let ctx = ui.ctx().clone();
        let Some(place) = at(world, focus).or_else(|| at(world, world.agent.position.truncate())) else {
            return false;
        };
        let target = if (focus - place.offset).cmpge(Vec2::ZERO).all() && (focus - place.offset).cmplt(place.size).all() {
            focus
        } else {
            world.agent.position.truncate()
        };
        let grid = grid(s, demo).to_owned();
        let own = |z: &Saved| z.account == world.agent_id && z.grid == grid;
        let here = |z: &Saved| own(z) && z.region == place.region && z.handle == place.handle;
        let mut selected = self
            .selected
            .filter(|i| s.surf_zones.get(*i).is_some_and(here))
            .or_else(|| s.surf_zones.iter().position(here));
        let mut open = true;
        egui::Window::new(tr!("surf-zones-title"))
            .id(egui::Id::unique("local-surf-zones"))
            .open(&mut open)
            .default_width(300.)
            .show(&ctx, |ui| {
                ui.label(&place.name);
                if !s.water_effects.enabled
                    || !s.water_effects.experimental_ocean
                    || !s.water_effects.shoreward_waves
                    || !s.water_effects.waves
                    || s.water_effects.macro_amplitude <= 0.
                {
                    ui.label(tr!("surf-zones-inactive"));
                }
                let count = s.surf_zones.iter().filter(|z| here(z)).count();
                let room = count < LIMIT && s.surf_zones.iter().filter(|z| own(z)).count() < 256;
                ui.horizontal_wrapped(|ui| {
                    let from_focus = ui.add_enabled(room, egui::Button::new(tr!("surf-zone-at-focus"))).clicked();
                    let from_prim = ui
                        .add_enabled(
                            room && prim.is_some_and(|(p, _, _)| at(world, p).is_some_and(|v| v.handle == place.handle)),
                            egui::Button::new(tr!("surf-zone-from-prim")),
                        )
                        .on_hover_text(tr!("surf-zone-copy-help"))
                        .clicked();
                    if from_focus || from_prim {
                        let bearing = shore_direction(chart, target, place.level)
                            .or_else(|| cam.at.truncate().try_normalize())
                            .unwrap_or(Vec2::X);
                        let (point, angle, size) =
                            prim.filter(|_| from_prim)
                                .unwrap_or((target, bearing.to_angle().to_degrees(), Vec2::new(32., 20.)));
                        selected = Some(s.surf_zones.len());
                        s.surf_zones.push(Saved {
                            account: world.agent_id,
                            grid: grid.clone(),
                            region: place.region,
                            handle: place.handle,
                            center: (point - place.offset).to_array(),
                            angle: angle.rem_euclid(360.),
                            along: size.x.clamp(4., 128.),
                            width: size.y.clamp(4., 96.),
                            strength: 1.,
                            style: Style::Spilling,
                        });
                        self.dirty = true;
                    }
                });
                if !room {
                    ui.label(tr!("surf-zones-limit"));
                }
                let Some(index) = selected else {
                    return;
                };
                ui.horizontal_wrapped(|ui| {
                    for (n, (i, _)) in s.surf_zones.iter().enumerate().filter(|(_, z)| here(z)).enumerate() {
                        if ui.selectable_label(i == index, (n + 1).to_string()).clicked() {
                            selected = Some(i);
                        }
                    }
                });
                let index = selected.unwrap_or(index);
                let z = &mut s.surf_zones[index];
                ui.horizontal_wrapped(|ui| {
                    for (style, name) in [
                        (Style::Gentle, tr!("surf-zone-gentle")),
                        (Style::Spilling, tr!("surf-zone-spilling")),
                        (Style::Sheltered, tr!("surf-zone-sheltered")),
                    ] {
                        self.dirty |= ui.selectable_value(&mut z.style, style, name).changed();
                    }
                });
                let max = if z.style == Style::Sheltered { 1. } else { 2. };
                self.dirty |= ui
                    .add(egui::Slider::new(&mut z.strength, 0.0..=max).text(tr!("surf-zone-strength")))
                    .changed();
                self.dirty |= ui
                    .add(
                        egui::Slider::new(&mut z.along, 4.0..=128.)
                            .suffix(" m")
                            .text(tr!("surf-zone-length")),
                    )
                    .changed();
                self.dirty |= ui
                    .add(egui::Slider::new(&mut z.width, 4.0..=96.).suffix(" m").text(tr!("surf-zone-width")))
                    .changed();
                self.dirty |= ui
                    .add(
                        egui::Slider::new(&mut z.angle, 0.0..=360.)
                            .suffix("°")
                            .text(tr!("surf-zone-direction")),
                    )
                    .changed();
                ui.horizontal(|ui| {
                    for (n, axis) in ["X", "Y"].iter().enumerate() {
                        ui.label(*axis);
                        self.dirty |= ui
                            .add(
                                egui::DragValue::new(&mut z.center[n])
                                    .range(0.0..=(place.size[n] - 0.01))
                                    .speed(0.25)
                                    .suffix(" m"),
                            )
                            .changed();
                    }
                });
                ui.label(tr!("surf-zone-edit-help"));
                if ui.button(tr!("common-remove")).clicked() {
                    s.surf_zones.remove(index);
                    selected = None;
                    self.dirty = true;
                }
            });
        if let Some(i) = selected {
            self.dirty |= gizmo(ui, cam, &mut s.surf_zones[i], &place);
        }
        self.selected = selected;
        self.open = open;
        if self.dirty && (!ctx.input(|i| i.pointer.any_down()) || !open) {
            self.dirty = false;
            true
        } else {
            false
        }
    }
}

fn gizmo(ui: &mut egui::Ui, cam: &Cam, z: &mut Saved, p: &Place) -> bool {
    let center = p.offset + Vec2::from_array(z.center);
    let travel = Vec2::from_angle(z.angle.to_radians());
    let across = travel.perp();
    let long = across * z.along * 0.5;
    let deep = travel * z.width * 0.5;
    let color = Color32::from_rgb(122, 222, 245);
    let project = |v: Vec2| cam.project(v.extend(p.level + 0.035));
    let line = |a: Vec2, b: Vec2| {
        if let (Some(a), Some(b)) = (project(a), project(b)) {
            ui.painter().line_segment([a, b], Stroke::new(1.5, color));
        }
    };
    let corners = [
        center + deep + long,
        center + deep - long,
        center - deep - long,
        center - deep + long,
    ];
    for i in 0..4 {
        line(corners[i], corners[(i + 1) % 4]);
    }
    line(center - long, center + long);
    line(center, center + deep);
    line(center + deep, center + deep * 0.72 + across * z.width * 0.06);
    line(center + deep, center + deep * 0.72 - across * z.width * 0.06);
    let mut changed = false;
    for (handle, pos) in [center, center + long, center + deep].into_iter().enumerate() {
        let Some(screen) = project(pos) else {
            continue;
        };
        if !ui.clip_rect().contains(screen) {
            continue;
        }
        ui.painter().circle_filled(screen, 4., color);
        let rect = egui::Rect::from_center_size(screen, egui::vec2(16., 16.));
        let response = ui.interact(rect, ui.make_persistent_id(("surf-zone-handle", handle)), Sense::drag());
        if !response.dragged() {
            continue;
        }
        let Some(mouse) = response.interact_pointer_pos() else {
            continue;
        };
        let (eye, d) = cam.ray(mouse.x * cam.ppp, mouse.y * cam.ppp);
        let Some(m) = crate::build::geom::ray_plane(eye, d, Vec3::Z * p.level, Vec3::Z) else {
            continue;
        };
        let m = m.truncate();
        match handle {
            0 => z.center = (m - p.offset).clamp(Vec2::ZERO, p.size - Vec2::splat(0.01)).to_array(),
            1 => z.along = (2. * (m - center).dot(across).abs()).clamp(4., 128.),
            _ => {
                let v = m - center;
                if let Some(dir) = v.try_normalize() {
                    z.angle = dir.to_angle().to_degrees().rem_euclid(360.);
                    z.width = (2. * v.length()).clamp(4., 96.);
                }
            }
        }
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn personal_surf_zone_editor_places_edits_and_removes_a_real_zone() {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for e in crate::demo::events() {
            world.apply(e);
        }
        let settings = &mut Settings::default();
        let editor = &mut Editor {
            open: true,
            ..Default::default()
        };
        let frames = &mut crate::ui::widgets::elide_tests::Frames::new();
        let mut click_label = |label: &str, settings: &mut Settings| {
            let mut draw = |events| {
                frames.shapes(events, |ui| {
                    editor.show(ui, &Cam::default(), settings, &world, true, Vec2::new(100., 120.), None, None);
                })
            };
            for _ in 0..4 {
                draw(vec![]);
            }
            let location = draw(vec![])
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(text) = shape
                        && text.galley.text() == label
                    {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()).center())
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| panic!("surf editor did not paint {label}"));
            draw(vec![egui::Event::PointerMoved(location)]);
            for pressed in [true, false] {
                draw(vec![egui::Event::PointerButton {
                    pos: location,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
        };
        click_label(tr!("surf-zone-at-focus"), settings);
        assert_eq!(settings.surf_zones.len(), 1);
        assert_eq!(settings.surf_zones[0].center, [100., 120.]);
        assert_eq!(settings.surf_zones[0].style, Style::Spilling);
        click_label(tr!("surf-zone-sheltered"), settings);
        assert_eq!(settings.surf_zones[0].style, Style::Sheltered);
        click_label(tr!("common-remove"), settings);
        assert!(settings.surf_zones.is_empty());
    }
    #[test]
    fn personal_surf_zones_persist_and_follow_the_right_loaded_account_grid_and_region() {
        let mut world = World::new(Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        for e in crate::demo::events() {
            world.apply(e);
        }
        let handle = world.main_region.unwrap();
        let info = world.regions[&handle].info.as_ref().unwrap().as_ref().clone();
        let mut z = Saved {
            account: world.agent_id,
            grid: "offline-demo".into(),
            region: info.region_id,
            handle,
            center: [248., 120.],
            angle: 0.,
            along: 64.,
            width: 48.,
            style: Style::Spilling,
            strength: 1.,
        };
        let mut s = Settings {
            surf_zones: vec![z.clone()],
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        s = serde_json::from_str(&json).unwrap();
        assert_eq!(s.surf_zones, [z.clone()]);
        let c = aurora_render::shoreward::chart(Vec2::ZERO, &[], &[], &[]);
        let focus = Vec2::splat(128.);
        assert_eq!(active(&s, &world, true, &c, focus).len(), 1);
        assert!(active(&s, &world, false, &c, focus).is_empty());
        let live_grid = grid(&s, false).to_owned();
        s.surf_zones[0].grid = live_grid;
        assert!(active(&s, &world, false, &c, focus).is_empty(), "saved live-grid zones cannot alter shared geometry");
        s.surf_zones[0] = z.clone();
        let account = world.agent_id;
        world.agent_id = Uuid::from_u128(42);
        assert!(active(&s, &world, true, &c, focus).is_empty());
        world.agent_id = account;
        let neighbour = handle + (256_u64 << 32);
        let mut remote = info.clone();
        remote.handle = neighbour;
        remote.region_id = Uuid::from_u128(101);
        remote.is_main = false;
        z.region = remote.region_id;
        z.handle = neighbour;
        z.center = [4., 120.];
        s.surf_zones.push(z.clone());
        assert_eq!(active(&s, &world, true, &c, focus).len(), 1);
        world.apply(aurora_net::NetEvent::RegionHandshake(Arc::new(remote.clone())));
        assert_eq!(active(&s, &world, true, &c, focus).len(), 2);
        let (offset, level) = region_matches(&z, &world).unwrap();
        assert_eq!(z.render(offset, level).unwrap().center, Vec2::new(260., 120.));
        world.main_region = Some(neighbour);
        let (offset, level) = region_matches(&s.surf_zones[0], &world).unwrap();
        assert_eq!(s.surf_zones[0].render(offset, level).unwrap().center, Vec2::new(-8., 120.));
        remote.region_id = Uuid::from_u128(102);
        world.apply(aurora_net::NetEvent::RegionHandshake(Arc::new(remote)));
        assert!(region_matches(&z, &world).is_none());
        let (origin, level) = region_matches(&s.surf_zones[0], &world).unwrap();
        assert_eq!(s.surf_zones[0].render(origin, level).unwrap().spill, 1.);
        s.surf_zones.clear();
        assert!(active(&s, &world, true, &c, focus).is_empty());
    }
}
