// What VP8 (RFC 6386, 12) and VP9 (8.5.1) predict a block by alike from the pixels around it: the predictors without a direction, and the rounded means those along one are made of.

// The value of a missing edge's pixels: above the frame, and left of it.
pub(super) const ABOVE_EDGE: u8 = 127;
pub(super) const LEFT_EDGE: u8 = 129;
// The DC of a block with neither edge.
const NO_EDGE_DC: u8 = 128;

// The pixels around a block that predict it: the row above, the column to the left and the pixel above the column.
pub(super) struct Edges<'a> {
    pub(super) above: &'a [u8],
    pub(super) left: &'a [u8],
    pub(super) corner: u8,
    pub(super) has_above: bool,
    pub(super) has_left: bool,
}

// A predictor without a direction, which each codec numbers its own way.
#[derive(Clone, Copy)]
pub(super) enum Predictor {
    Dc,
    Vertical,
    Horizontal,
    TrueMotion,
}

#[inline]
fn sum(pixels: &[u8]) -> u32 {
    pixels.iter().map(|&pixel| u32::from(pixel)).sum()
}

// DC averages the edges the frame has: both, one, or neither.
fn dc(edges: &Edges<'_>, size: usize) -> u8 {
    let shift = size.trailing_zeros();
    let (above, left) = (&edges.above[..size], &edges.left[..size]);
    let value = match (edges.has_above, edges.has_left) {
        (true, true) => (sum(above) + sum(left) + size as u32) >> (shift + 1),
        (true, false) => (sum(above) + size as u32 / 2) >> shift,
        (false, true) => (sum(left) + size as u32 / 2) >> shift,
        (false, false) => u32::from(NO_EDGE_DC),
    };
    value as u8
}

// Predicts a square block of `size` into the plane at `at`.
pub(super) fn predict(
    predictor: Predictor,
    size: usize,
    edges: &Edges<'_>,
    plane: &mut [u8],
    at: usize,
    stride: usize,
) {
    let above = &edges.above[..size];
    let rows = plane[at..].chunks_mut(stride).take(size).map(|row| &mut row[..size]).zip(edges.left);
    match predictor {
        Predictor::Dc => {
            let value = dc(edges, size);
            rows.for_each(|(row, _)| row.fill(value));
        }
        Predictor::Vertical => rows.for_each(|(row, _)| row.copy_from_slice(above)),
        Predictor::Horizontal => rows.for_each(|(row, &left)| row.fill(left)),
        Predictor::TrueMotion => rows.for_each(|(row, &left)| {
            let base = i32::from(left) - i32::from(edges.corner);
            for (pixel, &top) in row.iter_mut().zip(above) {
                *pixel = (base + i32::from(top)).clamp(0, 255) as u8;
            }
        }),
    }
}

#[inline]
pub(super) const fn average3(first: u8, second: u8, third: u8) -> u8 {
    ((first as u32 + 2 * second as u32 + third as u32 + 2) >> 2) as u8
}

#[inline]
pub(super) const fn average2(first: u8, second: u8) -> u8 {
    ((first as u32 + second as u32 + 1) >> 1) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn edges<'a>(above: &'a [u8], left: &'a [u8], corner: u8) -> Edges<'a> {
        Edges { above, left, corner, has_above: true, has_left: true }
    }

    fn block(predictor: Predictor, size: usize, edges: &Edges<'_>) -> Vec<u8> {
        let mut plane = vec![0u8; size * size];
        predict(predictor, size, edges, &mut plane, 0, size);
        plane
    }

    #[test]
    fn predictors_by_edges() {
        let above: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
        let left: [u8; 8] = [100, 110, 120, 130, 140, 150, 160, 170];
        let full = edges(&above, &left, 5);
        assert_eq!(block(Predictor::Dc, 8, &full), [90; 64], "(360 + 1080 + 8) >> 4");
        let without_left = Edges { has_left: false, ..edges(&above, &left, 5) };
        assert_eq!(block(Predictor::Dc, 8, &without_left), [45; 64], "the row above alone: (360 + 4) >> 3");
        let without_above = Edges { has_above: false, ..edges(&above, &left, 5) };
        assert_eq!(block(Predictor::Dc, 8, &without_above), [135; 64], "the column to the left alone: (1080 + 4) >> 3");
        let neither = Edges { has_above: false, has_left: false, ..edges(&above, &left, 5) };
        assert_eq!(block(Predictor::Dc, 8, &neither), [128; 64], "neither edge: the middle grey");
        let vertical = block(Predictor::Vertical, 8, &full);
        assert!(vertical.chunks(8).all(|row| row == above), "every row is the row above");
        let horizontal = block(Predictor::Horizontal, 8, &full);
        assert!(
            horizontal.chunks(8).zip(left).all(|(row, value)| row.iter().all(|&pixel| pixel == value)),
            "every column is the column to the left"
        );
        let true_motion = block(Predictor::TrueMotion, 8, &edges(&above, &left, 150));
        assert_eq!(true_motion[..8], [0, 0, 0, 0, 0, 10, 20, 30], "100 + above - 150, held at 0");
        assert_eq!(true_motion[56..], [30, 40, 50, 60, 70, 80, 90, 100], "170 + above - 150");
        let bright = block(Predictor::TrueMotion, 8, &edges(&[250; 8], &[250; 8], 10));
        assert_eq!(bright, [255; 64], "250 + 250 - 10, held at 255");
    }
}
