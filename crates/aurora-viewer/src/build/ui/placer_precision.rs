//! Placement fields use a spring-loaded drag. The distance above/below the
//! original press controls speed, including while the pointer is stationary.
use super::super::common::{self, FieldEnd};
use crate::ui::widgets;
use std::ops::RangeInclusive;

#[derive(Clone, Copy)]
pub(super) enum Unit {
    Metres,
    Dimension,
    Degrees,
    Percent,
    Count,
}

impl Unit {
    fn step(self) -> f64 {
        match self {
            Self::Metres | Self::Dimension => 0.01,
            Self::Degrees => 0.1,
            Self::Percent | Self::Count => 1.0,
        }
    }

    fn decimals(self) -> usize {
        match self {
            Self::Metres => 2,
            Self::Dimension => 3,
            Self::Degrees => 1,
            Self::Percent | Self::Count => 0,
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Metres | Self::Dimension => " m",
            Self::Degrees => "°",
            Self::Percent => "%",
            Self::Count => "",
        }
    }

    fn parse(self, text: &str) -> Option<f64> {
        aurora_i18n::parse_number(text).filter(|v| v.is_finite() && (self.decimals() != 0 || v.fract() == 0.0))
    }

    fn quantize(self, value: f64) -> f64 {
        let scale = 10.0_f64.powi(self.decimals() as i32);
        (value * scale).round() / scale
    }
}

#[derive(Clone, Copy)]
struct Scrub {
    origin_y: f32,
    value: f64,
    time: f64,
}

impl Scrub {
    fn advance(&mut self, pointer_y: f32, now: f64, step: f64, range: &RangeInclusive<f64>) {
        // A small neutral zone makes it easy to stop at the original press.
        // Keep substep distance between frames so 144 Hz and 30 Hz agree.
        let dy = f64::from(self.origin_y - pointer_y);
        let travel = (dy.abs() - 3.0).clamp(0.0, 400.0);
        let steps_per_second = travel * (0.12 + 0.009 * travel);
        let elapsed = (now - self.time).clamp(0.0, 0.1);
        self.time = now;
        self.value = (self.value + dy.signum() * steps_per_second * step * elapsed).clamp(*range.start(), *range.end());
    }
}

pub(super) fn width(ui: &egui::Ui) -> f32 {
    (84. * common::font_scale(ui)).min(ui.available_width().max(32.))
}

/// Uses the normal Build step arrows, locale-aware typing, Enter/Escape
/// behavior, keyboard nudges and wheel preference. Values change only after
/// a deliberate edit; reading a rounded display leaves the live pose alone.
pub(super) fn field(ui: &mut egui::Ui, before: f64, unit: Unit, range: RangeInclusive<f64>, label: egui::Id) -> Option<f64> {
    field_sized(ui, width(ui), before, unit, range, Caption::Label(label))
}

pub(super) enum Caption<'a> {
    Label(egui::Id),
    Name(&'a str),
}

