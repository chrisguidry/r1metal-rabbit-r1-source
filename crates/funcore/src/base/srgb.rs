// sRGB's transfer curve and its matrix to CIE XYZ (IEC 61966-2-1).

use super::math::power_f64;

const SLOPE: f64 = 12.92;
const KNEE: f64 = 0.04045;
const OFFSET: f64 = 0.055;
const SCALE: f64 = 1.055;
const EXPONENT: f64 = 2.4;
// sRGB's light to CIE XYZ under D65 (IEC 61966-2-1, 5.2).
pub(crate) const TO_XYZ: [[f64; 3]; 3] = [[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]];

pub(crate) fn to_light(code: f64) -> f64 {
    if code <= KNEE {
        return code / SLOPE;
    }
    power_f64((code + OFFSET) / SCALE, EXPONENT)
}

pub(crate) fn from_light(light: f64) -> f64 {
    if light <= KNEE / SLOPE {
        return light * SLOPE;
    }
    SCALE * power_f64(light, 1.0 / EXPONENT) - OFFSET
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways() {
        for code in [0.0, 0.02, 0.04045, 0.3, 0.5, 1.0] {
            assert!((from_light(to_light(code)) - code).abs() < 1e-9, "sRGB's two ways at {code}");
        }
    }
}
