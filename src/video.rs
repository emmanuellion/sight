//! Vidéo (caméra, partage d'écran) : compression H.264, découpage en paquets, reconstitution.
//! Le transport et le chiffrement sont dans `session.rs`, la capture dans chaque appli.

use openh264::{
    OpenH264API, Timestamp,
    decoder::Decoder,
    encoder::{BitRate, Encoder as H264, EncoderConfig, FrameRate, FrameType, UsageType},
    formats::{RgbaSliceU8, YUVBuffer, YUVSource},
};
use std::time::{Duration, Instant};

/// A video payload's first byte: a fragment of a camera or screen image, or a keyframe request.
const CAMERA: u8 = 0;
const SCREEN: u8 = 1;
const KEY_REQUEST: u8 = 2;
/// A fragment of a screen's light version (LIGHT), and `[LIGHT_WANTED, to(8)]`: "keep sending
/// your screen's light version", from those who take it. Older clients drop both.
const SCREEN_LIGHT: u8 = 5;
const LIGHT_WANTED: u8 = 6;
/// Fragment header: type, image number (4), fragment index (2), count (2), flags (1).
const FRAG_HEADER: usize = 10;
/// Image bytes per packet: with the header, the encryption and UDP/IP, under the usual 1280-byte
/// minimum of IPv6 links, so no packet is split on the way.
pub const CHUNK: usize = 1100;
const KEYFRAME: u8 = 1;

/// The two videos a player can send.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Camera,
    Screen,
}

impl Kind {
    fn byte(self) -> u8 {
        match self {
            Kind::Camera => CAMERA,
            Kind::Screen => SCREEN,
        }
    }

    fn from_byte(b: u8) -> Option<Kind> {
        match b {
            CAMERA => Some(Kind::Camera),
            SCREEN => Some(Kind::Screen),
            _ => None,
        }
    }
}

/// Size and frame rate a video is sent at (the screen's are the sharer's choice).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Quality {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Quality {
    pub const CAMERA: Quality = Quality {
        width: 640,
        height: 360,
        fps: 30,
    };
    /// A screen's light version, for those whose connection is weak: text stays readable on a
    /// big part of the screen, about 0.3 Mbit/s.
    pub const LIGHT: Quality = Quality {
        width: 960,
        height: 540,
        fps: 5,
    };

    /// About 0.08 bit per pixel: 0.5 Mbit/s for the camera, 1.1 for 720p at 15 images/s,
    /// 5 for 1080p at 30. Capped at 8 Mbit/s.
    pub fn bitrate(self) -> u32 {
        let pixels = self.width as u64 * self.height as u64 * self.fps as u64;
        (pixels * 8 / 100).clamp(300_000, 8_000_000) as u32
    }
}

/// Share of the chosen bitrate a sender steps down to as its network worsens. The frame rate
/// stays (a smooth image first); the size shrinks with the bitrate, so each image stays as sharp.
pub const LEVELS: [f32; 4] = [1.0, 0.6, 0.35, 0.2];
/// Requests for a complete image this close together are one loss (each viewer asks).
const LOSS_MERGE: Duration = Duration::from_secs(1);
/// Two losses this close: step down.
const LOSS_WINDOW: Duration = Duration::from_secs(5);
/// Round trip to the server this far above its best (ms): our upload is filling up, step down.
const RTT_RISE: u32 = 150;
/// Within this of its best (ms), the round trip counts as clean.
const RTT_CALM: u32 = 50;
/// Between two steps down: one bad moment costs one step, a lasting one all of them in turn.
const STEP_DOWN_GAP: Duration = Duration::from_secs(3);
/// Clean this long: one step back up.
const STEP_UP_AFTER: Duration = Duration::from_secs(10);
/// The best round trip is the best of the last 30 to 60 s: a new network (Wi-Fi to 4G) with a
/// longer one becomes the reference instead of keeping the video low for good.
const RTT_MEMORY: Duration = Duration::from_secs(30);

