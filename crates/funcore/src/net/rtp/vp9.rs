use super::vp8::Picture;
use crate::base::bits::BitReader;
use alloc::vec::Vec;

// RFC 9628, 4.2: the first byte's I, P, L, F, B, E and V bits; TID, U, SID and D; P_DIFF and N.
const PICTURE: u32 = 0x80;
const INTER_PICTURE: u32 = 0x40;
const LAYERS: u32 = 0x20;
const FLEXIBLE: u32 = 0x10;
const BEGIN: u32 = 0x08;
const END: u32 = 0x04;
const STRUCTURE: u32 = 0x02;
const TID_BITS: u32 = 3;
const SID_BITS: u32 = 3;
const DIFF_BITS: u32 = 7;
// 4.2.1: N_S, Y, G and three bits reserved; a layer's width and height, two octets each; N_G; TID, U, R and two bits reserved.
const SPATIAL_COUNT_BITS: u32 = 3;
const RESERVED_SS_BITS: u32 = 3;
const SIZE_BITS: u32 = 32;
const GROUP_COUNT_BITS: u32 = 8;
const GROUP_DIFFS_BITS: u32 = 2;
const RESERVED_GROUP_BITS: u32 = 2;
// libwebrtc's bounds on what it reads (video_rtp_depacketizer_vp9.cc): spatial ids under `kMaxSpatialLayers` (video_codec_constants.h) and three references at most (vp9_globals.h, `kMaxVp9RefPics`).
const MOST_SPATIAL: u8 = 5;
const MOST_REFERENCES: usize = 3;

// What of a VP9 payload descriptor a picture is put together by (RFC 9628, 4.2).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct Descriptor {
    pub(super) picture: Option<Picture>,
    pub(super) is_inter_picture: bool,
    pub(super) layer: Option<Layer>,
    pub(super) is_flexible: bool,
    pub(super) is_begin: bool,
    pub(super) is_end: bool,
    // P_DIFF of each picture referred to, in flexible mode.
    pub(super) diffs: Vec<u8>,
}

// A layer frame's spatial id and whether it leans on the layer below.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Layer {
    pub(super) spatial: u8,
    pub(super) is_inter_layer: bool,
}

impl Descriptor {
    // The descriptor at a payload's start and the VP9 data after it, what no picture is put together by read past; none where it is cut short, references come without a picture id or past three, a spatial id lies past libwebrtc's, or no data follows (video_rtp_depacketizer_vp9.cc).
    pub(super) fn read(payload: &[u8]) -> Option<(Descriptor, &[u8])> {
        let mut reader = BitReader::new(payload);
        let first = reader.take(u8::BITS)?;
        let mut descriptor = Descriptor {
            is_inter_picture: first & INTER_PICTURE != 0,
            is_flexible: first & FLEXIBLE != 0,
            is_begin: first & BEGIN != 0,
            is_end: first & END != 0,
            ..Descriptor::default()
        };
        if first & PICTURE != 0 {
            let is_long = reader.flag()?;
            let id = reader.take(Picture { id: 0, is_long }.bits())? as u16;
            descriptor.picture = Some(Picture { id, is_long });
        }
        if first & LAYERS != 0 {
            reader.skip(TID_BITS as usize)?;
            reader.flag()?;
            let spatial = reader.take(SID_BITS)? as u8;
            let is_inter_layer = reader.flag()?;
            if !descriptor.is_flexible {
                reader.skip(u8::BITS as usize)?;
            }
            if spatial >= MOST_SPATIAL {
                return None;
            }
            descriptor.layer = Some(Layer { spatial, is_inter_layer });
        }
        if descriptor.is_inter_picture && descriptor.is_flexible {
            descriptor.picture?;
            loop {
                if descriptor.diffs.len() == MOST_REFERENCES {
                    return None;
                }
                descriptor.diffs.push(reader.take(DIFF_BITS)? as u8);
                if !reader.flag()? {
                    break;
                }
            }
        }
        if first & STRUCTURE != 0 {
            skip_structure(&mut reader)?;
        }
        let rest = payload.get(payload.len() - reader.remaining() / u8::BITS as usize..)?;
        (!rest.is_empty()).then_some((descriptor, rest))
    }

    // Whether the layer frame stands without inter-picture and inter-layer prediction, as libwebrtc tells a key frame (video_rtp_depacketizer_vp9.cc).
    pub(super) fn is_key(&self) -> bool {
        !self.is_inter_picture && !self.layer.is_some_and(|layer| layer.is_inter_layer)
    }
}

