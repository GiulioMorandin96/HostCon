//! The preview of a remote desktop shown on its card: a small picture, and the file it is
//! kept in (`<host id>.bmp`, 24-bit BMP: no image library needed to write or read it).
//! Pure: it does not take the picture (`session::rdp_embedded` does), it does not touch the
//! disk (`store` does) and it does not draw (`ui` does).

use thiserror::Error;

/// Largest size of a preview, in pixels: wide enough for a card at 125–150% scale.
pub const MAX_WIDTH: u32 = 320;
pub const MAX_HEIGHT: u32 = 200;

/// A picture in RGBA, rows from the top, 4 bytes per pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PreviewError {
    #[error("not a preview file")]
    NotBmp,
    #[error("preview size {0}×{1} not allowed")]
    BadSize(u32, u32),
    #[error("preview file too short")]
    Truncated,
}

const HEADER: usize = 14 + 40;

impl Thumbnail {
    /// A picture of `width`×`height` from BGRA bytes, as Windows gives them (rows from the
    /// top). `None` when the bytes do not match the size, or the picture is all one colour:
    /// a black or blank window is no preview.
    pub fn from_bgra(width: u32, height: u32, bgra: &[u8]) -> Option<Self> {
        if !allowed(width, height) || bgra.len() != (width * height * 4) as usize {
            return None;
        }
        let first = &bgra[..3];
        if bgra.as_chunks::<4>().0.iter().all(|p| &p[..3] == first) {
            return None;
        }
        let rgba = bgra
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], 255])
            .collect();
        Some(Self {
            width,
            height,
            rgba,
        })
    }

    /// The file: a 24-bit BMP, rows from the bottom as BMP wants, each padded to 4 bytes.
    pub fn to_bmp(&self) -> Vec<u8> {
        let row = row_size(self.width);
        let data = row * self.height as usize;
        let mut out = Vec::with_capacity(HEADER + data);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&((HEADER + data) as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(HEADER as u32).to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(self.width as i32).to_le_bytes());
        out.extend_from_slice(&(self.height as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // no compression
        out.extend_from_slice(&(data as u32).to_le_bytes());
        out.extend_from_slice(&2835i32.to_le_bytes()); // 72 dpi
        out.extend_from_slice(&2835i32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let width = self.width as usize;
        for y in (0..self.height as usize).rev() {
            let start = out.len();
            for p in self.rgba[y * width * 4..(y + 1) * width * 4]
                .as_chunks::<4>()
                .0
            {
                out.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            out.resize(start + row, 0);
        }
        out
    }

    /// Reads a file written by `to_bmp`; anything else is refused.
    pub fn from_bmp(bytes: &[u8]) -> Result<Self, PreviewError> {
        if bytes.len() < HEADER || &bytes[..2] != b"BM" {
            return Err(PreviewError::NotBmp);
        }
        let u32_at = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let offset = u32_at(10) as usize;
        let (width, height) = (u32_at(18), u32_at(22));
        if u32_at(14) != 40 || u16_at(28) != 24 || u32_at(30) != 0 {
            return Err(PreviewError::NotBmp);
        }
        // A negative height (rows from the top) reads as a huge number: refused here too.
        if !allowed(width, height) {
            return Err(PreviewError::BadSize(width, height));
        }
        let row = row_size(width);
        let rows = bytes.get(offset..).ok_or(PreviewError::Truncated)?;
        if rows.len() < row * height as usize {
            return Err(PreviewError::Truncated);
        }
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in (0..height as usize).rev() {
            let line = &rows[y * row..y * row + width as usize * 3];
            for p in line.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

/// The size of a preview of a `width`×`height` desktop: as large as allowed, same shape.
pub fn fit(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let scale = (MAX_WIDTH as f64 / width as f64)
        .min(MAX_HEIGHT as f64 / height as f64)
        .min(1.0);
    let side = |v: u32| ((v as f64 * scale).round() as u32).max(1);
    (side(width), side(height))
}

/// Name of the file that keeps the preview of a host.
pub fn file_name(host: crate::model::Id) -> String {
    format!("{host}.bmp")
}

fn allowed(width: u32, height: u32) -> bool {
    (1..=MAX_WIDTH).contains(&width) && (1..=MAX_HEIGHT).contains(&height)
}

fn row_size(width: u32) -> usize {
    (width as usize * 3).div_ceil(4) * 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(width: u32, height: u32) -> Thumbnail {
        let bgra: Vec<u8> = (0..width * height)
            .flat_map(|i| [i as u8, (i * 3) as u8, (i * 7) as u8, 0])
            .collect();
        Thumbnail::from_bgra(width, height, &bgra).unwrap()
    }

    #[test]
    fn colours_come_from_bgra() {
        let thumb = Thumbnail::from_bgra(2, 1, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
        assert_eq!(thumb.rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn a_blank_window_is_no_preview() {
        assert!(Thumbnail::from_bgra(2, 2, &[0; 16]).is_none());
        assert!(
            Thumbnail::from_bgra(3, 2, &[9; 16]).is_none(),
            "wrong length"
        );
        assert!(Thumbnail::from_bgra(MAX_WIDTH + 1, 1, &[1; 4 * 321]).is_none());
    }

    #[test]
    fn the_file_gives_back_the_same_picture() {
        // Odd widths need padding at the end of each row.
        for (w, h) in [(2, 1), (3, 2), (5, 7), (MAX_WIDTH, MAX_HEIGHT)] {
            let thumb = sample(w, h);
            let bytes = thumb.to_bmp();
            assert_eq!(bytes.len(), HEADER + row_size(w) * h as usize);
            assert_eq!(Thumbnail::from_bmp(&bytes).unwrap(), thumb);
        }
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(Thumbnail::from_bmp(b"PNG"), Err(PreviewError::NotBmp));
        let mut bytes = sample(4, 4).to_bmp();
        bytes.truncate(bytes.len() - 1);
        assert_eq!(Thumbnail::from_bmp(&bytes), Err(PreviewError::Truncated));
        let mut huge = sample(4, 4).to_bmp();
        huge[18..22].copy_from_slice(&5000u32.to_le_bytes());
        assert_eq!(
            Thumbnail::from_bmp(&huge),
            Err(PreviewError::BadSize(5000, 4))
        );
        let mut top_down = sample(4, 4).to_bmp();
        top_down[22..26].copy_from_slice(&(-4i32).to_le_bytes());
        assert!(matches!(
            Thumbnail::from_bmp(&top_down),
            Err(PreviewError::BadSize(..))
        ));
    }

    #[test]
    fn the_preview_keeps_the_shape_of_the_desktop() {
        assert_eq!(fit(1920, 1080), (320, 180));
        assert_eq!(fit(1280, 1024), (250, 200));
        assert_eq!(fit(200, 100), (200, 100));
        assert_eq!(fit(0, 10), (0, 0));
    }
}
