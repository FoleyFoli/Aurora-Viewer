//! Native EEP controls shared by a fixed sky, a selected day key and the live readout.
use super::*;
use aurora_i18n::tr;
use widgets::color::{ColorPickState, pipette};

#[derive(Default)]
pub(super) struct SkyControls {
    page: usize,
    enhanced: bool,
    starting: Option<SkyFrame>,
    full: HashSet<(&'static str, usize)>,
    color: Option<ColorDraft>,
}

struct ColorDraft {
    key: &'static str,
    rgb: Vec3,
    id: egui::Id,
    ctx: egui::Context,
    picker: ColorPickState,
}

impl SkyControls {
    pub(super) fn close_color(&mut self) {
        if let Some(draft) = self.color.take()
            && pipette::owner(&draft.ctx) == Some(draft.id)
        {
            pipette::release(&draft.ctx);
        }
    }
}

struct Field {
    key: &'static str,
    index: usize,
    label: &'static str,
    help: &'static str,
    native: [f32; 2],
    standard: Option<[f32; 2]>,
    suffix: &'static str,
    log: bool,
}
impl Field {
    fn new(key: &'static str, label: &'static str, help: &'static str, native: [f32; 2], standard: Option<[f32; 2]>) -> Self {
        Self {
            key,
            index: 0,
            label,
            help,
            native,
            standard,
            suffix: "",
            log: false,
        }
    }
    fn component(mut self, index: usize) -> Self {
        self.index = index;
        self
    }
    fn suffix(mut self, suffix: &'static str) -> Self {
        self.suffix = suffix;
        self
    }
    fn log(mut self) -> Self {
        self.log = true;
        self
    }
    /// Use the same display units as the corresponding native slider.
    fn starting_value(&self, s: &SkyFrame) -> Option<f32> {
        let axis = self.index;
        Some(match self.key {
            "legacy_haze.ambient" => s.ambient[axis],
            "legacy_haze.blue_horizon" => s.blue_horizon[axis],
            "legacy_haze.blue_density" => s.blue_density[axis],
            "sunlight_color" => s.sunlight[axis],
            "cloud_color" => s.cloud_color[axis],
            "legacy_haze.haze_density" => s.haze_density,
            "legacy_haze.haze_horizon" => s.haze_horizon,
            "legacy_haze.distance_multiplier" => s.distance_multiplier,
            "legacy_haze.density_multiplier" => s.density_multiplier / 0.001,
            "max_y" => s.max_y,
            "gamma" => s.gamma,
            "reflection_probe_ambiance" => s.probe_ambiance,
            "moisture_level" => s.moisture_level,
            "droplet_radius" => s.droplet_radius,
            "ice_level" => s.ice_level,
            "star_brightness" => s.star_brightness,
            "cloud_shadow" => s.cloud_shadow,
            "cloud_scale" => s.cloud_scale,
            "cloud_variance" => s.cloud_variance,
            "cloud_scroll_rate" => s.cloud_scroll_rate[axis],
            "cloud_pos_density1" => s.cloud_pos_density1[axis],
            "cloud_pos_density2" => s.cloud_pos_density2[axis],
            "sun_scale" => s.sun_scale,
            "moon_scale" => s.moon_scale,
            "moon_brightness" => s.moon_brightness,
            "glow" if axis == 0 => 2. - s.glow.x / 20.,
            "glow" if axis == 2 => s.glow.z / -5.,
            "sun_rotation" | "moon_rotation" => {
                let q = if self.key == "sun_rotation" {
                    s.sun_rotation
                } else {
                    s.moon_rotation
                };
                let (az, el) = azimuth_elevation(q);
                if axis == 0 { az } else { el }
            }
            _ => return None,
        })
    }
    fn differs(&self, current: f32, start: f32) -> bool {
        if matches!(self.key, "sun_rotation" | "moon_rotation") {
            !same_angle(current, start)
        } else {
            current != start
        }
    }
    fn bounds(&self, controls: &SkyControls) -> [f32; 2] {
        if controls.full.contains(&(self.key, self.index)) {
            self.native
        } else {
            self.standard.unwrap_or(self.native)
        }
    }
}

// Reconstructing a quaternion from displayed angles can move the last few bits.
fn same_angle(a: f32, b: f32) -> bool {
    let delta = (a - b).abs().rem_euclid(360.);
    delta.min(360. - delta) < 0.0002
}

fn reset_rotation(current: glam::Quat, starting: glam::Quat, az: f32, el: f32) -> glam::Quat {
    let (start_az, start_el) = azimuth_elevation(starting);
    if same_angle(az, start_az) && same_angle(el, start_el) {
        return starting;
    }
    // Restore one direction component while preserving the disk's current roll.
    let (old_az, old_el) = azimuth_elevation(current);
    rotation_from(az, el) * rotation_from(old_az, old_el).conjugate() * current
}

fn help(ui: &mut egui::Ui, p: &Palette, message: &str, key: &str) {
    let response = ui.add(egui::Button::new(RichText::new("ⓘ").color(p.muted).size(13.0)).frame(false));
    let hint = format!("{message}\n{key}");
    egui::Popup::from_toggle_button_response(&response).show(|ui| {
        ui.set_max_width(260.0);
        ui.label(&hint);
    });
    response.on_hover_text(&hint);
}

fn heading(ui: &mut egui::Ui, p: &Palette, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).color(p.ink).strong());
    widgets::divider(ui, p);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NumberEdit {
    None,
    Set,
    Reset,
}

