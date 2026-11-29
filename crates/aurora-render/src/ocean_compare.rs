//! Nonpersistent offline comparison transport for the FFT water demo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OceanCompare {
    #[default]
    Baseline,
    Geometry,
    Optical,
    Glint,
    GlintControl,
    Gain125,
    Gain150,
    Horizon,
    Spectral,
    SpectralStable,
    SpectralCrests,
    SpectralSky,
    SpectralLight,
    SpectralContrast,
    SpectralSwell,
}
impl OceanCompare {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("geometry") => Self::Geometry,
            Some("optical") => Self::Optical,
            Some("glint") => Self::Glint,
            Some("glint-control") => Self::GlintControl,
            Some("gain125") => Self::Gain125,
            Some("gain150") => Self::Gain150,
            Some("horizon") => Self::Horizon,
            Some("spectral") => Self::Spectral,
            Some("spectral-stable") => Self::SpectralStable,
            Some("spectral-crests") => Self::SpectralCrests,
            Some("spectral-sky") => Self::SpectralSky,
            Some("spectral-light") => Self::SpectralLight,
            Some("spectral-contrast") => Self::SpectralContrast,
            Some("spectral-swell") => Self::SpectralSwell,
            _ => Self::Baseline,
        }
    }
    pub fn offline(self, demo: bool, distance: bool) -> Self {
        if demo && distance { self } else { Self::Baseline }
    }
    pub(crate) fn requested_gain(self) -> f32 {
        match self {
            Self::Gain125 => 1.25,
            Self::Gain150 => 1.5,
            _ => 1.,
        }
    }
    pub(crate) fn gain_uniform(self, admitted: bool, layout: bool, length: f32) -> [f32; 4] {
        // xy select the spectral field. zw independently enable crest lighting
        // and the sky/contrast lighting flags (w bits 0/1) for matched A/Bs.
        let field = match self {
            Self::Horizon => Some([6., 1., 0., 0.]),
            Self::Spectral | Self::SpectralStable => Some([7., 1., 0., 0.]),
            Self::SpectralCrests => Some([7., 1., 1., 0.]),
            Self::SpectralSky => Some([7., 1., 0., 1.]),
            Self::SpectralLight => Some([7., 1., 1., 1.]),
            Self::SpectralContrast => Some([7., 1., 0., 2.]),
            Self::SpectralSwell => Some([7., 1., 1., 3.]),
            _ => None,
        };
        if let Some(field) = field {
            return if admitted && layout && length.is_finite() && (0.5..=2.).contains(&length) {
                field
            } else {
                [0.; 4]
            };
        }
        if admitted && layout && self.requested_gain() > 1. {
            let gain = crate::ocean::comparison_gain_cap(length, self.requested_gain());
            if gain > 1. {
                return [4., gain, 0., 0.];
            }
        }
        self.uniform(admitted)
    }
    pub(crate) fn uniform(self, admitted: bool) -> [f32; 4] {
        if !admitted {
            return [0.; 4];
        }
        // Gain requires the separate layout/control gate; lighting modes stay isolated.
        match self {
            Self::Geometry => [1., 0., 0., 0.],
            Self::Optical => [2., 0., 0., 0.],
            Self::Glint => [3., 0., 0., 0.],
            Self::GlintControl => [5., 0., 0., 0.],
            _ => [0.; 4],
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn water_ocean_compare_exact_parser_and_no_grid() {
        for (token, mode) in [
            ("baseline", OceanCompare::Baseline),
            ("geometry", OceanCompare::Geometry),
            ("optical", OceanCompare::Optical),
            ("glint", OceanCompare::Glint),
            ("glint-control", OceanCompare::GlintControl),
            ("gain125", OceanCompare::Gain125),
            ("gain150", OceanCompare::Gain150),
            ("horizon", OceanCompare::Horizon),
            ("spectral", OceanCompare::Spectral),
            ("spectral-stable", OceanCompare::SpectralStable),
            ("spectral-crests", OceanCompare::SpectralCrests),
            ("spectral-sky", OceanCompare::SpectralSky),
            ("spectral-light", OceanCompare::SpectralLight),
            ("spectral-contrast", OceanCompare::SpectralContrast),
            ("spectral-swell", OceanCompare::SpectralSwell),
        ] {
            assert_eq!(OceanCompare::parse(Some(token)), mode);
            assert_eq!(mode.offline(false, true), OceanCompare::Baseline);
            assert_eq!(mode.offline(true, false), OceanCompare::Baseline);
            assert_eq!(mode.offline(true, true), mode);
            assert_eq!(mode.uniform(false), [0.; 4]);
        }
        for token in [
            None,
            Some("Geometry"),
            Some(" geometry"),
            Some("gain150 "),
            Some("1"),
            Some("glint,gain150"),
            Some("horizon "),
            Some("Horizon"),
            Some("horizon,gain150"),
            Some("Spectral"),
            Some("spectral "),
            Some("spectral,horizon"),
        ] {
            assert_eq!(OceanCompare::parse(token), OceanCompare::Baseline);
        }
    }
    #[test]
    fn water_spectral_lighting_requires_the_current_field_and_keeps_controls_independent() {
        for (mode, crest, lighting) in [
            (OceanCompare::Spectral, 0., 0.),
            (OceanCompare::SpectralStable, 0., 0.),
            (OceanCompare::SpectralCrests, 1., 0.),
            (OceanCompare::SpectralSky, 0., 1.),
            (OceanCompare::SpectralLight, 1., 1.),
            (OceanCompare::SpectralContrast, 0., 2.),
            (OceanCompare::SpectralSwell, 1., 3.),
        ] {
            assert_eq!(mode.gain_uniform(true, true, 1.), [7., 1., crest, lighting]);
            assert_eq!(mode.gain_uniform(false, true, 1.), [0.; 4]);
            assert_eq!(mode.gain_uniform(true, false, 1.), [0.; 4]);
            assert_eq!(mode.gain_uniform(true, true, f32::NAN), [0.; 4]);
            assert_eq!(mode.gain_uniform(true, true, 2.01), [0.; 4]);
        }
    }

    #[test]
    fn water_ocean_compare_continuum_cap() {
        let mut last = 1.5;
        for i in 0..=153600 {
            let length = 0.5 + i as f32 / 102400.;
            let cap = crate::ocean::comparison_gain_cap(length, 1.5);
            assert!((1.0..=1.5).contains(&cap));
            assert!(cap <= last);
            last = cap;
        }
        assert_eq!(crate::ocean::comparison_gain_cap(1., 1.5), 1.5);
        // The calibrated sea puts more energy below the long-pack passband.
        // Even at twice the wavelength the packed L1 is 0.549 m, leaving
        // room for 1.5x under the 0.899 m bound tested against the GPU pack.
        assert_eq!(crate::ocean::comparison_gain_cap(2., 1.5), 1.5);
        for length in [f32::NAN, f32::INFINITY, 0., 2.01] {
            assert_eq!(crate::ocean::comparison_gain_cap(length, 1.5), 1.);
        }
    }
    #[test]
    fn water_ocean_compare_beauty_without_layout_fails_closed() {
        for mode in [OceanCompare::Gain125, OceanCompare::Gain150] {
            assert_eq!(mode.uniform(true), [0.; 4]);
        }
        assert_eq!(OceanCompare::Geometry.uniform(true)[0], 1.);
        assert_eq!(OceanCompare::Optical.uniform(true)[0], 2.);
        assert_eq!(OceanCompare::Glint.uniform(true), [3., 0., 0., 0.]);
        assert_eq!(OceanCompare::GlintControl.uniform(true), [5., 0., 0., 0.]);
    }

    #[test]
    fn water_ocean_gain_admission_and_length_reset() {
        for mode in [OceanCompare::Gain125, OceanCompare::Gain150] {
            assert_eq!(mode.gain_uniform(false, true, 1.), [0.; 4]);
            assert_eq!(mode.gain_uniform(true, false, 1.), [0.; 4]);
            assert_eq!(mode.gain_uniform(true, true, f32::NAN), [0.; 4]);
            let a = mode.gain_uniform(true, true, 1.);
            let b = mode.gain_uniform(true, true, 2.);
            assert_eq!(a[0], 4.);
            assert_eq!(a[1], mode.requested_gain());
            assert_eq!(b[1], crate::ocean::comparison_gain_cap(2., mode.requested_gain()));
        }
        assert_eq!(OceanCompare::Glint.gain_uniform(true, true, 1.), [3., 0., 0., 0.]);
    }
}
