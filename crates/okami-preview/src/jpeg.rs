//! Frames as JPEGs, quickly: encoded on every core.
//!
//! One thread encodes a 4K frame in ~40 ms at best, and encoding is the
//! slowest step from the GPU to VS Code, so it sets the frame rate. Here a
//! frame is cut into strips of whole rows of blocks, encoded in parallel
//! and joined into **one ordinary JPEG**, which any decoder reads. The
//! format allows it: its *restart interval* says how many blocks there are
//! between restart markers, where a decoder starts afresh (nothing carried
//! over from the blocks before). So the header is the first strip's, with
//! the whole frame's height, and then comes each strip's data, a restart
//! marker between one and the next.

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use rayon::prelude::*;

/// A block's side, in pixels (no chroma subsampling: sharp coloured lines,
/// as the gizmo's).
const BLOCK: usize = 8;
/// At most this many strips: more gain little.
const STRIPS: usize = 16;

/// `pixels` (RGBA8, rows top-down; alpha ignored) as a JPEG.
pub fn encode(pixels: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(format!("{width} × {height} is too large for a JPEG"));
    };
    let row = usize::from(w) * 4;
    if pixels.is_empty() || pixels.len() != row * usize::from(h) {
        return Err(format!("{} bytes aren't {width} × {height} pixels", pixels.len()));
    }
    let rows = usize::from(h).div_ceil(STRIPS).next_multiple_of(BLOCK);
    let interval = usize::from(w).div_ceil(BLOCK) * (rows / BLOCK);
    // Too wide and tall for the header's 16 bits: one strip, no restarts.
    let (rows, interval) = match u16::try_from(interval) {
        Ok(interval) => (rows, interval),
        Err(_) => (usize::from(h), 0),
    };
    let strips = pixels
        .par_chunks(rows * row)
        .map(|strip| {
            let mut bytes = Vec::new();
            let mut encoder = Encoder::new(&mut bytes, quality);
            encoder.set_sampling_factor(SamplingFactor::F_1_1);
            encoder.set_restart_interval(interval);
            encoder.encode(strip, w, (strip.len() / row) as u16, ColorType::Rgba).map_err(|err| err.to_string())?;
            Ok(bytes)
        })
        .collect::<Result<Vec<_>, String>>()?;
    join(&strips, h).ok_or_else(|| "the encoder wrote a JPEG without its headers".to_owned())
}

/// The strips' JPEGs as one, `height` tall. `None` if one isn't a JPEG as
/// the encoder writes them.
fn join(strips: &[Vec<u8>], height: u16) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(strips.iter().map(Vec::len).sum());
    for (i, strip) in strips.iter().enumerate() {
        let Headers { height_at, data_at } = headers(strip)?;
        let end = strip.len().checked_sub(2).filter(|&end| strip[end..] == [0xFF, 0xD9])?;
        if i == 0 {
            out.extend_from_slice(&strip[..data_at]);
            out.get_mut(height_at..height_at + 2)?.copy_from_slice(&height.to_be_bytes());
        } else {
            // Restart markers count 0 to 7, over and over.
            out.extend_from_slice(&[0xFF, 0xD0 + ((i - 1) % 8) as u8]);
        }
        out.extend_from_slice(strip.get(data_at..end)?);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Some(out)
}

/// Where a JPEG's height is, and where its image data starts.
struct Headers {
    height_at: usize,
    data_at: usize,
}

fn headers(jpeg: &[u8]) -> Option<Headers> {
    let mut height_at = None;
    let mut at = 2; // after the start marker
    loop {
        // A segment: 0xFF, its kind, its length (the length's own two bytes in it).
        let &[0xFF, kind, high, low] = jpeg.get(at..at + 4)? else { return None };
        let next = at + 2 + usize::from(u16::from_be_bytes([high, low]));
        match kind {
            // Start of frame: the precision (a byte), then the height.
            0xC0 => height_at = Some(at + 5),
            // Start of scan: the data comes after it.
            0xDA => return Some(Headers { height_at: height_at?, data_at: next }),
            _ => {}
        }
        at = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smooth colours, different everywhere.
    fn picture(width: u32, height: u32) -> Vec<u8> {
        let at = |x: u32, y: u32| [(x * 255 / width) as u8, (y * 255 / height) as u8, ((x + y) * 255 / (width + height)) as u8, 255];
        (0..height).flat_map(|y| (0..width).flat_map(move |x| at(x, y))).collect()
    }

    #[test]
    fn a_frame_in_strips_is_one_jpeg_of_the_picture() {
        // One strip, sizes that aren't whole blocks, all the strips (more
        // than the 8 restart markers), a last strip shorter than the others.
        for (width, height) in [(1, 1), (7, 5), (64, 8), (65, 9), (200, 131), (333, 1000), (1280, 720)] {
            let pixels = picture(width, height);
            let jpeg = encode(&pixels, width, height, 85).unwrap();
            let decoded = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), (width, height));
            let worst = decoded.as_raw().iter().zip(&pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 24, "{width} × {height}: off by {worst}");
        }
    }

    #[test]
    fn what_isnt_a_picture_is_refused() {
        assert!(encode(&[], 0, 0, 85).is_err());
        assert!(encode(&[0; 12], 2, 2, 85).is_err());
        assert!(encode(&[0; 4], 70_000, 1, 85).is_err());
    }
}
