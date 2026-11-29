//! Stationary geometry admission for persistent shore charts.

#[derive(Clone, Copy)]
pub(super) struct Motion {
    pub parent: Option<usize>,
    pub speed_squared: f32,
    pub angular_speed_squared: f32,
}

/// A child inherits its ancestors' motion even when its own network velocity
/// is zero. Incomplete or cyclic chains cannot establish a stationary coast.
/// The bound matches the scene's existing bounded parent traversal policy.
pub(super) fn stationary_ancestry(mut index: usize, mut lookup: impl FnMut(usize) -> Option<Motion>) -> bool {
    for _ in 0..16 {
        let Some(motion) = lookup(index) else { return false };
        if !motion.speed_squared.is_finite()
            || !motion.angular_speed_squared.is_finite()
            || motion.speed_squared > 0.0001
            || motion.angular_speed_squared > 0.0001
        {
            return false;
        }
        let Some(parent) = motion.parent else { return true };
        index = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const STILL: Motion = Motion {
        parent: None,
        speed_squared: 0.0,
        angular_speed_squared: 0.0,
    };

    #[test]
    fn static_linked_surround_and_unlinked_mesh_remain_shores() {
        let nodes = [STILL, Motion { parent: Some(0), ..STILL }, Motion { parent: Some(1), ..STILL }];
        for index in 0..nodes.len() {
            assert!(stationary_ancestry(index, |i| nodes.get(i).copied()));
        }
    }

    #[test]
    fn translating_or_rotating_ancestor_excludes_every_linked_child() {
        for moving in [
            Motion {
                speed_squared: 1.0,
                ..STILL
            },
            Motion {
                angular_speed_squared: 0.25,
                ..STILL
            },
        ] {
            let nodes = [moving, Motion { parent: Some(0), ..STILL }, Motion { parent: Some(1), ..STILL }];
            for index in 0..nodes.len() {
                assert!(!stationary_ancestry(index, |i| nodes.get(i).copied()));
            }
            // An unrelated stationary surface is not affected by that root.
            assert!(stationary_ancestry(3, |i| (i == 3).then_some(STILL)));
        }
    }

    #[test]
    fn missing_parent_and_cycles_do_not_become_false_coastlines() {
        for nodes in [
            vec![Motion { parent: Some(1), ..STILL }],
            vec![Motion { parent: Some(0), ..STILL }],
            vec![Motion { parent: Some(1), ..STILL }, Motion { parent: Some(0), ..STILL }],
        ] {
            assert!(!stationary_ancestry(0, |i| nodes.get(i).copied()));
        }
        assert!(!stationary_ancestry(0, |_| None));
    }

    #[test]
    fn invalid_motion_is_unknown_and_subthreshold_noise_stays_eligible() {
        for speed in [f32::NAN, f32::INFINITY] {
            for motion in [
                Motion {
                    speed_squared: speed,
                    ..STILL
                },
                Motion {
                    angular_speed_squared: speed,
                    ..STILL
                },
            ] {
                assert!(!stationary_ancestry(0, |_| Some(motion)));
            }
        }
        assert!(stationary_ancestry(0, |_| Some(Motion {
            speed_squared: 0.0001,
            angular_speed_squared: 0.0001,
            ..STILL
        })));
    }

    #[test]
    fn parent_walk_has_a_fixed_work_bound() {
        let mut visits = 0;
        assert!(!stationary_ancestry(0, |i| {
            visits += 1;
            Some(Motion {
                parent: Some(i + 1),
                ..STILL
            })
        }));
        assert_eq!(visits, 16);
        assert!(stationary_ancestry(0, |i| Some(Motion {
            parent: (i < 15).then_some(i + 1),
            ..STILL
        })));
    }
}
