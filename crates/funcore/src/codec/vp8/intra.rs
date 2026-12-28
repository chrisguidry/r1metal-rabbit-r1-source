use super::frame::SUBBLOCK;
use super::tables::{
    B_DC_PRED, B_HD_PRED, B_HE_PRED, B_HU_PRED, B_LD_PRED, B_RD_PRED, B_TM_PRED, B_VE_PRED, B_VL_PRED, B_VR_PRED,
    DC_PRED, H_PRED, V_PRED,
};
use crate::codec::intra::{self, Edges, Predictor, average2, average3};

// A subblock reads four pixels above and to its right besides the four above it (RFC 6386, 12.3).
pub(super) const ABOVE_RIGHT: usize = 4;
const SUBBLOCK_PIXELS: usize = SUBBLOCK * SUBBLOCK;

// Predicts a square block in DC_PRED, V_PRED, H_PRED or TM_PRED into the plane at `at` (RFC 6386, 12.2).
pub(super) fn predict(mode: u8, size: usize, edges: &Edges<'_>, plane: &mut [u8], at: usize, stride: usize) {
    let predictor = match mode {
        DC_PRED => Predictor::Dc,
        V_PRED => Predictor::Vertical,
        H_PRED => Predictor::Horizontal,
        _ => Predictor::TrueMotion,
    };
    intra::predict(predictor, size, edges, plane, at, stride);
}

// A subblock in raster order from the eight pixels above, the four to the left and the corner (RFC 6386, 12.3).
pub(super) fn predict_subblock(
    mode: u8,
    above: &[u8; SUBBLOCK + ABOVE_RIGHT],
    left: &[u8; SUBBLOCK],
    corner: u8,
) -> [u8; SUBBLOCK_PIXELS] {
    let (a, l, p) = (above, left, corner);
    let mut block = [0u8; SUBBLOCK_PIXELS];
    match mode {
        B_DC_PRED | B_TM_PRED => {
            let edges = Edges { above: &a[..SUBBLOCK], left: l, corner, has_above: true, has_left: true };
            let predictor = if mode == B_DC_PRED { Predictor::Dc } else { Predictor::TrueMotion };
            intra::predict(predictor, SUBBLOCK, &edges, &mut block, 0, SUBBLOCK);
        }
        B_VE_PRED => {
            let row = [
                average3(p, a[0], a[1]),
                average3(a[0], a[1], a[2]),
                average3(a[1], a[2], a[3]),
                average3(a[2], a[3], a[4]),
            ];
            for line in block.as_chunks_mut::<SUBBLOCK>().0 {
                *line = row;
            }
        }
        B_HE_PRED => {
            let column = [
                average3(p, l[0], l[1]),
                average3(l[0], l[1], l[2]),
                average3(l[1], l[2], l[3]),
                average3(l[2], l[3], l[3]),
            ];
            for (line, value) in block.as_chunks_mut::<SUBBLOCK>().0.iter_mut().zip(column) {
                *line = [value; SUBBLOCK];
            }
        }
        B_LD_PRED => {
            let d = [
                average3(a[0], a[1], a[2]),
                average3(a[1], a[2], a[3]),
                average3(a[2], a[3], a[4]),
                average3(a[3], a[4], a[5]),
                average3(a[4], a[5], a[6]),
                average3(a[5], a[6], a[7]),
                average3(a[6], a[7], a[7]),
            ];
            block = [d[0], d[1], d[2], d[3], d[1], d[2], d[3], d[4], d[2], d[3], d[4], d[5], d[3], d[4], d[5], d[6]];
        }
        B_RD_PRED => {
            let d = [
                average3(l[3], l[2], l[1]),
                average3(l[2], l[1], l[0]),
                average3(l[1], l[0], p),
                average3(l[0], p, a[0]),
                average3(p, a[0], a[1]),
                average3(a[0], a[1], a[2]),
                average3(a[1], a[2], a[3]),
            ];
            block = [d[3], d[4], d[5], d[6], d[2], d[3], d[4], d[5], d[1], d[2], d[3], d[4], d[0], d[1], d[2], d[3]];
        }
        B_VR_PRED => {
            block = [
                average2(p, a[0]),
                average2(a[0], a[1]),
                average2(a[1], a[2]),
                average2(a[2], a[3]),
                average3(l[0], p, a[0]),
                average3(p, a[0], a[1]),
                average3(a[0], a[1], a[2]),
                average3(a[1], a[2], a[3]),
                average3(l[1], l[0], p),
                average2(p, a[0]),
                average2(a[0], a[1]),
                average2(a[1], a[2]),
                average3(l[2], l[1], l[0]),
                average3(l[0], p, a[0]),
                average3(p, a[0], a[1]),
                average3(a[0], a[1], a[2]),
            ];
        }
        B_VL_PRED => {
            block = [
                average2(a[0], a[1]),
                average2(a[1], a[2]),
                average2(a[2], a[3]),
                average2(a[3], a[4]),
                average3(a[0], a[1], a[2]),
                average3(a[1], a[2], a[3]),
                average3(a[2], a[3], a[4]),
                average3(a[3], a[4], a[5]),
                average2(a[1], a[2]),
                average2(a[2], a[3]),
                average2(a[3], a[4]),
                average3(a[4], a[5], a[6]),
                average3(a[1], a[2], a[3]),
                average3(a[2], a[3], a[4]),
                average3(a[3], a[4], a[5]),
                average3(a[5], a[6], a[7]),
            ];
        }
        B_HD_PRED => {
            block = [
                average2(l[0], p),
                average3(l[0], p, a[0]),
                average3(p, a[0], a[1]),
                average3(a[0], a[1], a[2]),
                average2(l[1], l[0]),
                average3(l[1], l[0], p),
                average2(l[0], p),
                average3(l[0], p, a[0]),
                average2(l[2], l[1]),
                average3(l[2], l[1], l[0]),
                average2(l[1], l[0]),
                average3(l[1], l[0], p),
                average2(l[3], l[2]),
                average3(l[3], l[2], l[1]),
                average2(l[2], l[1]),
                average3(l[2], l[1], l[0]),
            ];
        }
        B_HU_PRED => {
            block = [
                average2(l[0], l[1]),
                average3(l[0], l[1], l[2]),
                average2(l[1], l[2]),
                average3(l[1], l[2], l[3]),
                average2(l[1], l[2]),
                average3(l[1], l[2], l[3]),
                average2(l[2], l[3]),
                average3(l[2], l[3], l[3]),
                average2(l[2], l[3]),
                average3(l[2], l[3], l[3]),
                l[3],
                l[3],
                l[3],
                l[3],
                l[3],
                l[3],
            ];
        }
        _ => {}
    }
    block
}

