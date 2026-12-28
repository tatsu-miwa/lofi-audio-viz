use anyhow::{Result, bail};

use crate::audio::SharedFeatures;

pub struct SckCapture;

impl SckCapture {
    pub fn start() -> Result<Self> {
        bail!("ScreenCaptureKit capture will be enabled in M3");
    }

    pub fn features(&self) -> &SharedFeatures {
        unimplemented!()
    }
}
