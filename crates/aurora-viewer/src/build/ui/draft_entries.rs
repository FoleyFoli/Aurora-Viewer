//! Precision fields for the active local selection and recovery of unconfirmed submissions.
use super::{BuildTool, Palette, Unit, World, precision, widgets};
use crate::build::local_draft::{DraftBook, DraftEntry, DraftStatus};
use aurora_i18n::tr;
use glam::{EulerRot, Quat};
use std::ops::RangeInclusive;

#[derive(Clone)]
struct Editor {
    original: DraftEntry,
    position: [f32; 3],
    angles: [f32; 3],
    scale_percent: [f32; 3],
    inspected: bool,
}

impl Editor {
    fn new(entry: &DraftEntry) -> Self {
        let (z, y, x) = Quat::from_array(entry.rotation).to_euler(EulerRot::ZYX);
        Self {
            original: entry.clone(),
            position: entry.position,
            angles: [x.to_degrees(), y.to_degrees(), z.to_degrees()],
            scale_percent: entry.scale.map(|s| s * 100.),
            inspected: false,
        }
    }

    fn changed(&self) -> Option<DraftEntry> {
        let mut out = self.original.clone();
        let before = Self::new(&self.original);
        if before.angles != self.angles {
            let [x, y, z] = self.angles.map(f32::to_radians);
            out.rotation = Quat::from_euler(EulerRot::ZYX, z, y, x).normalize().to_array();
        }
        out.position = self.position;
        if before.scale_percent != self.scale_percent {
            out.scale = self.scale_percent.map(|v| v * 0.01);
            // A sample at the old dimensions says nothing certain about
            // the land impact of the resized mesh.
            out.estimated_li = None;
        }
        (out != self.original).then_some(out)
    }
}

pub(super) fn selection(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, scene: &crate::scene::Scene) {
    if !tool.draft_context_matches(world) || world.rlva.has("showinv") || world.rlva_drops_picks() {
        return;
    }
    let ids = tool.selected_draft_ids();
    if !tool.placement_group.roots().is_empty() || ids.iter().any(|id| tool.entry_queued_for_publish(*id)) {
        return;
    }
    let lines = tool.selected_local_lines().count();
    if lines > 0 {
        ui.label(tr!("arrange-selection-line-scope", lines = lines, objects = ids.len()));
    }
    super::group::surface_options(ui, p, tool);
    tool.draft_gizmo_controls(ui, p, world, scene);
    if widgets::flat_button(ui, p, tr!("arrange-local-move-selection")).clicked() {
        tool.arm_arrange_local_move();
    }
    if tool.single_selected_local_line().is_some() {
        return;
    }
    relative_fields(ui, p, tool, world, &ids);
    let [id] = ids.as_slice() else { return };
    if tool.draft_book.as_ref().is_some_and(|b| b.line_for_member(*id).is_some()) {
        return;
    }
    let Some(entry) = tool
        .draft_book
        .as_ref()
        .and_then(|b| b.entry(*id))
        .cloned()
        .filter(|e| e.status == DraftStatus::Local)
    else {
        return;
    };
    if let Some(offset) = tool.object_placer.prepare_offset(entry.item)
        && let Some(updated) = source_offset(ui, p, entry.id, offset)
    {
        tool.set_selected_source_offset(world, scene, entry.id, updated);
    }
    widgets::collapsing(ui, p, "arrange-local-precision", tr!("arrange-local-precision"), false, |ui| {
        let mut editor = Editor::new(&entry);
        if let Some((original, values)) = tool.scene_history.fields.absolute.get(id)
            && *original == entry
        {
            [editor.position, editor.angles, editor.scale_percent] = *values;
        }
        let before = [editor.position, editor.angles, editor.scale_percent];
        let scalable = tool.object_placer.draft_scalable(world, entry.item);
        if let Some(result) = edit_local(ui, p, world, tool.draft_book.as_mut().unwrap(), &mut editor, scalable) {
            match result {
                Ok(()) => {
                    std::sync::Arc::make_mut(&mut tool.scene_history.fields).absolute.remove(id);
                    if let Some(new_entry) = tool.draft_book.as_ref().and_then(|b| b.entry(*id)).cloned() {
                        tool.remember_selected_size(world, &entry, &new_entry);
                    }
                    return;
                }
                Err(error) => tool.status = tr!("arrange-draft-edit-error", error = error.to_string()),
            }
        }
        let after = [editor.position, editor.angles, editor.scale_percent];
        if before != after {
            let fields = std::sync::Arc::make_mut(&mut tool.scene_history.fields);
            if editor.changed().is_some() {
                fields.absolute.insert(*id, (entry.clone(), after));
            } else {
                fields.absolute.remove(id);
            }
        }
    });
}

