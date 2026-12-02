//! Images in the transcript: a small thumbnail drawn with half blocks (`▀`, the top pixel in the
//! foreground color, the bottom one in the background color), which every color terminal shows
//! (Windows Terminal, WezTerm, Termius, tmux) without an image protocol. Below it, a line that
//! opens the image in the system's viewer when clicked.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use ratatui::style::{Color, Style};
use ratatui::text::{Line as TuiLine, Span};

/// Largest thumbnail, in cells: wide enough to recognize a screenshot, short enough not to push
/// the conversation away.
pub const MAX_COLS: u32 = 48;
pub const MAX_ROWS: u32 = 18;

/// Colors of a decoded thumbnail: `rows` rows of `cols` cells, two pixels each (top, bottom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub cols: u32,
    pub rows: u32,
    pub cells: Vec<([u8; 3], [u8; 3])>,
}

/// The frames of an animated GIF: decoded once, shown one after the other. `total` is the sum
/// of the frame delays, always non-zero (a missing delay gets a default one).
#[derive(Debug, Clone)]
pub struct Animation {
    frames: Vec<Pixels>,
    delays: Vec<Duration>,
    total: Duration,
}

impl Animation {
    /// The frame showing `elapsed` after the loop started: the GIF plays over and over.
    pub fn frame_at(&self, elapsed: Duration) -> &Pixels {
        // `Duration` has no remainder operator: the timeline is followed in whole milliseconds.
        let total = self.total.as_millis().max(1);
        let mut t = elapsed.as_millis() % total;
        for (frame, delay) in self.frames.iter().zip(self.delays.iter()) {
            let delay = delay.as_millis().max(1);
            if t < delay {
                return frame;
            }
            t -= delay;
        }
        self.frames.last().expect("at least one frame")
    }
}

/// A file's preview: a still thumbnail, plus its frames when the file is an animated GIF.
#[derive(Debug, Clone)]
struct Preview {
    still: Pixels,
    animation: Option<Animation>,
}

/// Decoded once per path and size: the screen is drawn many times a second.
type Decoded = HashMap<(String, u32), Option<Preview>>;
static CACHE: Mutex<Option<Decoded>> = Mutex::new(None);

/// The thumbnail of the image at `path`, at most `max_cols` wide; `None` when the file cannot be
/// read as an image. An animated GIF gives its first frame: [`animated_frame`] shows the rest.
pub fn pixels(path: &str, max_cols: u32) -> Option<Pixels> {
    preview(path, max_cols).map(|p| p.still)
}

/// The frame of an animated GIF that should be drawn right now; `None` for a still image (or a
/// single-frame GIF): [`pixels`] then shows it. The animation follows the wall clock: Po redraws
/// while it is on screen (see [`crate::render::take_animation`]).
pub fn animated_frame(path: &str, max_cols: u32) -> Option<Pixels> {
    let animation = preview(path, max_cols)?.animation?;
    let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(animation.frame_at(elapsed).clone())
}

/// Whether the file at `path` is an animated GIF: the loop knows it must redraw for its frames
/// to play (see [`crate::render::take_animation`]).
pub fn is_animated(path: &str, max_cols: u32) -> bool {
    preview(path, max_cols).and_then(|p| p.animation).is_some()
}

fn preview(path: &str, max_cols: u32) -> Option<Preview> {
    let key = (path.to_owned(), max_cols);
    if let Ok(mut cache) = CACHE.lock()
        && let Some(found) = cache.get_or_insert_with(HashMap::new).get(&key)
    {
        return found.clone();
    }
    let decoded = decode(Path::new(path), max_cols);
    if let Ok(mut cache) = CACHE.lock() {
        cache.get_or_insert_with(HashMap::new).insert(key, decoded.clone());
    }
    decoded
}

/// A GIF with more frames than this never fills the memory of a terminal.
const MAX_FRAMES: usize = 120;

fn decode(path: &Path, max_cols: u32) -> Option<Preview> {
    // A huge file is not decoded on the interface's thread for a thumbnail.
    if std::fs::metadata(path).ok()?.len() > 40 * 1024 * 1024 {
        return None;
    }
    // A video plays as an animated thumbnail: its first seconds made into a small GIF by ffmpeg.
    if is_video(path) {
        return video_preview(path, max_cols);
    }
    let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    // An animated GIF is decoded frame by frame: a still file keeps its single thumbnail.
    if matches!(reader.format(), Some(image::ImageFormat::Gif))
        && let Some(animated) = decode_gif(path, max_cols)
    {
        return Some(animated);
    }
    let image = reader.decode().ok()?.into_rgb8();
    Some(Preview { still: from_rgb(&image, max_cols)?, animation: None })
}

fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "webm" | "mov" | "mkv" | "avi"))
}