/// Picks the sending level (LEVELS) from what the network tells the sender: viewers losing
/// images (they ask for a complete one), and our round trip to the server growing (a queue on
/// the way). Down at once, up slowly, so the quality does not swing back and forth.
pub struct Adapt {
    pub level: usize,
    /// Best round trip of the current and the previous RTT_MEMORY, and when the current began.
    best: [Option<u32>; 2],
    best_since: Instant,
    last_loss: Option<Instant>,
    changed: Instant,
    clean_since: Instant,
}

impl Adapt {
    pub fn new(now: Instant) -> Adapt {
        Adapt {
            level: 0,
            best: [None; 2],
            best_since: now,
            last_loss: None,
            changed: now,
            clean_since: now,
        }
    }

    /// `losses`: requests for a complete image since the last call; `rtt`: our round trip to
    /// the server in ms, if measured. The new level when it changes.
    pub fn update(&mut self, now: Instant, losses: u32, rtt: Option<u32>) -> Option<usize> {
        if now - self.best_since >= RTT_MEMORY {
            self.best = [None, self.best[0]];
            self.best_since = now;
        }
        if let Some(r) = rtt {
            self.best[0] = Some(self.best[0].map_or(r, |b| b.min(r)));
        }
        let best = self.best.into_iter().flatten().min();
        let above = |margin: u32| rtt.zip(best).is_some_and(|(r, b)| r > b + margin);
        let mut bad = above(RTT_RISE);
        if losses > 0 {
            if self.last_loss.is_none_or(|t| now - t >= LOSS_MERGE) {
                bad |= self.last_loss.is_some_and(|t| now - t < LOSS_WINDOW);
                self.last_loss = Some(now);
            }
            self.clean_since = now;
        }
        if above(RTT_CALM) {
            self.clean_since = now;
        }
        let step = if bad && self.level + 1 < LEVELS.len() && now - self.changed >= STEP_DOWN_GAP {
            self.level + 1
        } else if self.level > 0 && now - self.clean_since >= STEP_UP_AFTER && now - self.changed >= STEP_UP_AFTER {
            self.level - 1
        } else {
            return None;
        };
        self.level = step;
        self.changed = now;
        Some(step)
    }
}

/// How long a received image waits before it shows: images that arrive unevenly (the network,
/// a big image cut into many packets) still show at an even pace. Only with video in the call:
/// without, nothing waits (the voice alone, as fast as it goes).
pub const VIDEO_HOLD: Duration = Duration::from_millis(60);
/// Per image, how much the hold moves back towards VIDEO_HOLD: unnoticeable, a few ms.
const HOLD_DRIFT: Duration = Duration::from_millis(2);

/// Spaces one video's images evenly: each shows one usual interval after the previous one,
/// about VIDEO_HOLD after it was ready, never before. One late by more than the hold shows
/// when it comes, and the hold builds up again over the next images.
#[derive(Default)]
pub struct Pacer {
    gap: Option<Duration>,
    ready: Option<Instant>,
    shown: Option<Instant>,
}

impl Pacer {
    /// When to show an image decoded at `ready`.
    pub fn show_at(&mut self, ready: Instant) -> Instant {
        if let Some(prev) = self.ready {
            let d = (ready - prev).min(Duration::from_millis(500)); // a pause is not an interval
            self.gap = Some(self.gap.map_or(d, |g| (g * 15 + d) / 16));
        }
        self.ready = Some(ready);
        let mut show = match (self.shown, self.gap) {
            (Some(s), Some(g)) => (s + g).max(ready),
            _ => ready + VIDEO_HOLD,
        };
        let held = show - ready;
        if held < VIDEO_HOLD {
            show += (VIDEO_HOLD - held).min(HOLD_DRIFT);
        } else if held > VIDEO_HOLD * 2 {
            show -= HOLD_DRIFT;
        }
        self.shown = Some(show);
        show
    }
}

/// What a sender sees of its own video, as sent: the latest picture, refreshed by the capture.
pub type Preview = std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<Picture>>>>;

/// A decoded image, RGBA.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Different for every picture ever made: tells a new image from the one already shown,
    /// where a memory address would be reused once the old picture is freed.
    pub seq: u64,
}

