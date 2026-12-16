//! The backlight: its brightness in percent, in steps between the dimmest and the brightest, and the level its LED is driven at.

use crate::base::math::Scale;

pub(crate) const DIMMEST: u8 = 10;
pub(crate) const BRIGHTEST: u8 = 100;
pub(crate) const STEP: u8 = 10;
pub(crate) const SCALE: Scale = Scale { min: DIMMEST, max: BRIGHTEST, step: STEP };

/// The level of a backlight whose brightest is `max`, rounded up so that the dimmest still lights the panel.
pub fn level(max: u32, percent: u8) -> u32 {
    (max * u32::from(percent.min(BRIGHTEST))).div_ceil(u32::from(BRIGHTEST))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlight_share_rounds_up() {
        assert_eq!(level(255, 50), 128);
        assert_eq!((level(255, 0), level(255, BRIGHTEST), level(255, 250)), (0, 255, 255));
        assert_eq!(level(255, DIMMEST), 26);
        assert_eq!(level(255, 1), 3);
    }
}