/// Scrub locally, then journal one calibration and one placement adjustment on
/// release. An interrupted gesture must not commit when the row is reopened.
fn source_offset(ui: &mut egui::Ui, p: &Palette, entry: uuid::Uuid, offset: f32) -> Option<f32> {
    let key = ui.make_persistent_id(("scene-source-offset", entry));
    let frame = ui.ctx().cumulative_frame_nr();
    let pending = ui
        .data(|d| d.get_temp::<(u64, f32, f32)>(key))
        .filter(|(previous, original, _)| previous.saturating_add(1) >= frame && *original == offset)
        .map(|(_, _, value)| value);
    let displayed = pending.unwrap_or(offset);
    let (value, restore) = super::number_row(
        ui,
        tr!("placer-offset-amount"),
        f64::from(displayed),
        Unit::Metres,
        -128.0..=128.0,
        true,
        tr!("placer-offset-axis"),
        Some((p, tr!("scene-restore-offset"), displayed != 0.)),
    );
    let candidate = value.map(|n| n as f32).or(pending);
    let cancelled = ui.input(|i| !i.focused || i.key_pressed(egui::Key::Escape));
    if !restore
        && !cancelled
        && ui.input(|i| i.pointer.primary_down())
        && let Some(value) = candidate
    {
        ui.data_mut(|d| d.insert_temp(key, (frame, offset, value)));
        return None;
    }
    ui.data_mut(|d| d.remove::<(u64, f32, f32)>(key));
    if restore {
        Some(0.)
    } else if cancelled {
        None
    } else {
        candidate.filter(|value| *value != offset)
    }
}

fn relative_fields(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World, ids: &[uuid::Uuid]) {
    let Some(book) = tool.draft_book.as_ref() else { return };
    let key = egui::Id::unique(("arrange-selection-delta", world.agent_id, world.main_region, ids));
    let Some(first) = ids.first().and_then(|id| book.entry(*id)) else {
        return;
    };
    let mut mixed = [false; 3];
    let first_rotation = Quat::from_array(first.rotation);
    for entry in ids.iter().skip(1).filter_map(|id| book.entry(*id)) {
        mixed[0] |= (entry.position[2] - first.position[2]).abs() >= 0.005;
        mixed[1] |= first_rotation.dot(Quat::from_array(entry.rotation)).abs() < 0.999999;
        mixed[2] |= entry.scale.iter().zip(first.scale).any(|(a, b)| (*a - b).abs() >= 0.0001);
    }
    let scalable = tool.local_selection_scalable(world);
    let before = tool.scene_history.fields.relative.get(&key).copied().unwrap_or([0., 0., 100.]);
    let mut values = before;
    let fields = [
        (tr!("arrange-local-height-change"), Unit::Metres, -4096.0..=4096.0, true),
        (tr!("arrange-local-yaw-change"), Unit::Degrees, -360.0..=360.0, true),
        (tr!("arrange-local-scale-change"), Unit::Percent, 1.0..=1000.0, scalable),
    ];
    for (i, (label, unit, range, enabled)) in fields.into_iter().enumerate() {
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let caption = ui.label(label);
                if let Some(v) = precision::field(ui, values[i].into(), unit, range, caption.id) {
                    values[i] = v as f32;
                }
                if mixed[i] {
                    ui.weak(tr!("arrange-local-mixed"));
                }
            })
        });
    }
    if !scalable {
        values[2] = 100.;
    }
    if widgets::action_button_if(
        ui,
        p,
        "check",
        tr!("arrange-draft-save-edit"),
        widgets::ActionKind::Flat,
        egui::vec2(0., 24.),
        values != [0., 0., 100.],
    )
    .clicked()
        && tool.request_local_formation(Some(values))
    {
        values = [0., 0., 100.];
    }
    if before != values {
        let fields = std::sync::Arc::make_mut(&mut tool.scene_history.fields);
        if values == [0., 0., 100.] {
            fields.relative.remove(&key);
        } else {
            fields.relative.insert(key, values);
        }
    }
}

pub(super) fn recovery(ui: &mut egui::Ui, p: &Palette, tool: &mut BuildTool, world: &World) {
    let Some(book) = tool.draft_book.as_mut() else { return };
    let count = tool.draft_session.review_count(book);
    if count == 0 {
        return;
    }
    let review_hint = tr!("arrange-draft-review", count = count);
    if book.summary().local > 0 {
        ui.colored_label(
            p.amber,
            tr!("arrange-publish-other-entries", count = count, button = tr!("arrange-make-live")),
        )
        .on_hover_text(review_hint);
    } else {
        ui.colored_label(p.amber, review_hint);
    }
    widgets::collapsing(ui, p, "arrange-unconfirmed", tr!("arrange-draft-find-uncertain"), false, |ui| {
        let Some(entry) = book.entries().iter().find(|e| tool.draft_session.can_review(e)).cloned() else {
            return;
        };
        let key = egui::Id::unique(("arrange-uncertain", world.agent_id, world.main_region, entry.id));
        let mut editor = ui.data(|d| d.get_temp::<Editor>(key)).unwrap_or_else(|| Editor::new(&entry));
        ui.label(super::model::label(&world.inventory, entry.item));
        if let Some(result) = review(ui, p, book, &mut editor, world) {
            match result {
                Ok(()) => {
                    tool.draft_session.notice.clear();
                    ui.data_mut(|d| d.remove::<Editor>(key));
                    return;
                }
                Err(error) => tool.draft_session.notice = tr!("arrange-draft-edit-error", error = error.to_string()),
            }
        }
        ui.data_mut(|d| d.insert_temp(key, editor));
    });
}