impl SkyControls {
    fn number(&mut self, ui: &mut egui::Ui, p: &Palette, f: Field, value: &mut f32, editable: bool) -> bool {
        self.number_edit(ui, p, f, value, editable, false) != NumberEdit::None
    }

    fn number_edit(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        f: Field,
        value: &mut f32,
        editable: bool,
        presence_changed: bool,
    ) -> NumberEdit {
        let bounds = f.bounds(self);
        // Read-only interpolated samples have no editable target.
        let starting = self
            .starting
            .as_ref()
            .and_then(|s| f.starting_value(s))
            .filter(|v| editable && (f.differs(*value, *v) || presence_changed));
        ui.push_id((f.key, f.index), |ui| {
            let mut edit = NumberEdit::None;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(f.label).color(p.ink));
                help(ui, p, f.help, f.key);
                if let Some(start) = starting {
                    let allowed = (bounds[0]..=bounds[1]).contains(&start);
                    let text = format!("{start}{}", f.suffix);
                    let reset = ui.add_enabled(allowed, egui::Button::new(RichText::new(tr!("common-reset")).small()).frame(false));
                    if reset
                        .on_hover_text(tr!("ui-eep-reset-start", value = text))
                        .on_disabled_hover_text(tr!("ui-eep-reset-outside"))
                        .clicked()
                    {
                        *value = start;
                        edit = NumberEdit::Reset;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                // Edits clamps an intentional edit only. Drawing/importing an
                // existing outlier or rechecking Standard range cannot change it.
                let use_width = (ui.available_width() - 198.0).clamp(80.0, 250.0);
                ui.spacing_mut().slider_width = use_width;
                let slider = egui::Slider::new(value, bounds[0]..=bounds[1])
                    .clamping(egui::SliderClamping::Edits)
                    .logarithmic(f.log)
                    .custom_parser(aurora_i18n::parse_number)
                    .max_decimals(6)
                    .suffix(f.suffix);
                let response = ui.add_enabled(editable, widgets::restricted_number(slider, widgets::TextPolicy::Decimal));
                if f.standard.is_some() {
                    let key = (f.key, f.index);
                    let mut standard = !self.full.contains(&key);
                    if widgets::checkbox(ui, p, &mut standard, tr!("ui-eep-standard"))
                        .on_hover_text(tr!("ui-eep-range-help"))
                        .changed()
                    {
                        if standard {
                            self.full.remove(&key);
                        } else {
                            self.full.insert(key);
                        }
                    }
                }
                if response.changed() {
                    edit = NumberEdit::Set;
                }
            });
            let outside = *value < bounds[0] || *value > bounds[1];
            let mut limits = format!("{}{} – {}{}", bounds[0], f.suffix, bounds[1], f.suffix);
            if outside {
                limits.push_str(" · ");
                limits.push_str(tr!("ui-eep-outside"));
            }
            ui.label(RichText::new(limits).small().color(p.muted));
            edit
        })
        .inner
    }
}