fn next_seq() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Compresses one video: images in (any size), packet payloads out, ready to seal and send.
pub struct Encoder {
    h264: H264,
    kind: Kind,
    /// A screen's light version (its own fragments, see SCREEN_LIGHT).
    light: bool,
    /// As chosen, and as sent now (smaller on a bad network, see `set_level`).
    chosen: Quality,
    quality: Quality,
    frame: u32,
    next_at: Instant,
    /// Video time of the next image, for the encoder's bitrate budget: one period per image.
    time: Duration,
    scaled: Vec<u8>,
    /// Size of `scaled`: the last image sent.
    size: (u32, u32),
    yuv: Option<YUVBuffer>,
    key_wanted: bool,
    last_key: Instant,
}

impl Encoder {
    pub fn new(kind: Kind, quality: Quality) -> Result<Encoder, openh264::Error> {
        Ok(Encoder {
            h264: h264(kind, quality, quality.bitrate())?,
            kind,
            light: false,
            chosen: quality,
            quality,
            // Not 0: a viewer still holding our previous video (stopped and started again within
            // seconds) would take the new images as late ones of the old, keyframe included.
            frame: u32::from_ne_bytes(crate::random()),
            next_at: Instant::now(),
            time: Duration::ZERO,
            scaled: vec![],
            size: (0, 0),
            yuv: None,
            key_wanted: true,
            last_key: Instant::now(),
        })
    }

    /// A screen's light version (Quality::LIGHT), sent beside the full one to those who ask.
    pub fn light() -> Result<Encoder, openh264::Error> {
        Ok(Encoder { light: true, ..Encoder::new(Kind::Screen, Quality::LIGHT)? })
    }

    /// Sends at LEVELS[level] of the chosen bitrate, the size shrunk alike, the frame rate kept.
    /// The next image is a complete one: the new size starts from it.
    pub fn set_level(&mut self, level: usize) -> Result<(), openh264::Error> {
        let share = LEVELS[level.min(LEVELS.len() - 1)];
        let side = |x: u32| ((x as f32 * share.sqrt()) as u32 & !1).max(2);
        let q = Quality {
            width: side(self.chosen.width),
            height: side(self.chosen.height),
            ..self.chosen
        };
        // Not Quality::bitrate's own floor: a camera must be able to go below it.
        let bps = ((self.chosen.bitrate() as f32 * share) as u32).max(100_000);
        self.h264 = h264(self.kind, q, bps)?;
        self.quality = q;
        self.key_wanted = true;
        Ok(())
    }

    /// A viewer lost a piece, or just arrived: the next image is complete on its own. At most
    /// one every 500 ms, so several viewers asking at once cost one big image.
    pub fn want_keyframe(&mut self) {
        if self.last_key.elapsed() > Duration::from_millis(500) {
            self.key_wanted = true;
        }
    }

    /// Time for a new image (the frame rate): else `push` would skip it. Lets a capture skip
    /// copying an image nobody will send.
    pub fn due(&self) -> bool {
        Instant::now() >= self.next_at
    }

    /// Encodes `rgba` (`width`×`height`) if it is time for a new image (the frame rate), and
    /// hands each packet payload to `send`. Returns false when the image was skipped.
    pub fn push(&mut self, rgba: &[u8], width: u32, height: u32, send: impl FnMut(&[u8])) -> bool {
        let now = Instant::now();
        if now < self.next_at || width < 2 || height < 2 {
            return false;
        }
        // Next slot from the previous one, not from now: the rate holds even if images arrive late.
        let period = Duration::from_secs(1) / self.quality.fps.max(1); // 0 from a bad settings file
        self.next_at = (self.next_at + period).max(now - period);
        let (w, h) = fit(width, height, self.quality.width, self.quality.height);
        scale(rgba, width, height, &mut self.scaled, w, h);
        self.size = (w, h);
        let yuv = match &mut self.yuv {
            Some(y) if y.dimensions() == (w as usize, h as usize) => y,
            slot => slot.insert(YUVBuffer::new(w as usize, h as usize)),
        };
        yuv.read_rgba8(RgbaSliceU8::new(&self.scaled, (w as usize, h as usize)));
        if self.key_wanted {
            self.h264.force_intra_frame();
            self.key_wanted = false;
            self.last_key = now;
        }
        let at = Timestamp::from_millis(self.time.as_millis() as u64);
        self.time += period;
        let Ok(bits) = self.h264.encode_at(&*yuv, at) else {
            return false;
        };
        let key = matches!(bits.frame_type(), FrameType::IDR | FrameType::I);
        let data = bits.to_vec();
        if data.is_empty() {
            return false; // the encoder skipped it to keep to the bitrate
        }
        let byte = if self.light { SCREEN_LIGHT } else { self.kind.byte() };
        fragments(byte, self.frame, key, &data, send);
        self.frame = self.frame.wrapping_add(1);
        true
    }
}