fn coordinates(ui: &mut egui::Ui, pos: [f32; 3]) {
    ui.label(format!(
        "{}   {:.2}, {:.2}, {:.2}",
        tr!("ik-inspector-position"),
        pos[0],
        pos[1],
        pos[2]
    ));
}

fn review(ui: &mut egui::Ui, p: &Palette, book: &mut DraftBook, editor: &mut Editor, world: &World) -> Option<std::io::Result<()>> {
    coordinates(ui, editor.original.position);
    let birth = book.birth_contact(editor.original.id);
    if let Some(([x, y, z], floor)) = birth {
        if let Some(low) = floor {
            ui.label(tr!(
                "arrange-draft-birth-column",
                x = format!("{x:.2}"),
                y = format!("{y:.2}"),
                low = format!("{low:.2}"),
                high = format!("{z:.2}")
            ));
        } else {
            ui.label(tr!(
                "arrange-draft-birth-position",
                x = format!("{x:.2}"),
                y = format!("{y:.2}"),
                z = format!("{z:.2}")
            ));
        }
    }
    let identified = book.identified_root(editor.original.id);
    let present = identified.is_some_and(|id| world.objects.index_of_uuid(&id).is_some());
    if let Some(id) = identified {
        ui.label(tr!("arrange-live-verified-root", id = id.to_string()));
    }
    ui.weak(tr!("arrange-draft-review-help"));
    widgets::checkbox(
        ui,
        p,
        &mut editor.inspected,
        if birth.is_some() {
            tr!("arrange-draft-inspected-both")
        } else {
            tr!("arrange-draft-inspected")
        },
    );
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(editor.inspected, egui::Button::new(tr!("arrange-draft-object-found")))
            .clicked()
        {
            return Some(book.discard_uncertain(editor.original.id));
        }
        if ui
            .add_enabled(editor.inspected && !present, egui::Button::new(tr!("arrange-draft-object-missing")))
            .clicked()
        {
            return Some(book.reset_unsubmitted(editor.original.id));
        }
        None
    })
    .inner
}

fn edit_local(
    ui: &mut egui::Ui,
    p: &Palette,
    world: &World,
    book: &mut DraftBook,
    editor: &mut Editor,
    can_resize: bool,
) -> Option<std::io::Result<()>> {
    let region = world.main_region.and_then(|h| world.regions.get(&h))?;
    let max_x = (region.heightmap.size_x as f64 - 0.01).max(0.);
    let max_y = (region.heightmap.size_y as f64 - 0.01).max(0.);
    vector(
        ui,
        tr!("ik-inspector-position"),
        &mut editor.position,
        Unit::Metres,
        [0.0..=max_x, 0.0..=max_y, 0.0..=4096.],
    );
    vector(
        ui,
        tr!("ik-inspector-rotation"),
        &mut editor.angles,
        Unit::Degrees,
        std::array::from_fn(|_| -360.0..=360.0),
    );
    ui.add_enabled_ui(can_resize, |ui| {
        vector(
            ui,
            tr!("arrange-draft-scale-percent"),
            &mut editor.scale_percent,
            Unit::Percent,
            std::array::from_fn(|_| 1.0..=1000.),
        )
    });
    if editor.scale_percent != [100.; 3] && widgets::flat_button(ui, p, tr!("hud-local-scale-reset")).clicked() {
        editor.scale_percent = [100.; 3];
    }
    ui.horizontal_wrapped(|ui| {
        let changed = editor
            .changed()
            .filter(|e| can_resize || e.scale == editor.original.scale || e.scale == [1.; 3]);
        if widgets::action_button_if(
            ui,
            p,
            "check",
            tr!("arrange-draft-save-edit"),
            widgets::ActionKind::Flat,
            egui::vec2(0., 24.),
            changed.is_some(),
        )
        .clicked()
            && let Some(edited) = changed
        {
            return Some(book.update(edited));
        }
        if widgets::action_button(ui, p, "trash", tr!("common-remove"), widgets::ActionKind::Flat, egui::vec2(0., 24.)).clicked() {
            return Some(book.remove(editor.original.id));
        }
        None
    })
    .inner
}

fn vector(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3], unit: Unit, ranges: [RangeInclusive<f64>; 3]) {
    ui.label(label);
    let width = ((ui.available_width() - 6. * ui.spacing().item_spacing.x - 38.) / 3.).clamp(32., 90.);
    ui.horizontal_wrapped(|ui| {
        for (axis, (name, bounds)) in ["X", "Y", "Z"].into_iter().zip(ranges).enumerate() {
            ui.label(name);
            if let Some(value) = precision::field_sized(
                ui,
                width,
                values[axis].into(),
                unit,
                bounds,
                precision::Caption::Name(&format!("{label} {name}")),
            ) {
                values[axis] = value as f32;
            }
        }
    });
}
