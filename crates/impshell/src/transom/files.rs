use crate::log;
use crate::storage::Data;
use r1_funcore::domain::transom::DIRECTORY;
use r1_funcore::domain::transom::state::{FATAL, FILES, FORGOTTEN};
use std::io;

/// The files' texts, once the partition is there; none where those that hold the sign-in or what the owner answered are not to be read. The others are begun anew.
pub(super) fn read(data: &Data) -> Option<[Option<String>; FILES.len()]> {
    if !data.wait_decided() {
        return None;
    }
    let mut texts = [const { None }; FILES.len()];
    for (text, name) in texts.iter_mut().zip(FILES) {
        match data.text(DIRECTORY, name) {
            Ok(read) => *text = read,
            Err(e) => {
                log!("transom: the file {name}: {e}");
                if FATAL.contains(&name) {
                    return None;
                }
            }
        }
    }
    Some(texts)
}

/// Writes the files, each by its place in `FILES`; gives those that are not written.
pub(super) fn write(data: &Data, texts: &[(usize, String)]) -> Vec<usize> {
    let mut unsaved = Vec::new();
    for (place, text) in texts {
        if let Err(e) = data.put(DIRECTORY, FILES[*place], text.as_bytes()) {
            log!("transom: the file {} is not written: {e}", FILES[*place]);
            unsaved.push(*place);
        }
    }
    unsaved
}

/// Takes the sign-in's files away, the session first, so that no start finds it without the others; false where one stays.
pub(super) fn forget(data: &Data) -> bool {
    let removed: io::Result<()> = FORGOTTEN.iter().try_for_each(|name| data.remove(DIRECTORY, name));
    if let Err(e) = &removed {
        log!("transom: the sign-in's files are not taken away: {e}");
    }
    // The token stays readable on the medium in the blocks of the file that is gone until they are handed back.
    if let Err(e) = data.trim() {
        log!("transom: the free blocks are not handed back to the medium: {e}");
    }
    removed.is_ok()
}