fn h264(kind: Kind, q: Quality, bps: u32) -> Result<H264, openh264::Error> {
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(bps))
        .max_frame_rate(FrameRate::from_hz(q.fps as f32))
        .usage_type(match kind {
            Kind::Camera => UsageType::CameraVideoRealTime,
            Kind::Screen => UsageType::ScreenContentRealTime,
        })
        // Camera-only tools: OpenH264 turns them off for screens, with a warning.
        .adaptive_quantization(kind == Kind::Camera)
        .background_detection(kind == Kind::Camera);
    H264::with_api_config(OpenH264API::from_source(), config)
}

impl Encoder {
    /// The last image sent, as sent (scaled), for the sender's own preview.
    pub fn last_sent(&self) -> Picture {
        Picture {
            width: self.size.0,
            height: self.size.1,
            rgba: self.scaled.clone(),
            seq: next_seq(),
        }
    }
}

/// The largest even size with `width`×`height`'s proportions inside `max_w`×`max_h`, the box
/// turned the image's way (a portrait phone in 720p: 720 wide, not 720 high), no upscaling.
pub fn fit(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (long, short) = (max_w.max(max_h), max_w.min(max_h));
    let (max_w, max_h) = if height > width {
        (short, long)
    } else {
        (long, short)
    };
    let ratio = (max_w as f32 / width as f32)
        .min(max_h as f32 / height as f32)
        .min(1.0);
    let even = |x: f32| ((x as u32) & !1).max(2);
    (even(width as f32 * ratio), even(height as f32 * ratio))
}

/// Downscales RGBA `src` into `dst`: each pixel averages 4 samples around its source position.
/// Cost follows the output size, not the screen's (a 4K screen sent in 720p stays cheap), and
/// text stays readable better than with one sample.
fn scale(src: &[u8], sw: u32, sh: u32, dst: &mut Vec<u8>, dw: u32, dh: u32) {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    dst.resize(dw * dh * 4, 0);
    if (sw, sh) == (dw, dh) {
        dst.copy_from_slice(&src[..dw * dh * 4]);
        return;
    }
    let (fx, fy) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    for y in 0..dh {
        let y0 = ((y as f32 + 0.25) * fy) as usize;
        let y1 = (((y as f32 + 0.75) * fy) as usize).min(sh - 1);
        for x in 0..dw {
            let x0 = ((x as f32 + 0.25) * fx) as usize;
            let x1 = (((x as f32 + 0.75) * fx) as usize).min(sw - 1);
            let px = |x: usize, y: usize, c: usize| src[(y * sw + x) * 4 + c] as u16;
            for c in 0..4 {
                let sum = px(x0, y0, c) + px(x1, y0, c) + px(x0, y1, c) + px(x1, y1, c);
                dst[(y * dw + x) * 4 + c] = (sum / 4) as u8;
            }
        }
    }
}

/// Cuts an encoded image into payloads of at most FRAG_HEADER + CHUNK bytes, `byte` first.
fn fragments(byte: u8, frame: u32, key: bool, data: &[u8], mut send: impl FnMut(&[u8])) {
    let count = data.len().div_ceil(CHUNK);
    let mut buf = [0; FRAG_HEADER + CHUNK];
    for (i, chunk) in data.chunks(CHUNK).enumerate() {
        buf[0] = byte;
        buf[1..5].copy_from_slice(&frame.to_be_bytes());
        buf[5..7].copy_from_slice(&(i as u16).to_be_bytes());
        buf[7..9].copy_from_slice(&(count as u16).to_be_bytes());
        buf[9] = if key { KEYFRAME } else { 0 };
        buf[FRAG_HEADER..FRAG_HEADER + chunk.len()].copy_from_slice(chunk);
        send(&buf[..FRAG_HEADER + chunk.len()]);
    }
}