pub(super) fn field_sized(
    ui: &mut egui::Ui,
    width: f32,
    before: f64,
    unit: Unit,
    range: RangeInclusive<f64>,
    caption: Caption<'_>,
) -> Option<f64> {
    let height = (22. * common::font_scale(ui)).max(ui.spacing().interact_size.y);
    let step = unit.step();
    let mut next = before;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let input = rect.with_max_x(rect.right() - 13.);
    let mut editor = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(input)
            .layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    editor.set_clip_rect(ui.clip_rect().intersect(input));
    let field = {
        let ui = &mut editor;
        let id = ui.next_auto_id();
        let dragging = ui.ctx().is_being_dragged(id);
        let mut response = ui.add(
            egui::DragValue::new(&mut next)
                .min_size(egui::vec2(0., height))
                .range(range.clone())
                .clamp_existing_to_range(false)
                .speed(if dragging { 0.0 } else { step })
                .fixed_decimals(unit.decimals())
                .suffix(unit.suffix())
                .custom_parser(move |text| unit.parse(text))
                .update_while_editing(false),
        );
        let state_id = response.id.with("placement-rate");
        if response.dragged_by(egui::PointerButton::Primary) && ui.is_enabled() && ui.input(|i| i.focused) {
            let (now, origin, pointer) = ui.input(|i| (i.time, i.pointer.press_origin(), i.pointer.interact_pos()));
            if let (Some(origin), Some(pointer)) = (origin, pointer) {
                let mut scrub = ui.data(|data| data.get_temp::<Scrub>(state_id)).unwrap_or(Scrub {
                    origin_y: origin.y,
                    value: before,
                    time: now,
                });
                scrub.advance(pointer.y, now, step, &range);
                next = if scrub.value == before {
                    before
                } else {
                    unit.quantize(scrub.value)
                };
                ui.data_mut(|data| data.insert_temp(state_id, scrub));
                ui.ctx().request_repaint();
                ui.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                if next != before {
                    // Also engages the viewer's native NumericDrag owner, which
                    // keeps the OS pointer anchored on the field during a scrub.
                    response.mark_changed();
                    response.widget_info(|| egui::WidgetInfo::drag_value(true, next));
                }
            }
        } else {
            ui.data_mut(|data| data.remove::<Scrub>(state_id));
        }
        let response = response.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        match caption {
            Caption::Label(label) => response.labelled_by(label).on_hover_text(aurora_i18n::tr!("placer-number-help")),
            Caption::Name(name) => response
                .accessible_name(name)
                .on_hover_text(format!("{name}\n{}", aurora_i18n::tr!("placer-number-help"))),
        }
    };
    let mut steppers = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.with_min_x(input.right()))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let arrows = widgets::step_buttons(&mut steppers, height);
    let (take, typed) = common::wheel_targets(ui, &field);
    let wheel = widgets::spin_wheel(ui, rect, field.id, take, !typed && !field.dragged() && !field.drag_stopped());
    if !ui.is_enabled() || matches!(common::field_end(ui, &field), FieldEnd::Revert | FieldEnd::Repeat) {
        return None;
    }
    let scale = f64::from(widgets::spin_key_scale(ui.input(|i| i.modifiers)));
    let nudge = f64::from(arrows) * scale + f64::from(wheel.scaled);
    if nudge == 0. && next == before {
        return None;
    }
    let value = unit.quantize(next + nudge * step).clamp(*range.start(), *range.end());
    (value != before).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_rate_drag_is_continuous_reversible_and_frame_rate_independent() {
        let origin_y = 120.;
        let make = || Scrub {
            origin_y,
            value: 0.,
            time: 0.,
        };
        let one_second = |fps: u32, y| {
            let mut drag = make();
            for i in 1..=fps {
                drag.advance(y, f64::from(i) / f64::from(fps), 0.01, &(-128.0..=128.0));
            }
            drag
        };
        let mut near = one_second(30, 100.);
        let far = one_second(144, 80.);
        assert!(far.value > 2.0 * near.value);
        assert!((one_second(144, 100.).value - near.value).abs() < 1e-12);
        let held = near.value;
        near.advance(origin_y, 1.05, 0.01, &(-128.0..=128.0));
        assert_eq!(near.value, held);
        near.advance(origin_y + 20., 1.1, 0.01, &(-128.0..=128.0));
        assert!(near.value < held);
    }

    struct Field {
        ctx: egui::Context,
        value: f64,
        rect: egui::Rect,
        time: f64,
    }

    impl Field {
        fn new() -> Self {
            let mut field = Self {
                ctx: Default::default(),
                value: 0.0,
                rect: egui::Rect::NOTHING,
                time: 0.0,
            };
            for _ in 0..2 {
                field.frame(vec![]);
            }
            field
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 1.0 / 60.0;
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    events,
                    time: Some(self.time),
                    focused: true,
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 300.))),
                    ..Default::default()
                },
                |ui| {
                    ui.add_space(100.);
                    let label = ui.label("Offset");
                    let row = ui.horizontal(|ui| field(ui, self.value, Unit::Metres, -128.0..=128.0, label.id));
                    self.rect = row.response.rect;
                    if let Some(new) = row.inner {
                        self.value = new;
                    }
                },
            );
            output.textures_delta.clear();
        }

        fn button(&mut self, pos: egui::Pos2, pressed: bool) {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        fn key(&mut self, key: egui::Key) {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
    }

    #[test]
    fn placement_number_accepts_typed_metres_and_keyboard_and_button_single_steps() {
        let mut f = Field::new();
        let up = egui::pos2(f.rect.right() - 6., f.rect.top() + 4.);
        f.button(up, true);
        f.button(up, false);
        assert_eq!(f.value, 0.01);
        let field = egui::pos2(f.rect.left() + 20., f.rect.center().y);
        f.button(field, true);
        f.button(field, false);
        f.frame(vec![]);
        f.key(egui::Key::ArrowUp);
        assert_eq!(f.value, 0.02);
        f.key(egui::Key::ArrowDown);
        assert_eq!(f.value, 0.01);
        f.frame(vec![
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Text("2.75".into()),
        ]);
        f.key(egui::Key::Enter);
        f.frame(vec![]);
        assert_eq!(f.value, 2.75);
        assert_eq!(Unit::Count.parse("8.25"), None);
        assert_eq!(Unit::Count.parse("8"), Some(8.0));
        assert_eq!(Unit::Degrees.parse("NaN"), None);
    }

    #[test]
    fn placement_number_changes_while_pointer_is_held_away_and_stops_at_center_or_release() {
        let mut f = Field::new();
        let origin = egui::pos2(f.rect.left() + 20., f.rect.center().y);
        f.button(origin, true);
        let up = origin - egui::vec2(0., 45.);
        f.frame(vec![egui::Event::PointerMoved(up)]);
        for _ in 0..30 {
            f.frame(vec![]);
        }
        assert!(f.value > 0.05);
        f.frame(vec![egui::Event::PointerMoved(origin)]);
        let stop = f.value;
        for _ in 0..15 {
            f.frame(vec![]);
        }
        assert_eq!(f.value, stop);
        f.frame(vec![egui::Event::PointerMoved(origin + egui::vec2(0., 45.))]);
        for _ in 0..10 {
            f.frame(vec![]);
        }
        assert!(f.value < stop);
        f.button(origin, false);
        let end = f.value;
        for _ in 0..15 {
            f.frame(vec![]);
        }
        assert_eq!(f.value, end);
    }
}
