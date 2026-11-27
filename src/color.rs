#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RgbGain {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl RgbGain {
    pub const NEUTRAL: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };

    #[inline]
    pub fn differs_from(self, other: Self, threshold: f32) -> bool {
        abs_f32(self.r - other.r) > threshold
            || abs_f32(self.g - other.g) > threshold
            || abs_f32(self.b - other.b) > threshold
    }
}

#[inline]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

#[inline]
fn max_f32(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline]
pub fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// Kang et al. (2002) Planckian locus chromaticity approximation (CIE 1931 xy).
pub fn planckian_xy(cct: f32) -> (f32, f32) {
    let t = clamp_f32(cct, 1667.0, 25000.0);
    let t1 = 1000.0 / t;
    let t2 = t1 * t1;
    let t3 = t2 * t1;

    let x = if t <= 4000.0 {
        -0.266_123_9 * t3 - 0.234_358_9 * t2 + 0.877_695_6 * t1 + 0.179_910
    } else {
        -3.025_846_9 * t3 + 2.107_037_9 * t2 + 0.222_634_7 * t1 + 0.240_390
    };

    let x2 = x * x;
    let x3 = x2 * x;

    let y = if t <= 2222.0 {
        -1.106_381_4 * x3 - 1.348_110_2 * x2 + 2.185_558_3 * x - 0.202_196_83
    } else if t <= 4000.0 {
        -0.954_947_6 * x3 - 1.374_185_9 * x2 + 2.091_370_2 * x - 0.167_488_67
    } else {
        3.081_758_0 * x3 - 5.873_386_7 * x2 + 3.751_130_0 * x - 0.370_014_83
    };

    (x, y)
}

/// Convert correlated color temperature (Kelvin) to normalized linear sRGB ratios.
fn planckian_linear_srgb_raw(cct: f32) -> (f32, f32, f32) {
    let (x, y) = planckian_xy(cct);
    let cap_x = x / y;
    let cap_y = 1.0_f32;
    let cap_z = (1.0 - x - y) / y;

    // Standard IEC 61966-2-1 XYZ -> Linear sRGB (D65) matrix.
    let r = max_f32(0.0, 3.240_454_2 * cap_x - 1.537_138_5 * cap_y - 0.498_531_4 * cap_z);
    let g = max_f32(0.0, -0.969_266_0 * cap_x + 1.876_010_8 * cap_y + 0.041_556_0 * cap_z);
    let b = max_f32(0.0, 0.055_643_4 * cap_x - 0.204_025_9 * cap_y + 1.057_225_2 * cap_z);

    let peak = max_f32(r, max_f32(g, b));
    if peak <= 0.0 {
        return (1.0, 1.0, 1.0);
    }
    (r / peak, g / peak, b / peak)
}

/// Compute D65-referenced compositor RGB color gains for a target CCT (K) and luminance scalar.
pub fn cct_to_rgb_gain(cct: f32, luminance: f32) -> RgbGain {
    let lum = clamp_f32(luminance, 0.05, 1.0);
    let raw = planckian_linear_srgb_raw(cct);
    // White-balance relative to Kang 6500K so 6500K maps cleanly to (1.0, 1.0, 1.0) * lum.
    let ref_d65 = planckian_linear_srgb_raw(6500.0);

    let wr = raw.0 / ref_d65.0;
    let wg = raw.1 / ref_d65.1;
    let wb = raw.2 / ref_d65.2;

    let peak = max_f32(wr, max_f32(wg, wb));
    if peak <= 0.0 {
        return RgbGain {
            r: lum,
            g: lum,
            b: lum,
        };
    }

    RgbGain {
        r: (wr / peak) * lum,
        g: (wg / peak) * lum,
        b: (wb / peak) * lum,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        abs_f32(a - b) <= eps
    }

    #[test]
    fn daylight_6500k_is_neutral() {
        let g = cct_to_rgb_gain(6500.0, 1.0);
        assert!(approx(g.r, 1.0, 1e-5), "r={}", g.r);
        assert!(approx(g.g, 1.0, 1e-5), "g={}", g.g);
        assert!(approx(g.b, 1.0, 1e-5), "b={}", g.b);
    }

    #[test]
    fn warm_3200k_luminance_0_8() {
        let g = cct_to_rgb_gain(3200.0, 0.8);
        assert!(approx(g.r, 0.80, 0.01), "r={}", g.r);
        assert!(g.g > 0.39 && g.g < 0.47, "g={}", g.g);
        assert!(g.b > 0.12 && g.b < 0.20, "b={}", g.b);
    }

    #[test]
    fn night_2500k_luminance_0_65() {
        let g = cct_to_rgb_gain(2500.0, 0.65);
        assert!(approx(g.r, 0.65, 0.01), "r={}", g.r);
        assert!(g.g > 0.22 && g.g < 0.29, "g={}", g.g);
        assert!(g.b > 0.03 && g.b < 0.08, "b={}", g.b);
    }

    #[test]
    fn blue_decreases_monotonically_as_cct_drops() {
        let ccts = [6500.0_f32, 4000.0, 3200.0, 2500.0, 1900.0];
        let mut prev_b = 2.0_f32;
        for &cct in &ccts {
            let g = cct_to_rgb_gain(cct, 1.0);
            assert!(g.b <= prev_b, "blue did not decrease at {cct}K");
            prev_b = g.b;
        }
    }

    #[test]
    fn differs_from_respects_threshold() {
        let a = RgbGain {
            r: 0.8,
            g: 0.4,
            b: 0.15,
        };
        let b = RgbGain {
            r: 0.8,
            g: 0.4015,
            b: 0.15,
        };
        let c = RgbGain {
            r: 0.8,
            g: 0.403,
            b: 0.15,
        };
        assert!(!a.differs_from(b, 0.002));
        assert!(a.differs_from(c, 0.002));
    }
}
