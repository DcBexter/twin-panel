//! Pictures of the viewer: decoding in a thread with size limits, animation frames, EXIF orientation, turning and mirroring.
use super::egui::ColorImage;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};

/// The longest side a picture may have; a bigger one is refused before it is decoded.
const SIDE_MAX: u32 = 1 << 16;
/// The most bytes of pixels a picture may take, and the frames of an animation together.
// ponytail: decoded pixels are held in memory; a picture beyond this is refused, not read in parts
const PIXELS_MAX: u64 = 1 << 30;
const FRAMES_MAX: u64 = 256 << 20;
/// A picture longer than this is drawn from a smaller copy; graphics cards take at least this much.
const TEXTURE_MAX: u32 = 8192;
/// Up to so many pixels are decoded on the spot; more would be felt, so a thread does it.
const AT_ONCE: u64 = 1 << 20;
/// Frames change at most this often, so that a frame of 0 ms does not spin the window.
const DELAY_MIN_MS: u64 = 20;

/// One picture of an animation with the time it stays on screen.
pub struct Frame {
    pub img: ColorImage,
    pub delay_ms: u64,
}

/// The pictures of a file (one, or the frames of an animation) and the size of the picture in the file.
#[derive(Default)]
pub struct Pics {
    pub frames: Vec<Frame>,
    pub size: [u32; 2],
}

/// Where a picture comes from.
#[derive(Clone)]
pub enum Origin {
    Path(PathBuf),
    Bytes(Vec<u8>),
}

trait Input: BufRead + Seek {}
impl<T: BufRead + Seek> Input for T {}

impl Origin {
    fn open(&self) -> Option<Box<dyn Input + '_>> {
        Some(match self {
            Origin::Path(p) => Box::new(BufReader::new(std::fs::File::open(p).ok()?)),
            Origin::Bytes(b) => Box::new(Cursor::new(b)),
        })
    }
}

/// The picture format of a file by its first bytes; a TGA file has no mark and is known by its name only.
pub fn format(head: &[u8], ext: &str) -> Option<ImageFormat> {
    let by_name = || (ext == "tga").then_some(ImageFormat::Tga);
    image::guess_format(head).ok().or_else(by_name).filter(ImageFormat::reading_enabled)
}

/// A picture that is being decoded in a thread. Dropped before its turn it is not decoded at all.
pub struct Loading {
    pub rx: mpsc::Receiver<Option<Pics>>,
    _wanted: Arc<()>,
}

/// Decodes the picture: at once when it is small, else in a thread. None = it is no picture, or too big.
pub fn load(from: Origin, format: ImageFormat) -> Option<Result<Pics, Loading>> {
    let (w, h) = ImageReader::with_format(from.open()?, format).into_dimensions().ok()?;
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0 || pixels * 4 > PIXELS_MAX || w.max(h) > SIDE_MAX {
        return None;
    }
    if pixels <= AT_ONCE && format != ImageFormat::Gif {
        return decode(&from, format).map(Ok);
    }
    // one at a time: running through a folder of photos must not decode all of them side by side
    static TURN: Mutex<()> = Mutex::new(());
    let (tx, rx) = mpsc::channel();
    let wanted = Arc::new(());
    let asks = Arc::downgrade(&wanted);
    std::thread::spawn(move || {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        if asks.upgrade().is_some() {
            let _ = tx.send(decode(&from, format));
        }
    });
    Some(Err(Loading { rx, _wanted: wanted }))
}

fn decode(from: &Origin, format: ImageFormat) -> Option<Pics> {
    let mut reader = ImageReader::with_format(from.open()?, format);
    if format == ImageFormat::Gif {
        return gif(from);
    }
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(SIDE_MAX), Some(SIDE_MAX));
    limits.max_alloc = Some(2 * PIXELS_MAX);
    reader.limits(limits);
    let mut dec = reader.into_decoder().ok()?;
    let orientation = dec.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(dec).ok()?;
    img.apply_orientation(orientation);
    let size = [img.width(), img.height()];
    Some(Pics { frames: vec![Frame { img: color(img), delay_ms: 0 }], size })
}

