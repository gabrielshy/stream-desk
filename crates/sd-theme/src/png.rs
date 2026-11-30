use std::io::Read;
use std::path::Path;

/// What a file is, as far as the PNG header shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngSize {
    Missing,
    /// Not a PNG whose header can be read.
    NotPng,
    Size(u32, u32),
}

/// Reads the width and height from the PNG header (IHDR) without decoding the image.
pub fn png_size(path: &Path) -> PngSize {
    let Ok(mut file) = std::fs::File::open(path) else { return PngSize::Missing };
    let mut head = [0u8; 24];
    if file.read_exact(&mut head).is_err() || head[..8] != [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] || &head[12..16] != b"IHDR" {
        return PngSize::NotPng;
    }
    let w = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
    let h = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
    PngSize::Size(w, h)
}
