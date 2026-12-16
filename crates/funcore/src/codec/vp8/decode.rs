use super::filter::{self, Strength};
use super::frame::{self, CHROMA_BLOCK, MACROBLOCK};
use super::header::{self, COPY_LAST, COPY_OTHER, Header, KEY_BYTES, MOST_PARTITIONS, State, TAG_BYTES};
use super::modes::{Grid, INTRA_FRAME};
use super::reconstruct::{self, Lines};

use super::tokens::{self, CONTEXTS, Residue};
use crate::codec::Flaw;
use crate::codec::boolean::BoolDecoder;
use crate::codec::picture::{self, Frame, Geometry, Picture};
use alloc::vec::Vec;

// The frame being decoded and the last, golden and altref frames it may be predicted from (RFC 6386, 5).
const FRAMES: usize = 4;

// A decoder of a VP8 stream (RFC 6386): it keeps the reference frames from one frame to the next.
#[derive(Default)]
pub(crate) struct Decoder {
    frames: [Frame; FRAMES],
    last: usize,
    golden: usize,
    altref: usize,
    shown: usize,
    has_reference: bool,
    width: usize,
    height: usize,
    columns: usize,
    rows: usize,
    geometries: [Geometry; 3],
    state: State,
    grid: Grid,
    contexts: Vec<[u8; CONTEXTS]>,
    strengths: Vec<Strength>,
    lines: Lines,
    residue: Residue,
}

