//! Recognizes sound files.

use std::path::Path;

use engine_core::AssetError;

use crate::files;

pub(crate) fn check(path: &str) -> Result<(), AssetError> {
    recognize(Path::new(path)).map_err(|reason| AssetError {
        path: path.to_owned(),
        reason,
    })
}

fn recognize(path: &Path) -> Result<(), String> {
    files::check_place(path)?;
    // An Ogg file starts with a page of 28 bytes and a packet that names the codec, such as Opus.
    let start = files::read_start(path, 35)?;
    let is_wav = start.starts_with(b"RIFF") && start.get(8..12) == Some(b"WAVE");
    let is_vorbis = start.starts_with(b"OggS") && start.get(28..) == Some(b"\x01vorbis");
    if is_wav || is_vorbis {
        Ok(())
    } else {
        Err("is neither a WAV nor an Ogg Vorbis file".to_owned())
    }
}