/// The first six seconds of a video, eight frames a second, as the frames of a GIF; `None`
/// without ffmpeg.
fn video_preview(path: &Path, max_cols: u32) -> Option<Preview> {
    let gif = std::env::temp_dir().join(format!("po-preview-{}-{}.gif", std::process::id(), path.to_string_lossy().bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)))));
    let mut command = std::process::Command::new("ffmpeg");
    command.args(["-v", "error", "-y", "-t", "6", "-i"]).arg(path).args(["-vf", "fps=8,scale=240:-2:flags=lanczos"]).arg(&gif);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let made = command.output().ok().is_some_and(|o| o.status.success());
    let preview = if made { decode_gif(&gif, max_cols) } else { None };
    let _ = std::fs::remove_file(&gif);
    preview
}

fn decode_gif(path: &Path, max_cols: u32) -> Option<Preview> {
    use image::{AnimationDecoder as _, ImageDecoder as _};
    // The decoder composes the partial frames of a GIF onto the whole canvas.
    let file = std::fs::File::open(path).ok()?;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file)).ok()?;
    if decoder.dimensions().1 > MAX_FRAMES as u32 * MAX_ROWS * 2 {
        // A frame-perfect GIF of huge frames is not worth keeping all of them.
        return None;
    }
    let mut frames: Vec<Pixels> = Vec::new();
    let mut delays: Vec<Duration> = Vec::new();
    for frame in decoder.into_frames() {
        let frame = frame.ok()?;
        // A GIF with no delay (or an absurd one) still needs a beat to follow.
        let delay = Duration::from(frame.delay()).clamp(Duration::from_millis(20), Duration::from_secs(3));
        let image = image::DynamicImage::from(frame.into_buffer()).into_rgb8();
        frames.push(from_rgb(&image, max_cols)?);
        delays.push(delay);
        if frames.len() >= MAX_FRAMES {
            break;
        }
    }
    if frames.is_empty() {
        return None;
    }
    let still = frames[0].clone();
    let animation = (frames.len() > 1).then(|| Animation { total: delays.iter().sum(), frames, delays });
    Some(Preview { still, animation })
}

/// Scales an image into cells: a terminal cell is about twice as tall as wide, so one cell holds
/// two pixels stacked, and the proportions stay right.
pub fn from_rgb(image: &image::RgbImage, max_cols: u32) -> Option<Pixels> {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let max_cols = max_cols.clamp(4, MAX_COLS);
    let max_px_h = MAX_ROWS * 2;
    let scale = (max_cols as f64 / w as f64).min(max_px_h as f64 / h as f64).min(1.0);
    let cols = ((w as f64 * scale).round() as u32).max(1);
    let px_h = ((h as f64 * scale).round() as u32).max(2);
    let small = image::imageops::resize(image, cols, px_h, image::imageops::FilterType::Triangle);
    let rows = px_h.div_ceil(2);
    let mut cells = Vec::with_capacity((cols * rows) as usize);
    for row in 0..rows {
        for col in 0..cols {
            let top = small.get_pixel(col, row * 2).0;
            let bottom = if row * 2 + 1 < px_h { small.get_pixel(col, row * 2 + 1).0 } else { top };
            cells.push((top, bottom));
        }
    }
    Some(Pixels { cols, rows, cells })
}

/// The color a terminal can show: exact in true color, the nearest of the 256 otherwise.
fn color(rgb: [u8; 3], truecolor: bool) -> Color {
    if truecolor {
        return Color::Rgb(rgb[0], rgb[1], rgb[2]);
    }
    let level = |v: u8| -> u8 { if v < 48 { 0 } else if v < 115 { 1 } else { ((v - 35) / 40).min(5) } };
    let (r, g, b) = (level(rgb[0]), level(rgb[1]), level(rgb[2]));
    Color::Indexed(16 + 36 * r + 6 * g + b)
}

/// The rows of the thumbnail, each after `indent`.
pub fn lines(pixels: &Pixels, indent: &str, truecolor: bool) -> Vec<TuiLine<'static>> {
    (0..pixels.rows)
        .map(|row| {
            let mut spans = vec![Span::raw(indent.to_owned())];
            for col in 0..pixels.cols {
                let (top, bottom) = pixels.cells[(row * pixels.cols + col) as usize];
                spans.push(Span::styled("▀", Style::default().fg(color(top, truecolor)).bg(color(bottom, truecolor))));
            }
            TuiLine::from(spans)
        })
        .collect()
}

/// How the link under a thumbnail is remembered among the links (see [`crate::links`]).
pub const LINK: &str = "po-image:";

/// The images Po itself showed: only those open from a click, never a path a model wrote in a
/// link of its own.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn remember_shown(path: &str) {
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if !shown.iter().any(|p| p == path) {
        shown.push(path.to_owned());
    }
}

/// An image file Po showed, with an image's extension: nothing that would run if opened.
fn openable(path: &str) -> bool {
    let image = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"));
    image && SHOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == path) && Path::new(path).is_file()
}

