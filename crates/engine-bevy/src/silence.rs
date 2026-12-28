//! Stands in for the speakers on Linux without the feature `alsa`.

use engine_core::AssetError;

pub(crate) struct Speakers;

impl Speakers {
    pub fn new() -> Self {
        Self
    }

    pub fn play(&self, _path: &str) -> Result<(), AssetError> {
        Ok(())
    }
}
