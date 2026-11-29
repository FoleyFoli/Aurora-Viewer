use super::*;
use crate::ui::widgets::elide_tests::{Frames, Text, painted};

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

// Use the actual painted hour ticks to hit the graph and handles at either width.
fn tick_bounds(texts: &[Text]) -> (f32, f32, f32) {
    let midnight = texts
        .iter()
        .filter(|t| t.source == "00:00")
        .max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .unwrap();
    let end = painted(texts, "24:00");
    (midnight.rect.left(), end.rect.right(), end.rect.top())
}

#[test]
fn existing_cycles_show_the_native_ribbon_and_scrub_without_changing_the_asset() {
    let mut editor = DayEditorUi::default();
    let day = DayDoc::temperate_equinox();
    let original = day.to_asset();
    editor.start(day, None, Rights::FREE);
    let mut frames = Frames::new();
    let p = crate::theme::Theme::default().palette();
    let mut out = Vec::new();
    for width in [600., 820.] {
        let mut frame = |events| {
            frames.run(events, |ui| {
                ui.set_width(width);
                editor.timeline(ui, &p, &mut out);
            })
        };
        let texts = frame(vec![]);
        assert!(texts.iter().any(|t| t.source == tr!("ui-eep-ribbon-daylight")));
        assert!(texts.iter().any(|t| t.source == tr!("ui-eep-ribbon-night")));
        assert!(texts.iter().any(|t| t.source.starts_with(tr!("ui-environment-sunrise"))));
        assert!(texts.iter().any(|t| t.source.starts_with(tr!("ui-bars-sunset"))));
        let (left, right, tick_y) = tick_bounds(&texts);
        let pos = egui::pos2(left + 0.372 * (right - left), tick_y - 18.);
        frame(vec![egui::Event::PointerMoved(pos)]);
        frame(vec![button(pos, true)]);
        frame(vec![button(pos, false)]);
        assert!((editor.pos - 0.372).abs() < 0.002);
        let sky = editor.shown().unwrap().0;
        assert_eq!(
            editor.plot_elevations(editor.pos, TRACK_GROUND),
            [altitude(&sky, false), altitude(&sky, true)]
        );
    }
    assert_eq!(editor.doc.as_ref().unwrap().to_asset(), original);
    assert!(!editor.dirty && editor.undo.is_empty());
}

#[test]
fn dragging_the_sunrise_marker_changes_only_the_proposed_orbit() {
    let mut editor = DayEditorUi::default();
    let day = DayDoc::temperate_equinox();
    let original = day.to_asset();
    editor.start(day, None, Rights::FREE);
    editor.planner.open = true;
    editor.planner.proposed = true;
    editor.ensure_orbit();
    let before = editor.orbit_handles().unwrap();
    let mut frames = Frames::new();
    let p = crate::theme::Theme::default().palette();
    let mut out = Vec::new();
    let mut frame = |events| {
        frames.run(events, |ui| {
            ui.set_width(660.);
            editor.timeline(ui, &p, &mut out);
        })
    };
    let texts = frame(vec![]);
    let (left, right, _) = tick_bounds(&texts);
    let y = painted(&texts, &format!("{} {}", tr!("ui-environment-sunrise"), clock(before[1])))
        .rect
        .center()
        .y;
    let at = |time| egui::pos2(left + (right - left) * time, y);
    let old = at(before[1]);
    let moved = at(0.19);
    frame(vec![egui::Event::PointerMoved(old)]);
    frame(vec![button(old, true)]);
    frame(vec![egui::Event::PointerMoved(at(0.16))]);
    frame(vec![egui::Event::PointerMoved(moved)]);
    frame(vec![button(moved, false)]);
    let after = editor.orbit_handles().unwrap();
    assert!((after[1] - 0.19).abs() < 0.002);
    assert!((after[2] - before[2]).abs() < 1e-5);
    let pos = 0.61;
    editor.set_pos(pos);
    let sky = editor.shown().unwrap().0;
    let shown = [altitude(&sky, false), altitude(&sky, true)];
    let plotted = editor.plot_elevations(pos, TRACK_GROUND);
    for (a, b) in shown.into_iter().zip(plotted) {
        assert!((a - b).abs() < 0.0001);
    }
    assert_eq!(editor.doc.as_ref().unwrap().to_asset(), original);
    assert!(!editor.dirty && editor.undo.is_empty());
}

#[test]
fn coincident_bodies_have_two_visible_glyphs_at_both_midnights() {
    let mut day = DayDoc::temperate_equinox();
    // A real EEP sky is allowed to give both bodies the same rotation.
    let mut key = day.tracks[TRACK_GROUND][0].1.clone();
    let sun = key["sun_rotation"].clone();
    key.insert("moon_rotation", sun);
    day.tracks[TRACK_GROUND] = vec![(0., key)];
    let mut editor = DayEditorUi::default();
    editor.start(day, None, Rights::FREE);
    let mut frames = Frames::new();
    let p = crate::theme::Theme::default().palette();
    let mut actions = Vec::new();
    for pos in [0., 1.] {
        editor.set_pos(pos);
        let shapes = frames.shapes(vec![], |ui| {
            ui.set_width(600.);
            editor.timeline(ui, &p, &mut actions);
        });
        let disks: Vec<_> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Circle(c) if c.radius == 8.5 => Some(c.center),
                _ => None,
            })
            .collect();
        assert_eq!(disks.len(), 2);
        assert!(disks[0].distance(disks[1]) >= 16.9);
    }
}