/// The frames of a GIF as long as they fit the limit; a broken end leaves the frames before it.
fn gif(from: &Origin) -> Option<Pics> {
    let mut pics = Pics::default();
    let mut room = FRAMES_MAX;
    for f in image::codecs::gif::GifDecoder::new(from.open()?).ok()?.into_frames() {
        let Ok(f) = f else {
            break;
        };
        let (n, d) = f.delay().numer_denom_ms();
        let delay_ms = (u64::from(n) / u64::from(d.max(1))).max(DELAY_MIN_MS);
        let img = f.into_buffer();
        pics.size = [img.width(), img.height()];
        let img = color(DynamicImage::ImageRgba8(img));
        let need = img.pixels().len() as u64 * 4;
        // the first frame shows in any case
        if need > room && !pics.frames.is_empty() {
            break;
        }
        room = room.saturating_sub(need);
        pics.frames.push(Frame { img, delay_ms });
    }
    (!pics.frames.is_empty()).then_some(pics)
}

fn color(img: DynamicImage) -> ColorImage {
    let big = img.width().max(img.height()) > TEXTURE_MAX;
    let img = if big { img.thumbnail(TEXTURE_MAX, TEXTURE_MAX) } else { img };
    let rgba = img.into_rgba8();
    ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

/// The picture turned `quarters` times a quarter turn clockwise, and mirrored left to right first when `flip`.
pub fn turn(img: &ColorImage, quarters: u8, flip: bool) -> ColorImage {
    let [w, h] = img.resolution();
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
            px.push(img.pixels()[sy * w + sx]);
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
        assert_eq!((t.resolution(), t.pixels()[0], t.pixels()[1]), ([1, 2], egui::Color32::RED, egui::Color32::BLUE));
        let m = turn(&img, 0, true);
        assert_eq!(m.pixels(), [egui::Color32::BLUE, egui::Color32::RED]);
        assert_eq!(turn(&img, 3, false).pixels(), [egui::Color32::BLUE, egui::Color32::RED]);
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

    fn wait(b: Vec<u8>, ext: &str) -> Option<Pics> {
        let f = format(&b, ext)?;
        match load(Origin::Bytes(b), f)? {
            Ok(p) => Some(p),
            Err(l) => l.rx.recv().ok().flatten(),
        }
    }

    #[test]
    fn refuses_garbage_and_reads_animations_and_tga() {
        assert!(wait(b"not a picture".to_vec(), "txt").is_none());
        assert!(wait(b"BMW and P1 are no pictures".to_vec(), "txt").is_none());
        let red = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut gif = vec![];
        let f = image::Frame::from_parts(red.clone(), 0, 0, image::Delay::from_numer_denom_ms(40, 1));
        image::codecs::gif::GifEncoder::new(&mut gif).encode_frames([f.clone(), f]).unwrap();
        let p = wait(gif, "gif").expect("a gif");
        assert_eq!(
            (p.frames.len(), p.frames[0].delay_ms, p.frames[0].img.resolution(), p.size),
            (2, 40, [2, 2], [2, 2])
        );
        for f in [ImageFormat::Tga, ImageFormat::WebP, ImageFormat::Tiff, ImageFormat::Ico, ImageFormat::Qoi] {
            let mut b = Cursor::new(vec![]);
            red.write_to(&mut b, f).unwrap();
            let b = b.into_inner();
            assert_eq!(wait(b.clone(), "tga").expect("a picture").size, [2, 2], "{f:?}");
            // without its name a TGA file is not told from other files
            assert_eq!(wait(b, "").is_some(), f != ImageFormat::Tga);
        }
        // a picture that says it is huge is refused before it is decoded
        let mut big = b"BM".to_vec();
        big.extend([0; 8]);
        big.extend([54, 0, 0, 0, 40, 0, 0, 0]);
        big.extend(60_000i32.to_le_bytes());
        big.extend(60_000i32.to_le_bytes());
        big.extend([1, 0, 24, 0]);
        big.extend([0; 24]);
        assert!(wait(big, "bmp").is_none());
    }

    #[test]
    fn photos_stand_upright() {
        use image::ImageEncoder;
        // EXIF: one entry, orientation 6 = to be turned right
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0".to_vec();
        exif.extend([0; 4]);
        let mut jpg = vec![];
        let mut enc = image::codecs::jpeg::JpegEncoder::new(&mut jpg);
        enc.set_exif_metadata(exif).unwrap();
        enc.write_image(&[200; 8 * 4 * 3], 8, 4, image::ExtendedColorType::Rgb8).unwrap();
        assert_eq!(wait(jpg, "jpg").expect("a photo").size, [4, 8]);
    }
}
