//! CLI handler for `fatfish ingest --feeder note --image <FILE|->` (implemented in Wave 7D).

use fatfish::engine::{Engine, Error};

use crate::{Cli, Fail};

pub(crate) fn ingest_image(_cli: &Cli, _engine: &mut Engine) -> Result<u8, Fail> {
    Err(Fail::Engine(Error::of("ocr_unavailable")))
}