#[derive(Clone, Copy)]
enum Tint {
    Ambient,
    Horizon,
    Density,
    Sun,
    Cloud,
}
impl Tint {
    fn spec(self) -> (&'static str, &'static str, &'static str, f32, f32) {
        match self {
            Self::Ambient => ("legacy_haze.ambient", tr!("common-ambient"), tr!("ui-eep-ambient-help"), 3.0, 0.6),
            Self::Horizon => (
                "legacy_haze.blue_horizon",
                tr!("ui-environment-blue-horizon"),
                tr!("ui-eep-blue-horizon-help"),
                2.0,
                1.0,
            ),
            Self::Density => (
                "legacy_haze.blue_density",
                tr!("ui-environment-blue-density"),
                tr!("ui-eep-blue-density-help"),
                2.0,
                1.0,
            ),
            Self::Sun => (
                "sunlight_color",
                tr!("ui-env-editor-sun-color"),
                tr!("ui-eep-sunlight-help"),
                3.0,
                1.35,
            ),
            Self::Cloud => (
                "cloud_color",
                tr!("ui-env-editor-cloud-color"),
                tr!("ui-eep-cloud-color-help"),
                1.0,
                1.0,
            ),
        }
    }
}
fn display_color(rgb: Vec3, scale: f32) -> egui::Color32 {
    let rgb = (rgb / scale).clamp(Vec3::ZERO, Vec3::ONE);
    egui::Color32::from(egui::Rgba::from_rgb(rgb.x, rgb.y, rgb.z))
}

