//! Pictures of the viewer: decoding with size limits, animation frames, EXIF orientation, turning and mirroring.
use super::egui::ColorImage;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::{BufReader, Cursor};

/// The longest side a picture may have; a bigger one is refused before it is decoded.
pub const SIDE_MAX: u32 = 16384;
/// The most bytes of decoded pixels a picture (all its frames together) may take.
// ponytail: decoded pixels in memory, 1 GiB; a file beyond that is refused, not read in parts
pub const PIXELS_MAX: u64 = 1 << 30;
/// Animation frames a GIF may have; the rest of a longer one is left out.
const FRAMES_MAX: usize = 1000;
/// Frames shown at most this often, so that a frame of 0 ms does not spin the window.
const DELAY_MIN_MS: u64 = 20;

/// One picture of an animation with the time it stays on screen.
pub struct Frame {
    pub img: ColorImage,
    pub delay_ms: u64,
}

/// The pictures of a file: one frame, or all frames of an animated GIF. None = not a picture or too big.
pub fn decode(b: &[u8]) -> Option<Vec<Frame>> {
    let limits = || {
        let mut l = Limits::default();
        (l.max_image_width, l.max_image_height, l.max_alloc) = (Some(SIDE_MAX), Some(SIDE_MAX), Some(PIXELS_MAX));
        l
    };
    let mut reader = ImageReader::new(Cursor::new(b)).with_guessed_format().ok()?;
    let format = reader.format()?;
    let (w, h) = ImageReader::new(Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) * 4 > PIXELS_MAX {
        return None;
    }
    if format == ImageFormat::Gif {
        return gif_frames(b, w, h);
    }
    reader.limits(limits());
    let mut dec = reader.into_decoder().ok()?;
    let orientation = dec.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(dec).ok()?;
    img.apply_orientation(orientation);
    Some(vec![Frame { img: color(&img), delay_ms: 0 }])
}

/// The frames of a GIF while the pixels of all of them fit the limit.
fn gif_frames(b: &[u8], w: u32, h: u32) -> Option<Vec<Frame>> {
    let dec = image::codecs::gif::GifDecoder::new(BufReader::new(Cursor::new(b))).ok()?;
    let per = u64::from(w) * u64::from(h) * 4;
    let mut out = vec![];
    for f in dec.into_frames().take(FRAMES_MAX) {
        let f = f.ok()?;
        if (out.len() as u64 + 1) * per > PIXELS_MAX {
            break;
        }
        let (n, d) = f.delay().numer_denom_ms();
        let delay_ms = (u64::from(n) / u64::from(d.max(1))).max(DELAY_MIN_MS);
        let img = DynamicImage::ImageRgba8(f.into_buffer());
        out.push(Frame { img: color(&img), delay_ms });
    }
    (!out.is_empty()).then_some(out)
}

/// The picture as egui draws it: a side above 4096 points is made smaller first.
fn color(img: &DynamicImage) -> ColorImage {
    // ponytail: a picture is drawn from at most 4096 points a side; a bigger one is made smaller first
    let img = if img.width().max(img.height()) > 4096 { img.thumbnail(4096, 4096) } else { img.clone() };
    let rgba = img.to_rgba8();
    ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

/// The picture turned `quarters` times a quarter turn clockwise, and mirrored left to right first when `flip`.
pub fn turn(img: &ColorImage, quarters: u8, flip: bool) -> ColorImage {
    let [w, h] = img.size;
    let q = quarters % 4;
    let (ow, oh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let mut px = Vec::with_capacity(w * h);
    for y in 0..oh {
        for x in 0..ow {
            let x = if flip { ow - 1 - x } else { x };
            let (sx, sy) = match q {
                0 => (x, y),
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            px.push(img.pixels[sy * w + sx]);
        }
    }
    ColorImage::new([ow, oh], px)
}

/// The frame on screen `elapsed` ms after frame `from` came up, and the ms into it. A still picture stays on frame 0.
pub fn step(frames: &[Frame], from: usize, elapsed: u64) -> (usize, u64) {
    if frames.len() < 2 {
        return (0, 0);
    }
    // whole cycles of the animation need not be walked
    let cycle: u64 = frames.iter().map(|f| f.delay_ms).sum();
    let (mut f, mut left) = (from, elapsed % cycle.max(1));
    loop {
        let d = frames[f].delay_ms;
        if left < d {
            return (f, left);
        }
        left -= d;
        f = (f + 1) % frames.len();
    }
}

#[cfg(test)]
mod tests {
    use super::super::egui;
    use super::*;

    #[test]
    fn turns_and_mirrors() {
        // 2 wide, 1 high: a b
        let img = ColorImage::new([2, 1], vec![egui::Color32::RED, egui::Color32::BLUE]);
        let t = turn(&img, 1, false);
        assert_eq!((t.size, t.pixels[0], t.pixels[1]), ([1, 2], egui::Color32::RED, egui::Color32::BLUE));
        let m = turn(&img, 0, true);
        assert_eq!(m.pixels, [egui::Color32::BLUE, egui::Color32::RED]);
        assert_eq!(turn(&img, 3, false).pixels, [egui::Color32::BLUE, egui::Color32::RED]);
    }

    #[test]
    fn animation_steps_through_frames() {
        let fr = |ms: &[u64]| -> Vec<Frame> {
            ms.iter()
                .map(|d| Frame { img: ColorImage::new([1, 1], vec![egui::Color32::BLACK]), delay_ms: *d })
                .collect()
        };
        let f = fr(&[100, 50, 20]);
        assert_eq!(step(&f, 0, 0), (0, 0));
        assert_eq!(step(&f, 0, 120), (1, 20));
        assert_eq!(step(&f, 0, 1000), (2, 0)); // 1000 ms = 5 cycles of 170 ms + 150 ms
        assert_eq!(step(&fr(&[100]), 0, 5000), (0, 0));
    }

    #[test]
    fn refuses_garbage_and_reads_a_gif() {
        assert!(decode(b"not a picture").is_none());
        let mut gif = vec![];
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            let f = image::Frame::from_parts(
                image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])),
                0,
                0,
                image::Delay::from_numer_denom_ms(40, 1),
            );
            enc.encode_frames([f.clone(), f]).unwrap();
        }
        let frames = decode(&gif).expect("a gif");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay_ms, 40);
        assert_eq!(frames[0].img.size, [2, 2]);
    }
}