/// "Send a complete image of your `kind` video" (of its `light` version): addressed to player
/// `to`, read by everyone.
pub fn key_request(to: [u8; 8], kind: Kind, light: bool) -> [u8; 10] {
    let mut p = [0; 10];
    p[0] = KEY_REQUEST;
    p[1..9].copy_from_slice(&to);
    p[9] = if light { SCREEN_LIGHT } else { kind.byte() };
    p
}

/// "Keep sending your screen's light version": to player `to`, every few seconds.
pub fn light_wanted(to: [u8; 8]) -> [u8; 9] {
    let mut p = [LIGHT_WANTED; 9];
    p[1..9].copy_from_slice(&to);
    p
}

/// What a video payload asks of the receiver.
pub enum Payload<'a> {
    /// A piece of an image of the sender's `Kind` video, of its light version (`true`).
    Fragment(Kind, bool, &'a [u8]),
    /// Someone wants a complete image of player `[u8; 8]`'s `Kind` video (light version).
    KeyRequest([u8; 8], Kind, bool),
    /// Someone takes player `[u8; 8]`'s light screen.
    LightWanted([u8; 8]),
}

pub fn parse(p: &[u8]) -> Option<Payload<'_>> {
    let kind = |b| match b {
        SCREEN_LIGHT => Some((Kind::Screen, true)),
        b => Some((Kind::from_byte(b)?, false)),
    };
    match *p.first()? {
        KEY_REQUEST if p.len() == 10 => {
            let (k, light) = kind(p[9])?;
            Some(Payload::KeyRequest(p[1..9].try_into().unwrap(), k, light))
        }
        LIGHT_WANTED if p.len() == 9 => Some(Payload::LightWanted(p[1..9].try_into().unwrap())),
        b if p.len() > FRAG_HEADER => {
            let (k, light) = kind(b)?;
            Some(Payload::Fragment(k, light, p))
        }
        _ => None,
    }
}

/// One incoming video: puts its images back together and decodes them. After a lost piece it
/// shows nothing new until a complete image (keyframe) arrives: decoding on top of a missing
/// image would show garbage.
pub struct Assembler {
    decoder: Decoder,
    frame: Option<u32>,
    parts: Vec<Option<Vec<u8>>>,
    missing: usize,
    key: bool,
    /// Decoding from a complete image on, nothing lost since.
    synced: bool,
    last_request: Option<Instant>,
}

/// What a fragment brought.
pub enum Assembled {
    Nothing,
    Picture(Picture),
    /// Images were lost: ask the sender for a complete one (already rate-limited).
    NeedKey,
}

impl Assembler {
    pub fn new() -> Result<Assembler, openh264::Error> {
        Ok(Assembler {
            decoder: Decoder::new()?,
            frame: None,
            parts: vec![],
            missing: 0,
            key: false,
            synced: false,
            last_request: None,
        })
    }

    /// `p`: a whole fragment payload (header included), as checked by `parse`.
    pub fn push(&mut self, p: &[u8]) -> Assembled {
        let frame = u32::from_be_bytes(p[1..5].try_into().unwrap());
        let index = u16::from_be_bytes([p[5], p[6]]) as usize;
        let count = u16::from_be_bytes([p[7], p[8]]) as usize;
        if index >= count || count > 4096 {
            return Assembled::Nothing; // forged or corrupt: 4096 pieces is 4.5 MB, no real image
        }
        match self.frame {
            Some(f) if frame == f => {}
            // A little older: late, dropped. Much older: the sender restarted its video from 0.
            Some(f) if (frame.wrapping_sub(f) as i32) < 0 && f.wrapping_sub(frame) < 100 => {
                return Assembled::Nothing;
            }
            current => {
                // A new image: the previous one is complete, or lost (also when images were skipped).
                let gap = current.is_some_and(|f| self.missing > 0 || frame != f.wrapping_add(1));
                if gap {
                    self.synced = false;
                }
                self.frame = Some(frame);
                self.parts.clear();
                self.parts.resize(count, None);
                self.missing = count;
                self.key = p[9] & KEYFRAME != 0;
            }
        }
        if self.parts.len() != count || self.parts[index].is_some() {
            return Assembled::Nothing; // a duplicate, or a count that changed mid-image
        }
        self.parts[index] = Some(p[FRAG_HEADER..].to_vec());
        self.missing -= 1;
        if self.missing > 0 {
            return Assembled::Nothing;
        }
        if !self.synced && !self.key {
            return self.need_key();
        }
        let data: Vec<u8> = self.parts.iter().flatten().flatten().copied().collect();
        let Ok(Some(yuv)) = self.decoder.decode(&data) else {
            self.synced = false;
            return self.need_key();
        };
        self.synced = true;
        let (w, h) = yuv.dimensions();
        let mut rgba = vec![0; w * h * 4];
        yuv.write_rgba8(&mut rgba);
        Assembled::Picture(Picture {
            width: w as u32,
            height: h as u32,
            rgba,
            seq: next_seq(),
        })
    }