// Reads past the scalability structure (4.2.1); none where it is cut short.
fn skip_structure(reader: &mut BitReader) -> Option<()> {
    let spatial_layers = reader.take(SPATIAL_COUNT_BITS)? as usize + 1;
    let has_sizes = reader.flag()?;
    let has_group = reader.flag()?;
    reader.skip(RESERVED_SS_BITS as usize)?;
    if has_sizes {
        reader.skip(spatial_layers * SIZE_BITS as usize)?;
    }
    let count = if has_group { reader.take(GROUP_COUNT_BITS)? } else { 0 };
    for _ in 0..count {
        reader.skip(TID_BITS as usize)?;
        reader.flag()?;
        let references = reader.take(GROUP_DIFFS_BITS)? as usize;
        reader.skip(RESERVED_GROUP_BITS as usize + references * u8::BITS as usize)?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn read(payload: &[u8]) -> Option<(Descriptor, usize)> {
        Descriptor::read(payload).map(|(descriptor, rest)| (descriptor, payload.len() - rest.len()))
    }

    // libwebrtc's video_rtp_depacketizer_vp9_unittest.cc, case by case.
    #[test]
    fn libwebrtc_depacketizer_cases() {
        let (basic, at) = read(&[0x0C, 0, 0, 0]).unwrap();
        assert_eq!(
            (basic.is_begin, basic.is_end, basic.picture, basic.layer, at),
            (true, true, None, None, 1),
            "ParseBasicHeader"
        );
        let mut packet = [0u8; 10];
        packet[..2].copy_from_slice(&[0x80, 0x7F]);
        assert_eq!(
            read(&packet).map(|(read, at)| (read.picture, at)),
            Some((Some(Picture { id: 0x7F, is_long: false }), 2)),
            "ParseOneBytePictureId"
        );
        packet[..3].copy_from_slice(&[0x80, 0xFF, 0xFF]);
        assert_eq!(
            read(&packet).map(|(read, at)| (read.picture, at)),
            Some((Some(Picture { id: 0x7FFF, is_long: true }), 3)),
            "ParseTwoBytePictureId"
        );
        let mut packet = [0u8; 13];
        packet[..3].copy_from_slice(&[0x20, 2 << 5 | 1 << 4 | 1 << 1 | 1, 17]);
        let layer = Layer { spatial: 1, is_inter_layer: true };
        assert_eq!(
            read(&packet).map(|(read, at)| (read.layer, at)),
            Some((Some(layer), 3)),
            "non-flexible mode: TID, U and TL0PICIDX read past"
        );
        packet[..2].copy_from_slice(&[0x38, 2 << 5 | 1 << 4]);
        let (flexible, at) = read(&packet).unwrap();
        assert_eq!(
            (flexible.layer, flexible.is_flexible, flexible.is_begin, at),
            (Some(Layer::default()), true, true, 2),
            "flexible"
        );
        packet[..6].copy_from_slice(&[0xD8, 0x80, 17, 17 << 1 | 1, 18 << 1 | 1, 127 << 1]);
        let (references, at) = read(&packet).unwrap();
        assert_eq!(
            (references.picture, references.diffs.clone(), at),
            (Some(Picture { id: 17, is_long: true }), vec![17, 18, 127], 6),
            "ParseRefIdx"
        );
        packet[..2].copy_from_slice(&[0x58, 3 << 1]);
        assert_eq!(read(&packet), None, "ParseRefIdxFailsWithNoPictureId");
        packet[..6].copy_from_slice(&[0xD8, 0x7F, 3 << 1 | 1, 3 << 1 | 1, 3 << 1 | 1, 3 << 1]);
        assert_eq!(read(&packet), None, "ParseRefIdxFailsWithTooManyRefPics");
        let mut packet = [0u8; 23];
        packet[..6].copy_from_slice(&[0x0A, 1 << 5 | 1 << 3, 2, 1 << 4, 2 << 5 | 1 << 2, 33]);
        assert_eq!(
            read(&packet).map(|(_, at)| at),
            Some(6),
            "ParseSsData: a structure of two layers and a group of two pictures, the second with one reference, read past"
        );
        let (key, _) = read(&[0x08, 0]).unwrap();
        assert!(key.is_key() && key.is_begin && !key.is_end, "ParseFirstPacketInKeyFrame");
        let (delta, _) = read(&[0x44, 0]).unwrap();
        assert!(!delta.is_key() && !delta.is_begin && delta.is_end, "ParseLastPacketInDeltaFrame");
        let mut packet = [0u8; 20];
        packet[..10].copy_from_slice(&[0x0A, 1 << 5 | 1 << 4, 0x02, 0x80, 0x01, 0x68, 0x05, 0x00, 0x02, 0xD0]);
        assert_eq!(read(&packet).map(|(_, at)| at), Some(10), "ParseResolution: two layers' sizes read past");
        assert_eq!(read(&[]), None, "ParseFailsForNoPayloadLength");
        assert_eq!(read(&[0]), None, "ParseFailsForTooShortBufferToFitPayload");
        assert!(read(&[0x05, 0]).is_some_and(|(read, _)| read.is_end), "ParseNonRefForInterLayerPred: Z passed over");
        let (inter_layer, _) = read(&[0x20, 0x01, 0, 0]).unwrap();
        assert!(!inter_layer.is_key(), "InterLayerPredOnlyFrameMerkedAsDelta");
        assert_eq!(read(&[0x20, 5 << 1, 0, 0]), None, "spatial id 5, past libwebrtc's");
    }

    // Written by hand from RFC 9628, 4.2 and 4.2.1: the first two layer frames of a key picture in flexible mode, three spatial layers of 160x120, 320x240 and 640x480 as L3T3_KEY has them.
    #[test]
    fn key_picture_of_three_layers() {
        let first = [
            0xBA, 0x81, 0x23, 0x00, 0x50, 0x00, 0xA0, 0x00, 0x78, 0x01, 0x40, 0x00, 0xF0, 0x02, 0x80, 0x01, 0xE0, 0x9D,
        ];
        let (base, at) = read(&first).unwrap();
        assert_eq!(base.picture, Some(Picture { id: 0x0123, is_long: true }));
        assert_eq!(base.layer, Some(Layer { spatial: 0, is_inter_layer: false }));
        assert!(base.is_key() && base.is_begin && !base.is_end && base.is_flexible);
        assert_eq!(at, 17, "the scalability structure with each layer's size and no picture group read past");
        let (upper, at) = read(&[0xBC, 0x81, 0x23, 0x03, 0x9D]).unwrap();
        assert_eq!(
            (upper.layer.map(|layer| (layer.spatial, layer.is_inter_layer)), upper.is_key(), upper.is_end, at),
            (Some((1, true)), false, true, 4),
            "the second layer frame of the key picture leans on the first"
        );
    }
}
