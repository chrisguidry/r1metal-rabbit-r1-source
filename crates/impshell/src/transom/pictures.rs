use super::Shared;
use super::requests::{self, Fetched};
use crate::media::still::{decode, inflate};
use crate::wifi::radio::Online;
use crate::{log, sys};
use r1_funcore::base::pixel::PixelFormat;
use r1_funcore::domain::pictures::decoded_size;
use r1_funcore::domain::transom::PICTURE_THREAD;
use r1_funcore::domain::transom::pictures::{JPEG_WIDTH, Kind, Outcome, kind_of};
use r1_funcore::gfx::portrait::Portrait;
use std::sync::Arc;

const OPAQUE: u32 = 0xFF00_0000;

/// Has the pictures the inbox lacks fetched, on a thread that ends once all are there; nothing is done while one is at it or none lacks.
pub(super) fn begin(shared: &Arc<Shared>, online: &Online) {
    if !shared.board.lock().begin_pictures() {
        return;
    }
    let (fetcher, way) = (Arc::clone(shared), online.clone());
    if let Err(e) = sys::spawn_background(PICTURE_THREAD, move || fetch(&fetcher, &way)) {
        log!("transom: no thread for the pictures: {e}");
        shared.board.lock().end_pictures();
    }
}

fn fetch(shared: &Shared, online: &Online) {
    let (hold, mut kept) = (online.hold(), requests::Kept::None);
    loop {
        let Some(errand) = shared.board.lock().next_picture() else { break };
        let fetched = hold.as_ref().map(|hold| requests::ask_picture(&errand.request, &mut kept, hold.down()));
        let outcome = match fetched {
            Ok(Ok(Fetched::File(file))) => {
                // The sending thread writes first that the file is about to be read: one the app ends over is not read at every start.
                shared.hand(|state| state.begin_reading(&errand));
                if shared.board.wait(|state| state.can_read(&errand)) {
                    Outcome::Read(draw(&file))
                } else {
                    Outcome::Lost
                }
            }
            Ok(Ok(Fetched::TooLarge)) => Outcome::Read(None),
            Ok(Ok(Fetched::Refused)) => Outcome::Refused,
            Err(_) => Outcome::Lost,
            Ok(Err(e)) => {
                log!("transom: a picture: {e}");
                Outcome::Lost
            }
        };
        if shared.board.lock().take_picture(errand, outcome) {
            shared.board.raise();
        }
    }
    kept.into_iter().for_each(|(_, stream)| stream.close());
    // The sending thread writes what was fetched.
    shared.nudge();
}

/// Draws a picture's file in one ink; none where it is none the R1 draws.
fn draw(file: &[u8]) -> Option<Portrait> {
    let (pixels, width) = match kind_of(file)? {
        Kind::WebP(image) => (image.pixels, image.width),
        Kind::Png(png) => (png.pixels(inflate(&png).ok()?).ok()?, png.width),
        Kind::Jpeg => {
            let size = |size| decoded_size(size, JPEG_WIDTH);
            let picture = decode(file, size, PixelFormat::XRGB8888, None, &mut Default::default()).ok()?.picture;
            (picture.words.iter().map(|word| word | OPAQUE).collect(), picture.width)
        }
    };
    Portrait::from_pixels(&pixels, width)
}
