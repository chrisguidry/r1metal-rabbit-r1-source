use crate::codec::picture::Geometry;

// A macroblock's side in luma pixels and in chroma pixels, and a subblock's (RFC 6386, 2).
pub(crate) const MACROBLOCK: usize = 16;
pub(super) const CHROMA_BLOCK: usize = 8;
pub(crate) const SUBBLOCK: usize = 4;

// A macroblock's side in a plane: luma's, then chroma's.
pub(super) const fn side(plane: usize) -> usize {
    if plane == 0 { MACROBLOCK } else { CHROMA_BLOCK }
}

// The luma subblocks of a macroblock across it and in all, and those of its U or V block.
pub(super) const SUBBLOCKS_ACROSS: usize = MACROBLOCK / SUBBLOCK;
pub(super) const SUBBLOCKS: usize = SUBBLOCKS_ACROSS * SUBBLOCKS_ACROSS;
pub(super) const CHROMA_ACROSS: usize = CHROMA_BLOCK / SUBBLOCK;
pub(super) const CHROMA_SUBBLOCKS: usize = CHROMA_ACROSS * CHROMA_ACROSS;
// A quarter of a macroblock, the part of SPLITMV the encoder searches, and the quarters of a macroblock.
pub(crate) const QUARTER: usize = MACROBLOCK / 2;
pub(super) const QUARTERS: usize = (MACROBLOCK / QUARTER) * (MACROBLOCK / QUARTER);
// A luma border: the macroblock a clamped vector reaches past an edge, and one more for the taps (RFC 6386, 16.3, 18.3).
const BORDER: usize = 2 * MACROBLOCK;

// The macroblocks across and down of a picture, and the geometries of its frame's planes: whole macroblocks inside the borders.
pub(super) const fn layout(width: usize, height: usize) -> ((usize, usize), [Geometry; 3]) {
    let (columns, rows) = (width.div_ceil(MACROBLOCK), height.div_ceil(MACROBLOCK));
    let luma = Geometry::new(columns * MACROBLOCK, rows * MACROBLOCK, BORDER);
    let chroma = Geometry::new(columns * CHROMA_BLOCK, rows * CHROMA_BLOCK, BORDER / 2);
    ((columns, rows), [luma, chroma, chroma])
}

// Where subblock `block` of a block `across` subblocks wide stands in it, across and down, in pixels.
pub(super) const fn subblock_at(block: usize, across: usize) -> (usize, usize) {
    (block % across * SUBBLOCK, block / across * SUBBLOCK)
}
