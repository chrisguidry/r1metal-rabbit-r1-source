//! A burst of raw frames made into one, stage by stage, each stage in parts that run at once: the frames' planes, their pyramids, the reference, every other frame laid on it, the noise, the merge.

use crate::base::crew::Part;
use crate::hw::PARTS;
use crate::hw::camera::align;
use crate::hw::camera::align::Field;
use crate::hw::camera::align::Image;
use crate::hw::camera::align::Pyramid;
use crate::hw::camera::frame::Frame;
use crate::hw::camera::merge;
use crate::hw::camera::merge::Merger;
use crate::hw::camera::mosaic::PLANES;
use crate::hw::camera::mosaic::Planes;
use crate::hw::camera::noise::Noise;
use crate::hw::camera::raw::Square;
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

// HDR+ takes the sharpest of the first three frames as the reference.
const REFERENCE_CHOICES: usize = 3;

/// What a burst came to: the merged planes, at `merge::FINE_BITS` more bits than the sensor's, and how.
pub struct Merge {
    pub(super) planes: Planes,
    pub(super) noise: Noise,
    pub(super) frames: usize,
    reference: usize,
}

/// The error text where `Merge::new` makes none.
pub const NO_BURST: &str = "no burst of these frames";

impl Merge {
    /// The merge of the middle squares of `frames`, each stage made in parts `run` may run at once; none without a frame or with one too short.
    pub fn new(frames: &[&[u8]], frame: Frame, mut run: impl FnMut(Vec<Part<'_>>)) -> Option<Merge> {
        if frames.is_empty() || frames.iter().any(|bytes| bytes.len() < frame.bytes()) {
            return None;
        }
        let (square, count) = (Square::middle_of(frame), frames.len());
        let side = square.side as usize / 2;
        let mut planes: Vec<Planes> = (0..count).map(|_| Planes::new(side)).collect();
        let mut merged = Planes::new(side);
        let stride = merged.stride();
        let rows = stride.div_ceil(PARTS);
        let per_frame = rows * count.min(PARTS);
        run(planes
            .iter_mut()
            .zip(frames)
            .flat_map(|(planes, raw)| {
                planes
                    .bands(per_frame)
                    .map(move |mut band| Box::new(move || band.unpack(raw, frame, square)) as Part<'_>)
            })
            .collect());
        let mut pyramids: Vec<Option<Pyramid>> = (0..count).map(|_| None).collect();
        let mut sharpness = vec![0; count];
        run(planes
            .iter()
            .zip(&mut pyramids)
            .zip(&mut sharpness)
            .map(|((planes, pyramid), sharpness)| {
                Box::new(move || {
                    let stride = planes.stride();
                    let mut grey = vec![0u16; stride * stride];
                    planes.grey(0..stride, &mut grey);
                    let grey = Image::new(stride, stride, grey);
                    *sharpness = grey.sharpness();
                    *pyramid = Some(Pyramid::new(grey));
                }) as Part<'_>
            })
            .collect());
        let pyramids: Vec<Pyramid> = pyramids.into_iter().map(|pyramid| pyramid.expect("every part ran")).collect();
        let choices = &sharpness[..count.min(REFERENCE_CHOICES)];
        let reference = (0..choices.len()).max_by_key(|&at| (choices[at], core::cmp::Reverse(at))).unwrap_or(0);
        let mut fields: Vec<Option<Field>> = (0..count).map(|_| None).collect();
        run(fields
            .iter_mut()
            .zip(&pyramids)
            .enumerate()
            .filter(|(at, _)| *at != reference)
            .map(|(_, (field, other))| {
                let reference = &pyramids[reference];
                Box::new(move || *field = Some(align::align(reference, other))) as Part<'_>
            })
            .collect());
        let noise = fields.iter().zip(&pyramids).find_map(|(field, other)| {
            Some(Noise::measure(pyramids[reference].finest(), other.finest(), field.as_ref()?))
        });
        let noise = noise.unwrap_or_default();
        let merger = Merger::default();
        let mut sums: [Vec<f32>; PLANES] = core::array::from_fn(|_| vec![0.0; stride * stride]);
        // A tile row overlaps the tile rows beside it alone: one parity's strips run at once, the other's after them.
        for parity in 0..2 {
            let (merger, frames, fields) = (&merger, &planes[..], &fields[..]);
            let [first, second, third, fourth] = sums.each_mut();
            let pairs = [[first.as_mut_slice(), second.as_mut_slice()], [third.as_mut_slice(), fourth.as_mut_slice()]];
            run(pairs
                .into_iter()
                .enumerate()
                .flat_map(|(pair, sums)| merge::strips(sums, stride, (pair, parity), PARTS.div_ceil(2)))
                .map(|mut strip| {
                    Box::new(move || merger.merge(&mut strip, frames, fields, reference, noise)) as Part<'_>
                })
                .collect());
        }
        let sums = sums.each_ref().map(Vec::as_slice);
        run(merged
            .bands(rows)
            .map(|mut band| {
                let start = band.first() * stride;
                Box::new(move || {
                    for (samples, sums) in band.rows_mut().iter_mut().zip(sums.iter()) {
                        merge::to_fine(&sums[start..start + samples.len()], samples);
                    }
                }) as Part<'_>
            })
            .collect());
        Some(Merge { planes: merged, noise, frames: count, reference })
    }

    /// The frame the others were laid on.
    pub const fn reference(&self) -> usize {
        self.reference
    }

    /// A raw sample's variance per code of light, and with none.
    pub const fn noise(&self) -> (f32, f32) {
        (self.noise.per_code(), self.noise.floor())
    }
}

#[cfg(test)]
pub(super) mod fake {
    use super::*;
    use crate::hw::camera::merge::FINE_BITS;

    // The merge of one raw frame alone, its samples in the merge's sixteenths.
    pub(crate) fn merged(raw: &[u8], frame: Frame) -> Merge {
        let square = Square::middle_of(frame);
        let mut planes = Planes::new(square.side as usize / 2);
        for mut band in planes.bands(4) {
            band.unpack(raw, frame, square);
            for samples in band.rows_mut().iter_mut() {
                samples.iter_mut().for_each(|sample| *sample <<= FINE_BITS);
            }
        }
        Merge { planes, noise: Noise::default(), frames: 1, reference: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::crew::in_order;
    use crate::base::math::xorshift32;
    use crate::hw::camera::frame::BLACK;
    use crate::hw::camera::frame::fake::packed;
    use crate::hw::camera::merge::FINE_BITS;

    fn truth(x: u32, y: u32) -> u32 {
        BLACK + 200 + 3 * x + 2 * y
    }

    #[test]
    fn stages_merge_a_burst() {
        let frame = Frame::whole(160, 128);
        let frames: Vec<Vec<u8>> = (0..4u32)
            .map(|at| {
                packed(frame, |x, y| {
                    let noise = xorshift32((x * 7919 + y * 104_729 + at * 15_485_863) | 1) % 41;
                    (truth(x, y) + noise).saturating_sub(20)
                })
            })
            .collect();
        let raws: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
        let merged = Merge::new(&raws, frame, |parts| {
            assert!(!parts.is_empty(), "every stage handed over has work");
            in_order(parts);
        })
        .unwrap();
        assert_eq!((merged.frames, merged.planes.side()), (4, 64), "four frames, of a square of 128");
        let square = Square::middle_of(frame);
        let (mut merged_error, mut single_error) = (0u64, 0u64);
        let raw = crate::hw::camera::raw::Raw::new(&frames[merged.reference], frame).unwrap();
        for y in 8..120u32 {
            for x in 8..120u32 {
                let expected = truth(x + square.left, y);
                let fine = u32::from(merged.planes.at(x as usize, y as usize));
                merged_error += u64::from((fine >> FINE_BITS).abs_diff(expected));
                single_error += u64::from(raw.at((x + square.left) as usize, y as usize).abs_diff(expected));
            }
        }
        assert!(
            merged_error * 3 < single_error * 2,
            "the merge lies nearer the truth: {merged_error} against {single_error}"
        );
        assert!(
            Merge::new(&[], frame, in_order).is_none() && Merge::new(&[&frames[0][..10]], frame, in_order).is_none(),
            "no merge without a frame or of one too short"
        );
    }
}