#[cfg(test)]
mod tests {
    use super::super::tables::TM_PRED;
    use super::*;
    use crate::codec::intra::{ABOVE_EDGE, LEFT_EDGE};

    #[test]
    fn whole_block_modes() {
        let (above, left) = ([10, 20, 30, 40], [100, 110, 120, 130]);
        let edges = Edges { above: &above, left: &left, corner: 5, has_above: true, has_left: true };
        let first_two = |mode| {
            let mut block = [0; 16];
            predict(mode, 4, &edges, &mut block, 0, 4);
            [block[0], block[1]]
        };
        assert_eq!(
            [DC_PRED, V_PRED, H_PRED, TM_PRED].map(first_two),
            [[70, 70], [10, 20], [100, 100], [105, 115]],
            "each mode by its predictor: the mean of both edges, the row above, the column to the left, true motion"
        );
    }

    #[test]
    fn subblock_predictors() {
        let above = [10, 20, 30, 40, 50, 60, 70, 80];
        let left = [90, 100, 110, 120];
        let corner = 0;
        let rows = |mode| predict_subblock(mode, &above, &left, corner);
        assert_eq!(rows(B_DC_PRED), [65; 16], "(100 + 420 + 4) >> 3");
        assert_eq!(rows(B_TM_PRED)[..4], [100, 110, 120, 130], "90 + above - 0");
        assert_eq!(rows(B_VE_PRED)[..4], [10, 20, 30, 40], "the row above smoothed, its first pixel with the corner");
        assert_eq!(rows(B_VE_PRED)[12..], [10, 20, 30, 40], "the same in every row");
        assert_eq!(
            [rows(B_HE_PRED)[0], rows(B_HE_PRED)[4], rows(B_HE_PRED)[8], rows(B_HE_PRED)[12]],
            [70, 100, 110, 118],
            "(0 + 180 + 100 + 2) >> 2 and so on, the last with the bottom pixel twice"
        );
        assert_eq!(
            rows(B_LD_PRED),
            [20, 30, 40, 50, 30, 40, 50, 60, 40, 50, 60, 70, 50, 60, 70, 78],
            "down and to the left; the last diagonal has no pixel past the eighth"
        );
        assert_eq!(rows(B_RD_PRED)[0], 25, "(90 + 0 + 10 + 2) >> 2 lies on the main diagonal");
        assert_eq!(rows(B_RD_PRED)[12], 110, "(120 + 220 + 100 + 2) >> 2 at the bottom left");
        assert_eq!(rows(B_RD_PRED)[3], 30, "(20 + 60 + 40 + 2) >> 2 at the top right");
        assert_eq!(rows(B_VR_PRED)[..4], [5, 15, 25, 35], "the averages of pairs along the row above");
        assert_eq!(rows(B_VL_PRED)[15], 70, "(60 + 140 + 80 + 2) >> 2");
        assert_eq!(rows(B_HD_PRED)[12], 115, "(120 + 110 + 1) >> 1");
        assert_eq!(
            rows(B_HU_PRED),
            [95, 100, 105, 110, 105, 110, 115, 118, 115, 118, 120, 120, 120, 120, 120, 120],
            "up the left column, the bottom pixel repeated where nothing lies on the diagonal"
        );
    }

    #[test]
    fn edge_values() {
        let row = [ABOVE_EDGE; 8];
        let column = [LEFT_EDGE; 4];
        assert_eq!(
            predict_subblock(B_DC_PRED, &row, &column, ABOVE_EDGE),
            [128; 16],
            "(4 * 127 + 4 * 129 + 4) >> 3 at the top left of the frame"
        );
        assert_eq!(
            predict_subblock(B_TM_PRED, &row, &column, ABOVE_EDGE),
            [129; 16],
            "129 + 127 - 127: the frame's top left takes the left column"
        );
    }
}
