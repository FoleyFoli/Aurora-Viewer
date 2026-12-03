//! Edit the repeated assets without moving the guide or recording individual motion packets.
use super::*;
use crate::build::object_placer::PlacementAdjustment;

pub(super) struct LineAdjustment {
    mode: PlacementAdjustment,
    start: f32,
    travel: f32,
    moved: bool,
}

impl Draft {
    fn adjustment_value(&self, mode: PlacementAdjustment) -> f32 {
        match mode {
            PlacementAdjustment::Offset => self.height,
            PlacementAdjustment::Rotation => self.yaw_deg,
            PlacementAdjustment::Scale => f32::from(self.transform.scale_percent),
        }
    }

    fn set_adjustment_value(&mut self, mode: PlacementAdjustment, value: f32) {
        if self.adjustment_value(mode) != value {
            match mode {
                PlacementAdjustment::Offset => self.height = value,
                PlacementAdjustment::Rotation => self.yaw_deg = value,
                PlacementAdjustment::Scale => self.transform.scale_percent = value as u16,
            }
            self.dirty = true;
        }
    }
}

impl BuildTool {
    pub(crate) fn begin_line_adjustment(&mut self, world: &World, mode: PlacementAdjustment) -> bool {
        if self.arrange_selecting() || self.arrange_sample_busy() || self.active_line_publishing() {
            return false;
        }
        let Some(line) = &mut self.arrange_line else { return false };
        if line.frozen || line.existing || line.pressed.is_some() || line.region != world.main_region {
            return false;
        }
        let Some(item) = self.object_placer.sources.current_item(world) else {
            return false;
        };
        if mode == PlacementAdjustment::Scale && !self.object_placer.draft_scalable(world, item) {
            return false;
        }
        line.adjustment = Some(LineAdjustment {
            start: line.adjustment_value(mode),
            mode,
            travel: 0.,
            moved: false,
        });
        true
    }

    pub(crate) fn line_adjusting(&self) -> bool {
        self.arrange_line.as_ref().is_some_and(|line| line.adjustment.is_some())
    }

    pub(crate) fn line_adjustment_moved(&self) -> bool {
        self.arrange_line
            .as_ref()
            .and_then(|line| line.adjustment.as_ref())
            .is_some_and(|a| a.moved)
    }

    pub(crate) fn line_adjust_by(&mut self, dx: f32, dy: f32) {
        let Some(line) = &mut self.arrange_line else { return };
        let Some(a) = &mut line.adjustment else { return };
        let delta = if a.mode == PlacementAdjustment::Rotation { dx } else { -dy };
        if !delta.is_finite() {
            return;
        }
        a.travel += delta;
        // Tiny tremors during Ctrl-click back-out and Shift-click selection
        // must not claim the button or produce a spurious history entry.
        a.moved |= a.travel.abs() >= 3.;
        if a.moved {
            let (mode, value) = (a.mode, a.mode.value_at(a.start, a.travel));
            line.set_adjustment_value(mode, value);
        }
    }

    pub(crate) fn finish_line_adjustment(&mut self, world: &World, scene: &Scene, cancel: bool) {
        let Some(line) = &mut self.arrange_line else { return };
        let Some(a) = line.adjustment.take() else { return };
        if !a.moved {
            return;
        }
        if cancel {
            line.set_adjustment_value(a.mode, a.start);
        }
        self.line_refresh(world, scene);
        if !cancel {
            self.finish_line_spacing(world);
        }
    }
}
