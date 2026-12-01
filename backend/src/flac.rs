//! Small, strict parser for the native FLAC STREAMINFO header.

use crate::{AudioFormat, BackendError, Result};

/// Read the format and total decoded frame count from a native FLAC stream.
///
/// `bytes` must begin with the FLAC marker and a 34-byte STREAMINFO metadata
/// block. Frames are per channel, as defined by the FLAC STREAMINFO field.
pub fn stream_info(bytes: &[u8]) -> Result<(AudioFormat, u64)> {
    if bytes.len() < 42
        || &bytes[..4] != b"fLaC"
        || bytes[4] & 0x7f != 0
        || bytes[5..8] != [0, 0, 34]
    {
        return Err(BackendError::Unavailable(
            "response did not contain a FLAC STREAMINFO header".into(),
        ));
    }

    let min_block = u16::from_be_bytes([bytes[8], bytes[9]]);
    let max_block = u16::from_be_bytes([bytes[10], bytes[11]]);
    if min_block < 16 || max_block < min_block {
        return Err(BackendError::Unavailable(
            "FLAC STREAMINFO contains invalid block sizes".into(),
        ));
    }

    let packed = u64::from_be_bytes(bytes[18..26].try_into().expect("fixed STREAMINFO field"));
    let sample_rate_hz = ((packed >> 44) & 0x000f_ffff) as u32;
    let channels = ((packed >> 41) & 0x7) as u16 + 1;
    let bit_depth = ((packed >> 36) & 0x1f) as u8 + 1;
    let total_frames = packed & 0x0000_000f_ffff_ffff;
    if sample_rate_hz == 0 || !(1..=8).contains(&channels) || !(4..=32).contains(&bit_depth) {
        return Err(BackendError::Unavailable(
            "FLAC STREAMINFO contains invalid audio parameters".into(),
        ));
    }

    Ok((
        AudioFormat {
            codec: "flac".into(),
            sample_rate_hz: Some(sample_rate_hz),
            bit_depth: Some(bit_depth),
            channels: Some(channels),
            bitrate_kbps: None,
        },
        total_frames,
    ))
}
