//! Images, videos and sounds: recognizing a media file and encoding it for the model.
//!
//! A media file goes to the model as a separate block, in base64, and only if the server
//! announces that the model can read it: a model that cannot see would otherwise receive
//! megabytes of noise.

/// Kind of a media file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Audio,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
        }
    }
}

/// Beyond this size, a media file is not attached: it would saturate the window and the server's memory.
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_VIDEO_BYTES: usize = 50 * 1024 * 1024;

impl Kind {
    pub fn max_bytes(self) -> usize {
        match self {
            Kind::Image => MAX_IMAGE_BYTES,
            Kind::Video | Kind::Audio => MAX_VIDEO_BYTES,
        }
    }
}

impl crate::Media {
    pub fn accepts(&self, kind: Kind) -> bool {
        match kind {
            Kind::Image => self.image,
            Kind::Video => self.video,
            Kind::Audio => self.audio,
        }
    }
}

/// Kind and MIME type of a file, based on its extension.
pub fn media_type(path: &str) -> Option<(Kind, &'static str)> {
    let lower = path.to_ascii_lowercase();
    let ext = lower.rsplit('.').next()?;
    Some(match ext {
        "png" => (Kind::Image, "image/png"),
        "jpg" | "jpeg" => (Kind::Image, "image/jpeg"),
        "gif" => (Kind::Image, "image/gif"),
        "webp" => (Kind::Image, "image/webp"),
        "bmp" => (Kind::Image, "image/bmp"),
        "mp4" | "m4v" => (Kind::Video, "video/mp4"),
        "webm" => (Kind::Video, "video/webm"),
        "mov" => (Kind::Video, "video/quicktime"),
        "mkv" => (Kind::Video, "video/x-matroska"),
        "avi" => (Kind::Video, "video/x-msvideo"),
        "mp3" => (Kind::Audio, "audio/mpeg"),
        "wav" => (Kind::Audio, "audio/wav"),
        "ogg" => (Kind::Audio, "audio/ogg"),
        "flac" => (Kind::Audio, "audio/flac"),
        "m4a" => (Kind::Audio, "audio/mp4"),
        _ => return None,
    })
}

/// Standard base64 encoding. A few lines beat one more dependency.
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What a video is, as `ffprobe` tells it: `12.4 s, 1280x720, h264, 24 fps`. `None` without
/// ffprobe or for a file it cannot read.
pub fn describe_video(path: &std::path::Path) -> Option<String> {
    let mut command = std::process::Command::new("ffprobe");
    command.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,codec_name,r_frame_rate:format=duration", "-of", "default=noprint_wrappers=1"]).arg(path);
    no_window(&mut command);
    let output = command.output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{key}="))).map(str::trim).filter(|v| !v.is_empty() && *v != "N/A");
    let mut parts = Vec::new();
    if let Some(duration) = field("duration").and_then(|d| d.parse::<f64>().ok()) {
        parts.push(format!("{duration:.1} s"));
    }
    if let (Some(w), Some(h)) = (field("width"), field("height")) {
        parts.push(format!("{w}x{h}"));
    }
    if let Some(codec) = field("codec_name") {
        parts.push(codec.to_owned());
    }
    if let Some((n, d)) = field("r_frame_rate").and_then(|r| r.split_once('/')).and_then(|(n, d)| Some((n.parse::<f64>().ok()?, d.parse::<f64>().ok()?)))
        && d > 0.0
    {
        parts.push(format!("{:.0} fps", n / d));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// A sheet of 12 frames taken evenly through a video (4 by 3, 320 pixels wide each), as JPEG:
/// what a model that cannot watch video can still look at. `None` without ffmpeg.
pub fn contact_sheet(path: &std::path::Path) -> Option<Vec<u8>> {
    let duration = describe_seconds(path).unwrap_or(10.0).max(0.5);
    // One frame every twelfth of the video.
    let rate = 12.0 / duration;
    let out = std::env::temp_dir().join(format!("po-sheet-{}-{}.jpg", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    let mut command = std::process::Command::new("ffmpeg");
    command
        .args(["-v", "error", "-y", "-i"])
        .arg(path)
        .args(["-vf", &format!("fps={rate:.4},scale=320:-2,tile=4x3"), "-frames:v", "1", "-q:v", "4"])
        .arg(&out);
    no_window(&mut command);
    let ok = command.output().ok().is_some_and(|o| o.status.success());
    let bytes = if ok { std::fs::read(&out).ok() } else { None };
    let _ = std::fs::remove_file(&out);
    bytes
}

fn describe_seconds(path: &std::path::Path) -> Option<f64> {
    let mut command = std::process::Command::new("ffprobe");
    command.args(["-v", "error", "-show_entries", "format=duration", "-of", "default=noprint_wrappers=1:nokey=1"]).arg(path);
    no_window(&mut command);
    let output = command.output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

fn no_window(_command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        _command.creation_flags(0x0800_0000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real video made by ffmpeg: described, and its sheet of frames is a JPEG.
    #[test]
    fn a_video_is_described_and_shown_as_a_sheet_of_frames() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let mut make = std::process::Command::new("ffmpeg");
        make.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=3:size=320x240:rate=24", "-pix_fmt", "yuv420p"]).arg(&video);
        if !make.output().is_ok_and(|o| o.status.success()) {
            return; // no ffmpeg on this machine
        }
        let about = describe_video(&video).unwrap();
        assert!(about.starts_with("3.0 s, 320x240") && about.contains("24 fps"), "{about}");
        let sheet = contact_sheet(&video).unwrap();
        assert_eq!(&sheet[..2], &[0xFF, 0xD8], "a JPEG");
    }

    #[test]
    fn media_is_recognized_by_extension() {
        assert_eq!(media_type("a/Photo.JPG"), Some((Kind::Image, "image/jpeg")));
        assert_eq!(media_type("clip.mp4"), Some((Kind::Video, "video/mp4")));
        assert_eq!(media_type("note.wav"), Some((Kind::Audio, "audio/wav")));
        assert_eq!(media_type("main.rs"), None);
    }

    #[test]
    fn base64_follows_the_standard() {
        assert_eq!(base64(b"ABC"), "QUJD");
        assert_eq!(base64(b"AB"), "QUI=");
        assert_eq!(base64(b"A"), "QQ==");
    }
}
