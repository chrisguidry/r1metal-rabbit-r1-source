use crate::crew::Crew;
use crate::storage::Data;
use crate::sync::Board;
use crate::sys::lock;
use crate::{log, sys};
use flate2::read::ZlibDecoder;
use r1_funcore::base::crew::Part;
use r1_funcore::base::pixel::PixelFormat;
use r1_funcore::codec::jpeg::{self, Jpeg};
use r1_funcore::domain::pictures::{Kind, area, decoded_size, kind_of};
use r1_funcore::gfx::palette::Roles;
use r1_funcore::gfx::png::Png;
use r1_funcore::gfx::{Picture, bands, share};
use r1_funcore::hw::PARTS;
use r1_funcore::storage::paths::split_file;
use std::io::{self, Read};
use std::sync::Mutex;

fn run_parts<'a>(crew: Option<&Crew>, parts: impl Iterator<Item = Part<'a>>) {
    match crew {
        Some(crew) => crew.work(parts),
        None => parts.for_each(|part| part()),
    }
}

/// A decoded photo.
pub struct Still {
    /// The upright picture.
    pub picture: Picture,
    /// The size the file's picture stands at.
    pub size: (usize, usize),
}

/// Decodes a baseline JPEG, standing as its EXIF orientation says, to the size `to_size` makes of the size it stands at, in `format`, on the crew's threads or the caller's alone.
pub fn decode(
    bytes: &[u8],
    to_size: impl FnOnce((usize, usize)) -> (usize, usize),
    format: PixelFormat,
    crew: Option<&Crew>,
    planes: &mut [Vec<u8>; 3],
) -> Result<Still, jpeg::Error> {
    let jpeg = Jpeg::read(bytes)?;
    let (size, orientation) = (jpeg.upright_size(), jpeg.orientation());
    let (width, height) = jpeg::shown_size(to_size(size), orientation);
    let plan = jpeg.plan(width, height);
    let (parts, _) = plan.parts();
    let starts = jpeg.part_starts(&plan)?;
    let failure: Mutex<Option<jpeg::Error>> = Mutex::new(None);
    {
        let mut jobs = plan.pieces(planes);
        let (jpeg, plan, starts, failure) = (&jpeg, &plan, &starts, &failure);
        let groups = jobs.chunks_mut(share(parts, PARTS)).map(|group| {
            Box::new(move || {
                for (part, [luma, blue, red]) in group {
                    if let Err(e) = jpeg.decode(plan, *part, starts[*part], [&mut **luma, &mut **blue, &mut **red]) {
                        *lock(failure) = Some(e);
                        return;
                    }
                }
            }) as Part<'_>
        });
        run_parts(crew, groups);
    }
    if let Some(e) = failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(e);
    }
    let mut words = vec![0u32; width * height];
    let columns = jpeg.columns(&plan);
    let (jpeg, plan, planes) = (&jpeg, (&plan, &columns), [&planes[0][..], &planes[1][..], &planes[2][..]]);
    let painters = bands(&mut words, width, PARTS)
        .map(|(lines, band)| Box::new(move || jpeg.paint(plan, planes, format, lines, band)) as Part<'_>);
    run_parts(crew, painters);
    let (words, width) = jpeg::oriented(words, width, orientation);
    Ok(Still { picture: Picture { words, width }, size })
}

/// Inflates a PNG's image data into its rows, for `Png::picture`.
pub fn inflate(png: &Png) -> io::Result<Vec<u8>> {
    let mut rows = Vec::with_capacity(png.inflated_bytes());
    ZlibDecoder::new(png.data.as_slice()).take(png.read_limit()).read_to_end(&mut rows)?;
    Ok(rows)
}

// The picture a conversation's photo file on `data` is decoded to, standing `wide` pixels across or less; none where the file is missing or none the R1 draws.
fn decode_file(
    data: &Data,
    format: PixelFormat,
    roles: Roles,
    (file, wide): (&str, usize),
) -> io::Result<Option<Picture>> {
    let (directory, name) = split_file(file);
    let Some(bytes) = data.read(directory, name)? else {
        return Ok(None);
    };
    match kind_of(&bytes) {
        Kind::Jpeg => {
            let size = |size| decoded_size(size, wide);
            let still =
                decode(&bytes, size, format, None, &mut Default::default()).map_err(|e| sys::invalid(e.to_string()))?;
            Ok(Some(still.picture))
        }
        Kind::Png(png) => {
            let picture = png.picture(inflate(&png)?, roles.background, area(wide), format);
            picture.map(Some).map_err(|e| sys::invalid(e.to_string()))
        }
        Kind::Other => Ok(None),
    }
}