impl SkyControls {
    fn tint(&mut self, ui: &mut egui::Ui, p: &Palette, tint: Tint, rgb: &mut Vec3, editable: bool) {
        let (key, label, hint, scale, guide) = tint.spec();
        let id = ui.make_persistent_id(("eep-color", key));
        let response = ui
            .horizontal_wrapped(|ui| {
                let button = ui.add(
                    egui::Button::new("")
                        .min_size(Vec2::new(44.0, 22.0))
                        .fill(display_color(*rgb, scale)),
                );
                ui.label(label);
                help(ui, p, hint, key);
                ui.label(
                    RichText::new(format!("{:.3} / {:.3} / {:.3}", rgb.x, rgb.y, rgb.z))
                        .small()
                        .color(p.muted),
                );
                button
            })
            .inner;
        if response.clicked() {
            let close = self.color.as_ref().is_some_and(|draft| draft.id == id);
            self.close_color();
            if !close {
                self.color = Some(ColorDraft {
                    key,
                    rgb: *rgb,
                    id,
                    ctx: ui.ctx().clone(),
                    picker: ColorPickState::new(id, display_color(*rgb, scale).to_array()),
                });
            }
        }
        if self.color.as_ref().is_none_or(|d| d.id != id || d.key != key) {
            return;
        }
        let mut draft = self.color.take().unwrap();
        let mut close = false;
        let mut open = true;
        let previously_armed = pipette::owner(ui.ctx()) == Some(id);
        let popup = egui::Popup::from_response(&response)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .show(|ui| {
                ui.set_width(345.0);
                ui.label(RichText::new(label).strong());
                if !editable {
                    draft.rgb = *rgb;
                }
                let before = display_color(draft.rgb, scale).to_array();
                let mut bytes = before;
                if editable && widgets::color::color_panel(ui, p, &mut draft.picker, &mut bytes, false) {
                    let linear = egui::Rgba::from(egui::Color32::from_rgb(bytes[0], bytes[1], bytes[2]));
                    for i in 0..3 {
                        if bytes[i] != before[i] {
                            let max = if self.full.contains(&(key, i)) { scale } else { guide };
                            draft.rgb[i] = (linear[i] * scale).clamp(0.0, max);
                        }
                    }
                }
                ui.label(RichText::new(tr!("ui-eep-linear-rgb")).small().color(p.muted));
                for (i, channel) in [tr!("color-picker-red"), tr!("color-picker-green"), tr!("color-picker-blue")]
                    .into_iter()
                    .enumerate()
                {
                    let f = Field::new(key, channel, hint, [0.0, scale], (guide < scale).then_some([0.0, guide])).component(i);
                    self.number(ui, p, f, &mut draft.rgb[i], editable);
                }
                ui.horizontal(|ui| {
                    if editable && ui.button(tr!("common-apply")).clicked() {
                        *rgb = draft.rgb;
                        close = true;
                    }
                    if ui
                        .button(if editable { tr!("common-cancel") } else { tr!("common-close") })
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        let armed = pipette::owner(ui.ctx()) == Some(id);
        close |=
            !open || (!armed && !previously_armed && popup.is_some_and(|p| p.response.clicked_elsewhere()) && response.clicked_elsewhere());
        self.color = Some(draft);
        if close {
            self.close_color();
        }
    }
}

/// A small material and haze study. The world viewport remains the complete
/// preview, including the region's geometry, output exposure and textures.
fn atmosphere_sample(ui: &mut egui::Ui, sky: &SkyFrame, enhanced: bool, light: bool) {
    use crate::world::env::Environment;
    use egui::{Color32, FontId, Pos2, Rect, Shape, Stroke, pos2};
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let mut env = Environment::from_eep(sky, &WaterFrame::default(), V2::ZERO, 256.0);
    if enhanced {
        env = env.with_eep_twilight(sky);
    }
    let overhead = (env.zenith + Vec3::splat(0.035)) * sky.blue_density.max(Vec3::ZERO);
    let horizon = (env.horizon + Vec3::splat(0.035)) * sky.blue_horizon.max(Vec3::ZERO);
    let map = |v: Vec3| {
        let v = v.max(Vec3::ZERO);
        display_color(v / (1.0 + v.max_element()), 1.0)
    };
    let p = ui.painter_at(rect);
    let half = rect.left() + rect.width() * 0.54;
    let r = Rect::from_min_max(rect.min, pos2(half - 2.0, rect.bottom()));
    let mut mesh = egui::Mesh::default();
    for (xy, col) in [
        (r.left_top(), overhead),
        (r.right_top(), overhead),
        (r.right_bottom(), horizon),
        (r.left_bottom(), horizon),
    ] {
        mesh.colored_vertex(xy, map(col));
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(Shape::mesh(mesh));
    let label = |at: Pos2, label: &str| {
        let pos = at + Vec2::new(3.0, 2.0);
        let galley = p.layout_no_wrap(label.to_owned(), FontId::proportional(11.0), Color32::WHITE);
        p.rect_filled(
            Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(2., 0.)),
            2.,
            Color32::from_black_alpha(155),
        );
        p.galley(pos, galley, Color32::WHITE);
    };
    label(r.left_top(), tr!("ui-eep-overhead"));
    label(pos2(r.left(), r.bottom() - 17.0), tr!("ui-eep-horizon"));
    let r = Rect::from_min_max(pos2(half + 2.0, rect.top()), rect.max);
    let point = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    if light {
        let shade = env.horizon * 0.6 + env.ground * 0.4;
        let direct = env.sun_color;
        p.rect_filled(r, 1.0, map(shade * 0.5 + Vec3::splat(0.018)));
        let top = vec![point(0.24, 0.28), point(0.47, 0.10), point(0.77, 0.26), point(0.54, 0.46)];
        let left = vec![top[0], top[3], point(0.54, 0.84), point(0.24, 0.65)];
        let right = vec![top[3], top[2], point(0.77, 0.65), point(0.54, 0.84)];
        let lit = shade + direct * 0.65;
        p.add(Shape::convex_polygon(
            top,
            map(shade + direct * env.sun_dir.z.max(0.) * 0.65),
            Stroke::NONE,
        ));
        p.add(Shape::convex_polygon(left, map(lit), Stroke::NONE));
        p.add(Shape::convex_polygon(right, map(shade), Stroke::NONE));
        label(point(0., 0.65), tr!("ui-eep-lit"));
        label(point(0.66, 0.65), tr!("ui-eep-shade"));
    } else {
        p.rect_filled(r, 1.0, map(horizon));
        let haze = (1.0 - (-sky.haze_density.max(0.) * sky.distance_multiplier.max(0.) * 0.5).exp()).clamp(0., 1.);
        for (y, color) in [
            (0.46, env.ground.lerp(horizon, 0.25 + 0.65 * haze)),
            (0.67, env.ground.lerp(horizon, haze * 0.35)),
        ] {
            let pts = [
                point(0., y),
                point(0.14, y - 0.06),
                point(0.32, y + 0.07),
                point(0.52, y - 0.13),
                point(0.68, y + 0.02),
                point(0.84, y - 0.11),
                point(1., y),
            ];
            let mut silhouette = egui::Mesh::default();
            // A strip works with a concave skyline; adjacent triangles share the edge.
            for (i, xy) in pts.into_iter().enumerate() {
                silhouette.colored_vertex(xy, map(color));
                silhouette.colored_vertex(pos2(xy.x, r.bottom()), map(color));
                if i > 0 {
                    let k = (i * 2) as u32;
                    silhouette.add_triangle(k - 2, k - 1, k);
                    silhouette.add_triangle(k, k - 1, k + 1);
                }
            }
            p.add(Shape::mesh(silhouette));
        }
        label(point(0., 0.65), tr!("ui-eep-haze-sample"));
    }
    response.on_hover_text(tr!("ui-eep-light-sample-help"));
}

impl EnvEditorUi {
    /// Fixed skies retain their opening sky. The day editor supplies the opening
    /// cycle sampled on the selected sky layer at the selected key's time.
    pub(in crate::ui) fn set_reset_reference(&mut self, sky: SkyFrame) {
        self.sky_ui.starting = Some(sky);
    }
    pub(in crate::ui) fn set_preview_lighting(&mut self, enhanced: bool) {
        self.sky_ui.enhanced = enhanced;
    }
    pub(super) fn sky_panels(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        images: &HashMap<Uuid, egui::TextureHandle>,
        height: f32,
        sky: &mut SkyFrame,
        editable: bool,
    ) {
        // Preserve the tab indices used by the viewer command line and demos.
        let order = [0, 2, 1, 3];
        let mut active = order.iter().position(|&i| i == self.tab).unwrap_or(0);
        if widgets::tabs(
            ui,
            p,
            &mut active,
            &[
                (tr!("ui-eep-atmos"), true),
                (tr!("ui-env-editor-sun-moon"), true),
                (tr!("ui-environment-clouds"), true),
                (tr!("ui-eep-stars"), true),
            ],
        ) {
            self.tab = order[active];
            self.sky_ui.close_color();
        }
        let top = ui.cursor().min.y;
        if self.tab == 0
            && widgets::segmented(
                ui,
                p,
                &mut self.sky_ui.page,
                &[
                    (tr!("ui-eep-sky-haze"), false),
                    (tr!("ui-eep-light-shadow"), false),
                    (tr!("ui-eep-optics"), false),
                ],
            )
        {
            self.sky_ui.close_color();
        }
        let head = ui.cursor().min.y - top;
        egui::ScrollArea::vertical()
            .id_salt(("env_sky_fields", self.tab, self.sky_ui.page))
            .max_height((height - 36.0 - head).max(32.0))
            .auto_shrink([false, false])
            .show(ui, |ui| match self.tab {
                1 => self.cloud_fields(ui, p, images, sky, editable),
                2 => self.body_fields(ui, p, images, sky, editable),
                3 => {
                    self.sky_ui.number(
                        ui,
                        p,
                        Field::new(
                            "star_brightness",
                            tr!("ui-environment-star-brightness"),
                            tr!("ui-eep-stars-help"),
                            [0.0, 500.0],
                            Some([0.0, 100.0]),
                        ),
                        &mut sky.star_brightness,
                        editable,
                    );
                }
                _ => self.atmos_fields(ui, p, images, sky, editable),
            });
    }

    fn atmos_fields(&mut self, ui: &mut egui::Ui, p: &Palette, images: &HashMap<Uuid, egui::TextureHandle>, s: &mut SkyFrame, e: bool) {
        if self.sky_ui.page < 2 {
            atmosphere_sample(ui, s, self.sky_ui.enhanced, self.sky_ui.page == 1);
        }
        let controls = &mut self.sky_ui;
        match controls.page {
            0 => {
                heading(ui, p, tr!("ui-eep-sky-color"));
                controls.tint(ui, p, Tint::Horizon, &mut s.blue_horizon, e);
                controls.tint(ui, p, Tint::Density, &mut s.blue_density, e);
                heading(ui, p, tr!("ui-eep-horizon-haze"));
                controls.number(
                    ui,
                    p,
                    Field::new(
                        "legacy_haze.haze_density",
                        tr!("ui-environment-haze-density"),
                        tr!("ui-eep-haze-density-help"),
                        [0., 5.],
                        Some([0., 1.5]),
                    ),
                    &mut s.haze_density,
                    e,
                );
                controls.number(
                    ui,
                    p,
                    Field::new(
                        "legacy_haze.haze_horizon",
                        tr!("ui-environment-haze-horizon"),
                        tr!("ui-eep-haze-height-help"),
                        [0., 5.],
                        Some([0., 1.]),
                    ),
                    &mut s.haze_horizon,
                    e,
                );
                heading(ui, p, tr!("ui-eep-distance"));
                controls.number(
                    ui,
                    p,
                    Field::new(
                        "legacy_haze.distance_multiplier",
                        tr!("ui-env-editor-distance-multiplier"),
                        tr!("ui-eep-visibility-help"),
                        [0.05, 1000.],
                        Some([0.25, 4.]),
                    )
                    .log(),
                    &mut s.distance_multiplier,
                    e,
                );
                let mut density = s.density_multiplier / 0.001;
                match controls.number_edit(
                    ui,
                    p,
                    Field::new(
                        "legacy_haze.density_multiplier",
                        tr!("ui-env-editor-density-multiplier"),
                        tr!("ui-eep-density-help"),
                        [0.1, 2.],
                        Some([0.1, 0.6]),
                    )
                    .log(),
                    &mut density,
                    e,
                    false,
                ) {
                    NumberEdit::Set => s.density_multiplier = density * 0.001,
                    NumberEdit::Reset => s.density_multiplier = controls.starting.unwrap().density_multiplier,
                    NumberEdit::None => {}
                }
                controls.number(
                    ui,
                    p,
                    Field::new(
                        "max_y",
                        tr!("ui-eep-maximum-altitude"),
                        tr!("ui-eep-altitude-help"),
                        [0., 10000.],
                        Some([500., 3500.]),
                    )
                    .suffix(" m"),
                    &mut s.max_y,
                    e,
                );
            }
            1 => {
                heading(ui, p, tr!("ui-eep-surface"));
                controls.tint(ui, p, Tint::Sun, &mut s.sunlight, e);
                controls.tint(ui, p, Tint::Ambient, &mut s.ambient, e);
                heading(ui, p, tr!("ui-eep-probes"));
                let starting_classic = controls.starting.is_some_and(|s| s.can_auto_adjust);
                match controls.number_edit(
                    ui,
                    p,
                    Field::new(
                        "reflection_probe_ambiance",
                        tr!("ui-eep-probe-label"),
                        tr!("ui-eep-probe-help"),
                        [0., 10.],
                        Some([0., 2.]),
                    ),
                    &mut s.probe_ambiance,
                    e,
                    s.can_auto_adjust != starting_classic,
                ) {
                    NumberEdit::Set => s.can_auto_adjust = false,
                    NumberEdit::Reset => s.can_auto_adjust = starting_classic,
                    NumberEdit::None => {}
                }
                let label = if s.probe_ambiance != 0. {
                    tr!("ui-environment-hdr-scale")
                } else {
                    tr!("common-brightness")
                };
                controls.number(
                    ui,
                    p,
                    Field::new("gamma", label, tr!("ui-eep-gamma-help"), [0., 20.], Some([0.5, 2.])),
                    &mut s.gamma,
                    e,
                );
            }
            _ => {
                heading(ui, p, tr!("ui-eep-rainbow"));
                controls.number(
                    ui,
                    p,
                    Field::new(
                        "moisture_level",
                        tr!("ui-env-editor-moisture"),
                        tr!("ui-eep-moisture-help"),
                        [0., 1.],
                        None,
                    ),
                    &mut s.moisture_level,
                    e,
                );
                controls.number(
                    ui,
                    p,
                    Field::new(
                        "droplet_radius",
                        tr!("ui-env-editor-droplet-radius"),
                        tr!("ui-eep-droplet-help"),
                        [5., 1000.],
                        None,
                    ),
                    &mut s.droplet_radius,
                    e,
                );
                ui.add_enabled_ui(e, |ui| {
                    self.texture(ui, p, images, TexSlot::Rainbow, tr!("ui-eep-rainbow-image"), s.rainbow_id)
                });
                heading(ui, p, tr!("ui-eep-halo"));
                self.sky_ui.number(
                    ui,
                    p,
                    Field::new("ice_level", tr!("ui-env-editor-ice-level"), tr!("ui-eep-ice-help"), [0., 1.], None),
                    &mut s.ice_level,
                    e,
                );
                ui.add_enabled_ui(e, |ui| {
                    self.texture(ui, p, images, TexSlot::Halo, tr!("ui-eep-halo-image"), s.halo_id)
                });
            }
        }
    }

    fn cloud_fields(&mut self, ui: &mut egui::Ui, p: &Palette, images: &HashMap<Uuid, egui::TextureHandle>, s: &mut SkyFrame, e: bool) {
        let controls = &mut self.sky_ui;
        controls.tint(ui, p, Tint::Cloud, &mut s.cloud_color, e);
        controls.number(
            ui,
            p,
            Field::new(
                "cloud_shadow",
                tr!("ui-environment-cloud-coverage"),
                tr!("ui-eep-coverage-help"),
                [0., 1.],
                None,
            ),
            &mut s.cloud_shadow,
            e,
        );
        controls.number(
            ui,
            p,
            Field::new(
                "cloud_scale",
                tr!("ui-eep-cloud-scale"),
                tr!("ui-eep-cloud-scale-help"),
                [0.01, 3.],
                Some([0.15, 1.]),
            ),
            &mut s.cloud_scale,
            e,
        );
        controls.number(
            ui,
            p,
            Field::new(
                "cloud_variance",
                tr!("ui-env-editor-cloud-variance"),
                tr!("ui-eep-variance-help"),
                [0., 1.],
                None,
            ),
            &mut s.cloud_variance,
            e,
        );
        heading(ui, p, tr!("ui-env-editor-cloud-scroll"));
        for (i, label) in [tr!("ui-env-editor-axis-x"), tr!("ui-env-editor-axis-y")].into_iter().enumerate() {
            controls.number(
                ui,
                p,
                Field::new("cloud_scroll_rate", label, tr!("ui-eep-scroll-help"), [-30., 30.], Some([-2., 2.])).component(i),
                &mut s.cloud_scroll_rate[i],
                e,
            );
        }
        for (key, label, v, dmax) in [
            (
                "cloud_pos_density1",
                tr!("ui-env-editor-cloud-density"),
                &mut s.cloud_pos_density1,
                3.,
            ),
            (
                "cloud_pos_density2",
                tr!("ui-env-editor-cloud-detail"),
                &mut s.cloud_pos_density2,
                1.,
            ),
        ] {
            heading(ui, p, label);
            for (i, l) in [
                tr!("ui-env-editor-axis-x"),
                tr!("ui-env-editor-axis-y"),
                tr!("ui-env-editor-axis-d"),
            ]
            .into_iter()
            .enumerate()
            {
                controls.number(
                    ui,
                    p,
                    Field::new(key, l, tr!("ui-eep-pattern-help"), [0., if i == 2 { dmax } else { 1. }], None).component(i),
                    &mut v[i],
                    e,
                );
            }
        }
        ui.add_enabled_ui(e, |ui| {
            self.texture(ui, p, images, TexSlot::Cloud, tr!("ui-env-editor-cloud-image"), s.cloud_id)
        });
    }

    fn body_fields(&mut self, ui: &mut egui::Ui, p: &Palette, images: &HashMap<Uuid, egui::TextureHandle>, s: &mut SkyFrame, e: bool) {
        ui.horizontal_wrapped(|ui| {
            widgets::checkbox(ui, p, &mut self.beacons[0], tr!("ui-env-editor-sun-beacon"));
            widgets::checkbox(ui, p, &mut self.beacons[1], tr!("ui-env-editor-moon-beacon"));
        });
        for sun in [true, false] {
            let (key, rotation, scale_key, scale, body) = if sun {
                (
                    "sun_rotation",
                    &mut s.sun_rotation,
                    "sun_scale",
                    &mut s.sun_scale,
                    tr!("ui-environment-sun"),
                )
            } else {
                (
                    "moon_rotation",
                    &mut s.moon_rotation,
                    "moon_scale",
                    &mut s.moon_scale,
                    tr!("ui-environment-moon"),
                )
            };
            heading(ui, p, body);
            let (mut az, mut el) = azimuth_elevation(*rotation);
            let moved = ui
                .add_enabled_ui(e, |ui| {
                    sky_dome(ui, p, key, &mut az, &mut el, if sun { p.amber } else { p.violet_light })
                })
                .inner;
            let az_edit = self.sky_ui.number_edit(
                ui,
                p,
                Field::new(key, tr!("ui-environment-azimuth"), tr!("ui-eep-azimuth-help"), [0., 359.99], None).suffix("°"),
                &mut az,
                e,
                false,
            );
            let el_edit = self.sky_ui.number_edit(
                ui,
                p,
                Field::new(
                    key,
                    tr!("ui-environment-elevation"),
                    tr!("ui-eep-elevation-help"),
                    [-90., 90.],
                    None,
                )
                .component(1)
                .suffix("°"),
                &mut el,
                e,
                false,
            );
            if az_edit == NumberEdit::Reset || el_edit == NumberEdit::Reset {
                let start = self.sky_ui.starting.as_ref().unwrap();
                *rotation = reset_rotation(*rotation, if sun { start.sun_rotation } else { start.moon_rotation }, az, el);
            } else if moved || az_edit == NumberEdit::Set || el_edit == NumberEdit::Set {
                *rotation = rotation_from(az, el);
            }
            self.sky_ui.number(
                ui,
                p,
                Field::new(
                    scale_key,
                    tr!("common-scale"),
                    tr!("ui-eep-disk-help"),
                    [0.25, 20.],
                    Some([0.75, 1.25]),
                )
                .suffix("×"),
                scale,
                e,
            );
            if sun {
                self.sky_ui.tint(ui, p, Tint::Sun, &mut s.sunlight, e);
                let mut focus = s.glow.z / -5.;
                match self.sky_ui.number_edit(
                    ui,
                    p,
                    Field::new(
                        "glow",
                        tr!("ui-environment-glare-sharpness"),
                        tr!("ui-eep-glare-help"),
                        [-2., 2.],
                        Some([-0.25, 0.5]),
                    )
                    .component(2),
                    &mut focus,
                    e,
                    false,
                ) {
                    NumberEdit::Set => s.glow.z = focus * -5.,
                    NumberEdit::Reset => s.glow.z = self.sky_ui.starting.unwrap().glow.z,
                    NumberEdit::None => {}
                }
                let mut size = 2. - s.glow.x / 20.;
                match self.sky_ui.number_edit(
                    ui,
                    p,
                    Field::new(
                        "glow",
                        tr!("ui-environment-glow-size"),
                        tr!("ui-eep-glow-help"),
                        [0., 1.99],
                        Some([1.3, 1.95]),
                    ),
                    &mut size,
                    e,
                    false,
                ) {
                    NumberEdit::Set => s.glow.x = (2. - size) * 20.,
                    NumberEdit::Reset => s.glow.x = self.sky_ui.starting.unwrap().glow.x,
                    NumberEdit::None => {}
                }
                ui.add_enabled_ui(e, |ui| {
                    self.texture(ui, p, images, TexSlot::Sun, tr!("ui-env-editor-sun-image"), s.sun_id)
                });
            } else {
                self.sky_ui.number(
                    ui,
                    p,
                    Field::new(
                        "moon_brightness",
                        tr!("ui-env-editor-moon-brightness"),
                        tr!("ui-eep-moon-help"),
                        [0., 1.],
                        None,
                    ),
                    &mut s.moon_brightness,
                    e,
                );
                ui.add_enabled_ui(e, |ui| {
                    self.texture(ui, p, images, TexSlot::Moon, tr!("ui-env-editor-moon-image"), s.moon_id)
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_waits_for_its_range_and_preserves_the_other_color_channels() {
        let ui = &mut crate::ui::texture_picker::tests::PickerUi::new();
        let sky = SkyFrame {
            ambient: Vec3::new(1.72, 0.4, 0.7),
            ..Default::default()
        };
        let mut controls = SkyControls {
            starting: Some(sky),
            ..Default::default()
        };
        let mut draft = Vec3::new(0.25, 0.31, 1.5);
        let mut edits = 0;
        let mut draw = |ctx: &egui::Context, p: &Palette| {
            egui::Window::new("EEP color reset").show(ctx, |ui| {
                let f = Field::new("legacy_haze.ambient", "R", "", [0., 3.], Some([0., 0.6]));
                if controls.number(ui, p, f, &mut draft.x, true) {
                    edits += 1;
                }
            });
        };
        ui.settle(&mut draw);
        ui.click(tr!("common-reset"), &mut draw);
        ui.click(tr!("ui-eep-standard"), &mut draw);
        ui.click(tr!("common-reset"), &mut draw);
        assert_eq!(edits, 1);
        assert_eq!(draft, Vec3::new(1.72, 0.31, 1.5));
    }

    #[test]
    fn switching_a_single_slider_range_keeps_imported_values_and_its_neighbours() {
        let test_ui = &mut crate::ui::texture_picker::tests::PickerUi::new();
        let mut controls = SkyControls::default();
        let mut probe = 6.125;
        let probe_field = || {
            Field::new(
                "reflection_probe_ambiance",
                tr!("ui-eep-probe-label"),
                tr!("ui-eep-probe-help"),
                [0., 10.],
                Some([0., 2.]),
            )
        };
        let hdr = Field::new(
            "gamma",
            tr!("ui-environment-hdr-scale"),
            tr!("ui-eep-gamma-help"),
            [0., 20.],
            Some([0.5, 2.]),
        );
        let mut draw = |ctx: &egui::Context, p: &Palette| {
            egui::Window::new("EEP range test").show(ctx, |ui| {
                assert!(!controls.number(ui, p, probe_field(), &mut probe, true));
            });
        };
        test_ui.settle(&mut draw);
        test_ui.click(tr!("ui-eep-standard"), &mut draw);
        assert_eq!(probe_field().bounds(&controls), [0., 10.]);
        assert_eq!(hdr.bounds(&controls), [0.5, 2.]);
        assert_eq!(probe, 6.125);
        let mut close_range = |ctx: &egui::Context, p: &Palette| {
            egui::Window::new("EEP range test").show(ctx, |ui| {
                assert!(!controls.number(ui, p, probe_field(), &mut probe, true));
            });
        };
        test_ui.click(tr!("ui-eep-standard"), &mut close_range);
        assert_eq!(probe_field().bounds(&controls), [0., 2.]);
        assert_eq!(probe, 6.125);
    }
}