    fn need_key(&mut self) -> Assembled {
        if self
            .last_request
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            return Assembled::Nothing;
        }
        self.last_request = Some(Instant::now());
        Assembled::NeedKey
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A moving test card: gradients and sharp stripes, like a screen with text.
    fn card(w: u32, h: u32, t: u32) -> Vec<u8> {
        let mut px = vec![0; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                px[i] = ((x + t * 4) % 256) as u8;
                px[i + 1] = (y % 256) as u8;
                px[i + 2] = if (x / 8 + y / 12) % 7 == 0 { 255 } else { 40 };
                px[i + 3] = 255;
            }
        }
        px
    }

    /// Encodes until `n` images went out (the encoder skips some to keep to its bitrate, as it
    /// would live): each image's packets.
    fn send(enc: &mut Encoder, n: usize) -> Vec<Vec<Vec<u8>>> {
        let mut images = vec![];
        for t in 0.. {
            if images.len() == n {
                break;
            }
            enc.next_at = Instant::now(); // no waiting for the frame rate in tests
            let mut packets = vec![];
            enc.push(&card(1280, 720, t), 1280, 720, |p| packets.push(p.to_vec()));
            if !packets.is_empty() {
                images.push(packets);
            }
        }
        images
    }

    /// The encoder keeps to its bitrate, even on images that change completely each time: a
    /// screen share must not flood the player's connection during a game.
    #[test]
    fn bitrate_is_kept() {
        let q = Quality::CAMERA;
        let mut enc = Encoder::new(Kind::Camera, q).unwrap();
        let mut bytes = 0;
        for t in 0..q.fps * 3 {
            enc.next_at = Instant::now();
            enc.push(&card(1280, 720, t * 50), 1280, 720, |p| bytes += p.len());
        }
        let bps = bytes as u32 * 8 / 3; // measured: +8% on target, +33% without frame skipping
        assert!(
            bps < q.bitrate() * 6 / 5,
            "{bps} bit/s for a {} target",
            q.bitrate()
        );
    }

    #[test]
    fn video_goes_through_at_the_chosen_size() {
        let q = Quality {
            width: 640,
            height: 480,
            fps: 30,
        };
        let mut enc = Encoder::new(Kind::Screen, q).unwrap();
        let mut asm = Assembler::new().unwrap();
        let mut shown = 0;
        for packets in send(&mut enc, 10) {
            assert!(packets.iter().all(|p| p.len() <= FRAG_HEADER + CHUNK));
            for p in &packets {
                let Some(Payload::Fragment(Kind::Screen, false, p)) = parse(p) else {
                    panic!("not a screen fragment")
                };
                if let Assembled::Picture(pic) = asm.push(p) {
                    // 16:9 inside 640×480: 640×360, proportions kept.
                    assert_eq!((pic.width, pic.height), (640, 360));
                    shown += 1;
                }
            }
        }
        assert_eq!(shown, 10);
    }

    /// A lost piece: nothing more is shown, a complete image is asked for (once), and pictures
    /// come back with it. Shown garbage would be the bug.
    #[test]
    fn lost_piece_asks_for_a_complete_image() {
        let mut enc = Encoder::new(Kind::Camera, Quality::CAMERA).unwrap();
        let mut asm = Assembler::new().unwrap();
        let feed = |asm: &mut Assembler, packets: &[Vec<u8>]| {
            let mut out = (0, 0);
            for p in packets {
                match asm.push(p) {
                    Assembled::Picture(_) => out.0 += 1,
                    Assembled::NeedKey => out.1 += 1,
                    Assembled::Nothing => {}
                }
            }
            out
        };
        let images = send(&mut enc, 6);
        assert_eq!(feed(&mut asm, &images[0]), (1, 0)); // the first image is a keyframe
        assert_eq!(feed(&mut asm, &images[1]), (1, 0));
        // Image 2 loses its first piece; 3 and 4 depend on it: nothing shown, one request.
        let (pictures, requests) =
            [&images[2][1..], &images[3], &images[4]]
                .iter()
                .fold((0, 0), |acc, i| {
                    let r = feed(&mut asm, i);
                    (acc.0 + r.0, acc.1 + r.1)
                });
        assert_eq!((pictures, requests), (0, 1));
        // The sender heard it: its next image is complete, and pictures come back.
        enc.last_key = Instant::now() - Duration::from_secs(1); // the last forced one is long gone
        enc.want_keyframe();
        let next = send(&mut enc, 1);
        assert_eq!(feed(&mut asm, &next[0]), (1, 0));
    }

    /// Down a step on two losses close together or a growing round trip (at most every 3 s),
    /// back up a step after 10 s clean. One loss alone (a viewer joining) changes nothing.
    #[test]
    fn quality_follows_the_network() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut a = Adapt::new(t0);
        assert_eq!(a.update(t0, 0, Some(40)), None);
        assert_eq!(a.update(at(1), 1, Some(40)), None);
        assert_eq!(a.update(at(3), 2, Some(40)), Some(1));
        assert_eq!(a.update(at(4), 0, Some(300)), None); // too soon after the last step
        assert_eq!(a.update(at(6), 0, Some(300)), Some(2)); // the upload is filling up
        assert_eq!(a.update(at(10), 0, Some(45)), None);
        assert_eq!(a.update(at(16), 0, Some(45)), Some(1)); // 10 s clean
        assert_eq!(a.update(at(26), 0, Some(45)), Some(0));
        assert_eq!(a.update(at(40), 0, Some(45)), None);
    }

    /// A lower level sends smaller images at the same frame rate, and they decode at once.
    #[test]
    fn lower_level_keeps_the_frame_rate() {
        let q = Quality { width: 1280, height: 720, fps: 30 };
        let mut enc = Encoder::new(Kind::Screen, q).unwrap();
        let mut asm = Assembler::new().unwrap();
        let sizes = |enc: &mut Encoder, asm: &mut Assembler| {
            let pictures = send(enc, 3).into_iter().flatten().filter_map(|p| match asm.push(&p) {
                Assembled::Picture(pic) => Some((pic.width, pic.height)),
                _ => None,
            });
            pictures.collect::<Vec<_>>()
        };
        assert_eq!(sizes(&mut enc, &mut asm), [(1280, 720); 3]);
        enc.set_level(3).unwrap();
        assert_eq!(sizes(&mut enc, &mut asm), [(568, 320); 3]);
        assert_eq!(enc.quality.fps, 30);
        enc.set_level(0).unwrap();
        assert_eq!(sizes(&mut enc, &mut asm), [(1280, 720); 3]);
    }

    /// Images ready unevenly show evenly, never before they are ready, about VIDEO_HOLD late.
    #[test]
    fn pacer_evens_out_images() {
        let t0 = Instant::now();
        let mut p = Pacer::default();
        let ready = [0, 33, 80, 100, 133, 166, 230, 233, 266].map(|ms| t0 + Duration::from_millis(ms));
        let shown: Vec<Instant> = ready.iter().map(|&r| p.show_at(r)).collect();
        for (s, r) in shown.iter().zip(&ready) {
            assert!(*s >= *r && *s - *r <= VIDEO_HOLD * 2);
        }
        for w in shown.windows(2) {
            let gap = (w[1] - w[0]).as_millis();
            assert!((25..=45).contains(&gap), "shown {gap} ms apart");
        }
    }

    /// A screen's light version: its own fragments, at most Quality::LIGHT, decoded like any.
    #[test]
    fn light_screen_is_small_and_apart() {
        let mut enc = Encoder::light().unwrap();
        let mut asm = Assembler::new().unwrap();
        let image = card(1920, 1080, 0);
        let mut pic = None;
        enc.push(&image, 1920, 1080, |p| {
            let Some(Payload::Fragment(Kind::Screen, true, p)) = parse(p) else { panic!("not light") };
            if let Assembled::Picture(p) = asm.push(p) {
                pic = Some((p.width, p.height));
            }
        });
        assert_eq!(pic, Some((960, 540)));
    }

    #[test]
    fn requests_and_bad_payloads() {
        let r = key_request([7; 8], Kind::Screen, false);
        assert!(matches!(
            parse(&r),
            Some(Payload::KeyRequest([7, 7, 7, 7, 7, 7, 7, 7], Kind::Screen, false))
        ));
        let r = key_request([7; 8], Kind::Screen, true);
        assert!(matches!(parse(&r), Some(Payload::KeyRequest(_, Kind::Screen, true))));
        assert!(matches!(parse(&light_wanted([3; 8])), Some(Payload::LightWanted([3, 3, 3, 3, 3, 3, 3, 3]))));
        assert!(parse(&[9; 20]).is_none());
        assert!(parse(&[CAMERA; 5]).is_none());
        // A piece index past its count is ignored, not a crash.
        let mut asm = Assembler::new().unwrap();
        let mut bad = [0u8; 20];
        bad[5..7].copy_from_slice(&9u16.to_be_bytes());
        bad[7..9].copy_from_slice(&2u16.to_be_bytes());
        assert!(matches!(asm.push(&bad), Assembled::Nothing));
    }

    /// The sharer stops and starts again, long into a video or seconds after starting one: the
    /// new images must show, not be taken for late pieces of the old video.
    #[test]
    fn restarted_video_shows_again() {
        let mut asm = Assembler::new().unwrap();
        let shown = |asm: &mut Assembler, images: Vec<Vec<Vec<u8>>>| {
            let pictures = images.iter().flatten().map(|p| asm.push(p));
            pictures
                .filter(|r| matches!(r, Assembled::Picture(_)))
                .count()
        };
        let mut first = Encoder::new(Kind::Camera, Quality::CAMERA).unwrap();
        first.frame = 500; // long into the first video
        assert_eq!(shown(&mut asm, send(&mut first, 3)), 3);
        let mut again = Encoder::new(Kind::Camera, Quality::CAMERA).unwrap();
        assert_eq!(shown(&mut asm, send(&mut again, 3)), 3);
        // Seconds after starting one: a new encoder from 0 again had its first images (the
        // keyframe too) taken for late ones of the old video.
        let mut asm = Assembler::new().unwrap();
        let mut short = Encoder::new(Kind::Camera, Quality::CAMERA).unwrap();
        short.frame = 0;
        assert_eq!(shown(&mut asm, send(&mut short, 10)), 10);
        let mut quick = Encoder::new(Kind::Camera, Quality::CAMERA).unwrap();
        assert_eq!(shown(&mut asm, send(&mut quick, 3)), 3);
    }

    /// Android tells a new image by this number: it must change even when the old picture's
    /// memory is reused for the new one.
    #[test]
    fn every_picture_has_its_own_number() {
        let make = || Picture {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
            seq: next_seq(),
        };
        let first = make().seq; // dropped at once: the next one may take its memory
        assert_ne!(make().seq, first);
    }

    #[test]
    fn sizes_keep_proportions_and_stay_even() {
        assert_eq!(fit(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit(1920, 1200, 1280, 720), (1152, 720));
        assert_eq!(fit(800, 600, 1920, 1080), (800, 600)); // never upscaled
        assert_eq!(fit(1001, 333, 640, 360), (640, 212));
        assert_eq!(fit(720, 1280, 640, 360), (360, 640)); // a portrait camera, not 202×360
        assert_eq!(fit(1080, 2400, 1280, 720), (576, 1280));
    }
}