/// The work of a thread that decodes the photos a conversation shows, one after the other while they are wanted: `take` gives the next off the board, `give` hands its picture back, and `name` begins the log's lines.
pub fn decode_wanted<S>(
    board: &Board<S>,
    data: &Data,
    (format, name): (PixelFormat, &str),
    take: impl Fn(&mut S) -> Option<(String, usize, Roles)>,
    give: impl Fn(&mut S, Vec<(String, Option<Picture>)>, usize),
) -> ! {
    loop {
        let (file, wide, roles) = board.wait(&take);
        let drawn = decode_file(data, format, roles, (&file, wide));
        let drawn = drawn.inspect_err(|e| log!("{name}: a photo's file is not decoded: {e}")).ok().flatten();
        if drawn.is_none() {
            log!("{name}: a photo is not drawn");
        }
        give(&mut board.lock(), vec![(file, drawn)], wide);
        board.raise();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::scratch;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use r1_funcore::gfx::{to_cover, to_fit};
    use std::fs;
    use std::io::Write;

    const FORMAT: PixelFormat = PixelFormat::XRGB8888;
    const BASELINE: &[u8] = include_bytes!("../../../funcore/assets/jpeg/colours_420.jpg");

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        [&(data.len() as u32).to_be_bytes()[..], kind, data, &crc.sum().to_be_bytes()].concat()
    }

    // A PNG of that size, grey with no transparency (RFC 2083).
    fn grey_png(width: u32, height: u32) -> Vec<u8> {
        let header = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 0, 0, 0, 0]].concat();
        let line = [&[0u8][..], &vec![0x80; width as usize]].concat();
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::default());
        (0..height).for_each(|_| packed.write_all(&line).unwrap());
        let data = packed.finish().unwrap();
        let signature = b"\x89PNG\r\n\x1a\n".to_vec();
        [signature, chunk(b"IHDR", &header), chunk(b"IDAT", &data), chunk(b"IEND", &[])].concat()
    }

    #[test]
    fn photo_width_bounded_by_room() {
        let root = scratch("pictures");
        let data = Data::with_root(&root);
        data.put("attachments", "a.jpg", BASELINE).unwrap();
        data.put("attachments", "big.png", &grey_png(10, 4)).unwrap();
        data.put("attachments", "bad.jpg", b"not a picture").unwrap();
        let roles = Roles::default();
        let wide = |file: &str, room: usize| {
            decode_file(&data, FORMAT, roles, (&format!("attachments/{file}"), room))
                .unwrap()
                .map(|Picture { words, width }| (width, words.len() / width))
        };
        assert_eq!(wide("a.jpg", 480), Some((72, 52)), "a JPEG of 72 by 52 keeps its size in a room wider than it is");
        assert_eq!(
            wide("a.jpg", 36),
            Some(to_fit((72, 52), (36, 4096))),
            "and is made to stand as wide as a narrower one"
        );
        assert_eq!(wide("big.png", 480), Some((10, 4)), "a PNG too");
        assert_eq!(wide("big.png", 5), Some(to_fit((10, 4), (5, 4096))));
        assert_eq!(wide("bad.jpg", 480), None, "a file that is no picture keeps its word");
        assert_eq!(wide("gone.jpg", 480), None, "nor one that is not there");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn decoded_to_cover_a_place() {
        let file = &include_bytes!("../../../funcore/assets/jpeg/colours_420.jpg")[..];
        let to_size = |size| to_cover(size, (20, 20));
        let crew = Crew::new("test", PARTS - 1).unwrap();
        let still = decode(file, to_size, PixelFormat::XRGB8888, Some(&crew), &mut Default::default()).unwrap();
        assert_eq!(
            (still.picture.width, still.picture.words.len(), still.size),
            (28, 28 * 20, (72, 52)),
            "72 by 52 pixels made to cover 20 by 20, and the size they have in the file"
        );
    }

    // An APP1 segment of EXIF in big-endian order whose first IFD holds the orientation alone (CIPA DC-008, 4.5.4).
    fn exif_segment(orientation: u8) -> Vec<u8> {
        let tiff = [&b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0"[..], &[orientation, 0, 0]].concat();
        let body = [&b"Exif\0\0"[..], &tiff].concat();
        [&[0xFF, 0xE1][..], &(body.len() as u16 + 2).to_be_bytes(), &body].concat()
    }

    #[test]
    fn decoded_upright() {
        let file = &include_bytes!("../../../funcore/assets/jpeg/colours_420.jpg")[..];
        let lying = [&file[..2], &exif_segment(6), &file[2..]].concat();
        let crew = Crew::new("test", PARTS - 1).unwrap();
        let decode_to = |bytes: &[u8], to_size: fn((usize, usize)) -> (usize, usize)| {
            decode(bytes, to_size, PixelFormat::XRGB8888, Some(&crew), &mut Default::default()).unwrap()
        };
        let (stored, still) = (decode_to(file, |size| size), decode_to(&lying, |size| size));
        assert_eq!(
            (still.picture.width, still.size),
            (52, (52, 72)),
            "a picture stored lying stands on its side, with the size it stands at"
        );
        assert_eq!(
            still.picture.words,
            jpeg::oriented(stored.picture.words, 72, 6).0,
            "turned a quarter clockwise as the tag says"
        );
        let covered = decode_to(&lying, |size| to_cover(size, (20, 20)));
        assert_eq!(
            (covered.picture.width, covered.picture.words.len()),
            (20, 20 * 28),
            "made to cover 20 by 20 as it stands"
        );
    }
}
