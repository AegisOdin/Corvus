//! Plays sound files.

use std::{
    collections::BTreeMap,
    io::Cursor,
    panic::{self, AssertUnwindSafe},
    path::Path,
};

use engine_core::AssetError;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Source, buffer::SamplesBuffer};

use crate::files;

pub(crate) struct Speakers {
    /// Nothing on a machine that has none.
    sink: Option<MixerDeviceSink>,
    /// What was played before, because long music takes a moment to decode.
    sounds: BTreeMap<String, SamplesBuffer>,
}

impl Speakers {
    pub fn new() -> Self {
        let sink = DeviceSinkBuilder::open_default_sink().ok();
        Self {
            sink: sink.map(|mut sink| {
                // It would write a warning to the terminal when the window closes.
                sink.log_on_drop(false);
                sink
            }),
            sounds: BTreeMap::new(),
        }
    }

    pub fn play(&mut self, path: &str) -> Result<(), AssetError> {
        let Some(sink) = &self.sink else {
            return Ok(());
        };
        if !self.sounds.contains_key(path) {
            let sound = files::read(Path::new(path)).and_then(decode);
            let sound = sound.map_err(|reason| AssetError {
                path: path.to_owned(),
                reason,
            })?;
            self.sounds.insert(path.to_owned(), sound);
        }
        if let Some(sound) = self.sounds.get(path) {
            sink.mixer().add(sound.clone());
        }
        Ok(())
    }
}

/// Decodes the whole sound. symphonia panics on some damaged files, and halfway through one that would
/// end the thread that plays, and with it every sound of the game.
fn decode(content: Vec<u8>) -> Result<SamplesBuffer, String> {
    let decode = || {
        let sound = Decoder::new(Cursor::new(content)).map_err(|error| error.to_string())?;
        let (channels, rate) = (sound.channels(), sound.sample_rate());
        let samples: Vec<_> = sound.collect();
        Ok(SamplesBuffer::new(channels, rate, samples))
    };
    panic::catch_unwind(AssertUnwindSafe(decode))
        .unwrap_or_else(|_| Err("the file is damaged".to_owned()))
        .map_err(|reason| format!("cannot be played: {reason}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono WAV. `format` is everything in its `fmt` chunk after the sample rate.
    fn wav(codec: u16, rate: u32, format: &[u8], data: &[u8]) -> Vec<u8> {
        let chunk = |name: &[u8], content: &[u8]| {
            let size = u32::try_from(content.len()).unwrap().to_le_bytes();
            [name, &size, content].concat()
        };
        let start = [codec.to_le_bytes(), 1_u16.to_le_bytes()].concat();
        let format = [&start, &rate.to_le_bytes()[..], format].concat();
        let chunks = [chunk(b"fmt ", &format), chunk(b"data", data)].concat();
        chunk(b"RIFF", &[b"WAVE", &chunks[..]].concat())
    }

    fn pcm(rate: u32) -> Vec<u8> {
        let format = [&(rate * 2).to_le_bytes()[..], &[2, 0, 16, 0]].concat();
        wav(1, rate, &format, &[0, 64].repeat(100))
    }

    #[test]
    fn a_sound_is_decoded_to_its_end() {
        let sound = decode(pcm(8000)).unwrap();
        assert_eq!(
            (sound.channels().get(), sound.sample_rate().get()),
            (1, 8000)
        );
        assert_eq!(sound.collect::<Vec<_>>(), [0.5; 100]);
    }

    #[test]
    fn compressed_wav_files_play_too() {
        // One block of IMA ADPCM: a header with the first sample, and 4 bits for each of the other 64.
        let format = [&4431_u32.to_le_bytes()[..], &[36, 0, 4, 0, 2, 0, 65, 0]].concat();
        let sound = decode(wav(17, 8000, &format, &[0; 36])).unwrap();
        assert!(sound.count() >= 64);
    }

    #[test]
    fn a_sound_that_the_decoder_cannot_survive_is_an_error() {
        let error = decode(pcm(0)).unwrap_err();
        assert_eq!(error, "cannot be played: the file is damaged");
    }
}