impl Decoder {
    // Decodes one frame: the picture to show, or none for a frame not shown. After an error it waits for a key frame.
    pub(crate) fn decode(&mut self, frame: &[u8]) -> Result<Option<Picture<'_>>, Flaw> {
        match self.decode_frame(frame) {
            Ok(is_shown) => Ok(is_shown.then(|| self.picture())),
            Err(flaw) => {
                self.has_reference = false;
                Err(flaw)
            }
        }
    }

    // Whether the decoder holds no reference frame, before its first key frame or after a frame it could not decode.
    #[cfg(test)]
    pub(super) fn needs_key_frame(&self) -> bool {
        !self.has_reference
    }

    fn picture(&self) -> Picture<'_> {
        self.frames[self.shown].picture(&self.geometries, (self.width, self.height))
    }

    // Sets the buffers to a key frame's size, allocating them only where its macroblocks differ in number.
    fn resize(&mut self, (width, height): (usize, usize)) -> Result<(), Flaw> {
        picture::check_size(width, height)?;
        let ((columns, rows), geometries) = frame::layout(width, height);
        (self.width, self.height) = (width, height);
        if (columns, rows) == (self.columns, self.rows) && !self.frames[0].planes[0].is_empty() {
            return Ok(());
        }
        (self.columns, self.rows, self.geometries) = (columns, rows, geometries);
        for frame in &mut self.frames {
            frame.allocate(&self.geometries);
        }
        self.grid.resize(columns, rows);
        self.contexts.clear();
        self.contexts.resize(columns, [0; CONTEXTS]);
        self.strengths.clear();
        self.strengths.resize(columns * rows, Strength::default());
        Ok(())
    }

    fn decode_frame(&mut self, frame: &[u8]) -> Result<bool, Flaw> {
        let tag = header::read_tag(frame)?;
        let start = if tag.is_key {
            self.resize(header::read_size(frame)?)?;
            KEY_BYTES
        } else if self.has_reference {
            TAG_BYTES
        } else {
            return Err(Flaw::Missing("key frame"));
        };
        let rest = frame.get(start..).ok_or(Flaw::Short)?;
        let (first, after) = rest.split_at_checked(tag.first_size).ok_or(Flaw::Short)?;
        let mut decoder = BoolDecoder::new(first);
        let header = header::read(&mut decoder, tag, &mut self.state)?;
        let partitions = header::split_partitions(after, header.partitions)?;
        let references = [self.last, self.golden, self.altref];
        let index = (0..FRAMES).find(|index| !references.contains(index)).unwrap_or(0);
        let mut current = core::mem::take(&mut self.frames[index]);
        let result = self.reconstruct(&header, &mut decoder, partitions, &mut current);
        self.frames[index] = current;
        result?;
        if let Some(saved) = self.state.saved.take() {
            self.state.probabilities = saved;
        }
        self.update_references(&header, index);
        self.shown = index;
        self.has_reference = true;
        Ok(tag.is_shown)
    }

    // The buffer copies, then the refreshes (RFC 6386, 9.7 and 9.8, in the reference's order: altref's copy first).
    fn update_references(&mut self, header: &Header, current: usize) {
        match header.copy_to_altref {
            COPY_LAST => self.altref = self.last,
            COPY_OTHER => self.altref = self.golden,
            _ => {}
        }
        match header.copy_to_golden {
            COPY_LAST => self.golden = self.last,
            COPY_OTHER => self.golden = self.altref,
            _ => {}
        }
        if header.refresh_golden {
            self.golden = current;
        }
        if header.refresh_altref {
            self.altref = current;
        }
        if header.refresh_last {
            self.last = current;
        }
    }

    // Decodes the macroblocks row by row into `current`, and filters each row once the row under it is decoded.
    fn reconstruct(
        &mut self,
        header: &Header,
        first: &mut BoolDecoder<'_>,
        partitions: [&[u8]; MOST_PARTITIONS],
        current: &mut Frame,
    ) -> Result<(), Flaw> {
        let Decoder {
            frames,
            last,
            golden,
            altref,
            columns,
            rows,
            geometries,
            state,
            grid,
            contexts,
            strengths,
            lines,
            residue,
            ..
        } = self;
        let (columns, rows, geometries) = (*columns, *rows, &*geometries);
        // By reference frame, of which the first, the current frame, is never read.
        let references = [&frames[*last], &frames[*last], &frames[*golden], &frames[*altref]];
        let factors = tokens::dequantization(header, state);
        let mut tokens = partitions.map(BoolDecoder::new);
        contexts.fill([0; CONTEXTS]);
        lines.reset(geometries);
        for row in 0..rows {
            let partition = &mut tokens[row % header.partitions];
            let mut left = [0u8; CONTEXTS];
            for (column, above) in contexts.iter_mut().enumerate() {
                grid.read(first, header, state, (row, column));
                let mb = grid.get(row, column);
                let has_y2 = mb.has_y2();
                let is_coded = if mb.skip {
                    tokens::skip(has_y2, (&mut left, above));
                    false
                } else {
                    let factors = &factors[usize::from(mb.segment)];
                    tokens::read_macroblock(
                        partition,
                        &state.probabilities.coeff,
                        has_y2,
                        factors,
                        (&mut left, above),
                        residue,
                    )
                };
                strengths[row * columns + column] = Strength::of(header, state, mb, is_coded);
                let (luma, chroma) = (geometries[0], geometries[1]);
                let [y, u, v] = &mut current.planes;
                let at = luma.at(column * MACROBLOCK, row * MACROBLOCK);
                let chroma_at = chroma.at(column * CHROMA_BLOCK, row * CHROMA_BLOCK);
                if mb.reference == INTRA_FRAME {
                    let targets = ((&mut y[..], at, luma.stride), ([&mut u[..], &mut v[..]], chroma_at, chroma.stride));
                    reconstruct::intra(mb, residue, targets, lines.above(column), (column > 0, row > 0));
                } else {
                    let reference = references[usize::from(mb.reference)];
                    let source = (&reference.planes[0][..], luma);
                    reconstruct::predict_luma(mb, source, (row, column), header.filter, (&mut y[..], at, luma.stride));
                    let targets = ((&mut y[..], at, luma.stride), ([&mut u[..], &mut v[..]], chroma_at, chroma.stride));
                    let options = (header.filter, header.is_full_pixel);
                    reconstruct::inter(mb, residue, targets, (reference, geometries), (row, column), options);
                }
                residue.clear();
            }
            if first.is_past_end() || partition.is_past_end() {
                return Err(Flaw::Short);
            }
            lines.keep(current, geometries, row);
            if row > 0 && header.level > 0 {
                filter::row(current, geometries, row - 1, &strengths[(row - 1) * columns..row * columns], header.kind);
            }
        }
        if header.level > 0 && rows > 0 {
            filter::row(current, geometries, rows - 1, &strengths[(rows - 1) * columns..rows * columns], header.kind);
        }
        current.extend(geometries);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_after_copies() {
        let mut decoder = Decoder { last: 0, golden: 1, altref: 2, ..Decoder::default() };
        let header = |copy_to_golden, copy_to_altref, refresh_last| Header {
            copy_to_golden,
            copy_to_altref,
            refresh_last,
            ..Header::default()
        };
        decoder.update_references(&header(COPY_OTHER, COPY_OTHER, false), 3);
        assert_eq!(
            (decoder.last, decoder.golden, decoder.altref),
            (0, 1, 1),
            "altref takes golden first, and golden then takes the altref it became"
        );
        decoder.update_references(&header(COPY_LAST, 0, true), 3);
        assert_eq!(
            (decoder.last, decoder.golden, decoder.altref),
            (3, 0, 1),
            "golden takes the last frame before it is replaced"
        );
    }
}