/// Opens the image in the system's viewer, without waiting for it.
pub fn open(path: &str) -> std::io::Result<()> {
    if !openable(path) {
        return Err(std::io::Error::other(po_i18n::t!("tui.image.refused")));
    }
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        // `start` takes its first quoted argument as a window title: an empty one comes first.
        c.args(["/C", "start", "", path]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    command.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_image_keeps_its_proportions_in_cells() {
        // 200×100 pixels: twice as wide as tall. At 40 columns, 20 pixels tall = 10 rows.
        let image = image::RgbImage::from_fn(200, 100, |x, _| if x < 100 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) });
        let p = from_rgb(&image, 40).unwrap();
        assert_eq!((p.cols, p.rows), (40, 10));
        assert_eq!(p.cells[0].0, [255, 0, 0], "left is red");
        assert_eq!(p.cells[39].0, [0, 0, 255], "right is blue");
    }

    /// A real video made by ffmpeg plays in the terminal as an animated thumbnail.
    #[test]
    fn a_video_plays_as_an_animated_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=2:size=160x120:rate=10", "-pix_fmt", "yuv420p"])
            .arg(&video)
            .output()
            .is_ok_and(|o| o.status.success());
        if !made {
            return;
        }
        let path = video.to_string_lossy();
        assert!(is_animated(&path, 40), "frames to play");
        assert!(pixels(&path, 40).is_some());
    }

    #[test]
    fn a_tall_image_is_limited_in_height() {
        let image = image::RgbImage::from_pixel(100, 1000, image::Rgb([10, 200, 10]));
        let p = from_rgb(&image, 48).unwrap();
        assert_eq!(p.rows, MAX_ROWS);
        assert!(p.cols < 10);
    }

    #[test]
    fn a_small_image_is_not_enlarged_and_a_missing_file_has_no_thumbnail() {
        let image = image::RgbImage::from_pixel(6, 4, image::Rgb([1, 2, 3]));
        let p = from_rgb(&image, 48).unwrap();
        assert_eq!((p.cols, p.rows), (6, 2));
        assert!(pixels("/nowhere/at/all.png", 40).is_none());
    }

    #[test]
    fn without_true_color_the_nearest_of_the_256_is_used() {
        assert_eq!(color([255, 0, 0], false), Color::Indexed(196));
        assert_eq!(color([0, 0, 0], false), Color::Indexed(16));
        assert_eq!(color([1, 2, 3], true), Color::Rgb(1, 2, 3));
    }

    /// A GIF whose three frames are pure red, green, blue, each lasting 100 ms.
    fn write_gif(dir: &tempfile::TempDir) -> String {
        let path = dir.path().join("anim.gif");
        let frames = [
            ([255u8, 0, 0], 100u32),
            ([0, 255, 0], 100),
            ([0, 0, 255], 100),
        ];
        let file = std::fs::File::create(&path).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        let frames = frames.iter().map(|(rgb, delay)| {
            let buffer = image::RgbaImage::from_pixel(8, 4, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
            image::Frame::from_parts(buffer, 0, 0, image::Delay::from_numer_denom_ms(*delay, 1))
        });
        encoder.encode_frames(frames).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn an_animated_gif_plays_its_frames() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_gif(&dir);
        assert!(is_animated(&path, 40), "a 3-frame GIF is animated");
        let preview = preview(&path, 40).expect("decoded");
        let anim = preview.animation.expect("an animation beside the first frame");
        assert_eq!(anim.frames.len(), 3);
        // The still thumbnail shown first is the first frame.
        assert_eq!(preview.still.cells[0].0, [255, 0, 0]);
        // The wall clock picks the frame for its time, and the loop wraps around.
        assert_eq!(anim.frame_at(Duration::from_millis(50)).cells[0].0, [255, 0, 0]);
        assert_eq!(anim.frame_at(Duration::from_millis(150)).cells[0].0, [0, 255, 0]);
        assert_eq!(anim.frame_at(Duration::from_millis(250)).cells[0].0, [0, 0, 255]);
        assert_eq!(anim.frame_at(Duration::from_millis(299)).cells[0].0, [0, 0, 255]);
        assert_eq!(anim.frame_at(Duration::from_millis(300)).cells[0].0, [255, 0, 0], "the GIF plays over and over");
        // A frame asked for right now is one of the three colors, never nothing.
        let frame = animated_frame(&path, 40).expect("a frame showing now");
        let first = frame.cells[0].0;
        assert!(first == [255, 0, 0] || first == [0, 255, 0] || first == [0, 0, 255]);
    }

    #[test]
    fn a_still_image_has_no_animation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("still.png");
        let image = image::RgbaImage::from_pixel(8, 4, image::Rgba([3, 4, 5, 255]));
        image.save(&path).unwrap();
        assert!(!is_animated(path.to_str().unwrap(), 40));
        assert!(animated_frame(path.to_str().unwrap(), 40).is_none());
        let p = pixels(path.to_str().unwrap(), 40).expect("a thumbnail");
        assert_eq!(p.cells[0].0, [3, 4, 5]);
    }
}
