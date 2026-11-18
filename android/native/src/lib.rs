//! Pont JNI entre l'appli Android (`app.voix.Voix`) et `voix::Session`.
//! Les périphériques sont désignés par leur id Android (`AudioDeviceInfo.getId()`),
//! -1 = automatique : Android route alors tout seul vers le casque branché.

use cpal::traits::{DeviceTrait, HostTrait};
use jni::{
    EnvUnowned,
    objects::{JByteBuffer, JClass, JObject, JString},
    sys::{jboolean, jfloat, jint, jlong},
};
use std::{
    error::Error,
    sync::{Arc, Mutex, Once},
};
use voix::{
    AudioOut, Session, VideoOut,
    video::{Kind, Preview, Quality},
};

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// Our camera and our shared screen (with its sound) while we send them, and what they look like.
static CAMERA: Mutex<Option<(VideoOut, Preview)>> = Mutex::new(None);
static SCREEN: Mutex<Option<(VideoOut, Preview, Option<AudioOut>)>> = Mutex::new(None);
static CONTEXT: Once = Once::new();

fn session<T>(f: impl FnOnce(&mut Session) -> T) -> Option<T> {
    SESSION.lock().unwrap().as_mut().map(f)
}

fn device(id: jint, input: bool) -> Result<cpal::Device, Box<dyn Error>> {
    let dev = if id < 0 {
        voix::default_device(input)
    } else {
        cpal::default_host().device_by_id(&format!("aaudio:{id}").parse()?)
    };
    Ok(dev.ok_or("périphérique audio débranché")?)
}

/// "" on success, else the error, as a Java string.
fn report<'l>(env: EnvUnowned<'l>, r: impl FnOnce() -> Result<(), Box<dyn Error>>) -> JString<'l> {
    let mut env = env;
    env.with_env(|env| -> Result<_, jni::errors::Error> {
        JString::from_str(env, r().err().map(|e| e.to_string()).unwrap_or_default())
    })
    .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// At app start (again if Android recreates the activity in the same process): cpal reaches Android's AudioManager through this context.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_init<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    app: JObject<'l>,
) {
    env.with_env(|env| -> Result<_, jni::errors::Error> {
        let (vm, app) = (env.get_java_vm()?, env.new_global_ref(app)?);
        CONTEXT.call_once(|| unsafe {
            ndk_context::initialize_android_context(vm.get_raw().cast(), app.into_raw().cast())
        });
        Ok(())
    })
    .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// Blocks up to 5 s (handshake): call it off the UI thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_start<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    invite: JString<'l>,
    name: JString<'l>,
    threshold: jfloat,
    mic: jint,
    out: jint,
) -> JString<'l> {
    let (invite, name) = env
        .with_env(|_| -> Result<_, jni::errors::Error> {
            Ok((invite.to_string(), name.to_string()))
        })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    report(env, || {
        *SESSION.lock().unwrap() = None; // hang up a previous call first
        let s = Session::start(
            &invite,
            &name,
            &device(mic, true)?,
            &device(out, false)?,
            threshold,
        )?;
        *SESSION.lock().unwrap() = Some(s);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setMic<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    id: jint,
) -> JString<'l> {
    report(env, || {
        let d = device(id, true)?;
        session(|s| s.set_mic(&d)).unwrap_or(Ok(()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setOutput<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    id: jint,
) -> JString<'l> {
    report(env, || {
        let d = device(id, false)?;
        session(|s| s.set_output(&d)).unwrap_or(Ok(()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_stop(_: EnvUnowned, _: JClass) {
    *CAMERA.lock().unwrap() = None;
    *SCREEN.lock().unwrap() = None;
    *SESSION.lock().unwrap() = None;
}

/// Loudest mic RMS since the previous call.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_level(_: EnvUnowned, _: JClass) -> jfloat {
    session(|s| s.take_level()).unwrap_or(0.0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_talking(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.talking()).unwrap_or(false)
}

/// Players in the call, us included.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_players(_: EnvUnowned, _: JClass) -> jint {
    session(|s| s.players() as jint).unwrap_or(0)
}

/// The server stopped answering (new invite or unreachable): the call is over.
/// Rejoining after a network drop: the player count is meaningless meanwhile.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_reconnecting(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.reconnecting()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_lost(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.lost()).unwrap_or(false)
}

/// After a device failure the session moves to another device: its Android id (-1 = automatic),
/// or -2 if nothing changed. Call it at every poll.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_recover(
    _: EnvUnowned,
    _: JClass,
    input: jboolean,
) -> jint {
    session(|s| s.recover(input))
        .flatten()
        .and_then(|d| d.id().ok()?.id().parse().ok())
        .unwrap_or(-2)
}

/// One line per player, us first: 4 flags as '1'/'0' (talking, muted, deafened, me), then the
/// name (names never contain a line break: control characters are removed).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_people<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
) -> JString<'l> {
    let text = session(|s| {
        let flag = |b: bool| if b { '1' } else { '0' };
        let rows: Vec<String> = (s.people().into_iter())
            .map(|p| {
                let flags = [p.talking, p.muted, p.deafened, p.me].map(flag);
                format!("{}{}", String::from_iter(flags), p.name)
            })
            .collect();
        rows.join("\n")
    })
    .unwrap_or_default();
    env.with_env(|env| -> Result<_, jni::errors::Error> { JString::from_str(env, text) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// False once hung up, including from the notification (CallService).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_inCall(_: EnvUnowned, _: JClass) -> jboolean {
    SESSION.lock().unwrap().is_some()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_muted(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.muted()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_deafened(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.deafened()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setMuted(_: EnvUnowned, _: JClass, on: jboolean) {
    session(|s| s.set_muted(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setDeafened(_: EnvUnowned, _: JClass, on: jboolean) {
    session(|s| s.set_deafened(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setNoiseReduction(
    _: EnvUnowned,
    _: JClass,
    on: jboolean,
) {
    session(|s| s.set_noise_reduction(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setEchoCancellation(
    _: EnvUnowned,
    _: JClass,
    on: jboolean,
) {
    session(|s| s.set_echo_cancellation(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setThreshold(_: EnvUnowned, _: JClass, t: jfloat) {
    session(|s| s.set_threshold(t));
}

/// How loud the player named `name` plays for us: 0 to 2 (voix::MAX_VOLUME), 1 as sent.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setVolume<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    name: JString<'l>,
    volume: jfloat,
) {
    let name = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(name.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    session(|s| s.set_volume(&name, volume));
}

/// The bytes of a direct ByteBuffer (Java allocated it with allocateDirect).
fn buffer<'a>(env: &mut jni::Env, buf: &JByteBuffer) -> Option<&'a mut [u8]> {
    let ptr = env.get_direct_buffer_address(buf).ok()?;
    let len = env.get_direct_buffer_capacity(buf).ok()?;
    // Safety: a direct buffer's memory stays valid and unmoved while Java holds it, which it
    // does for the whole call.
    (!ptr.is_null()).then(|| unsafe { std::slice::from_raw_parts_mut(ptr, len) })
}

/// Runs `f` with the call's JNI environment; errors become a Java exception.
fn with_env<'l, T: Default>(mut env: EnvUnowned<'l>, f: impl FnOnce(&mut jni::Env) -> T) -> T {
    env.with_env(|env| -> Result<_, jni::errors::Error> { Ok(f(env)) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// Starts sending the camera; frames then come through cameraFrame. "" or the error.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_cameraStart<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
) -> JString<'l> {
    report(env, || {
        let out =
            session(|s| s.video_out(Kind::Camera, Quality::CAMERA)).ok_or("pas d'appel")??;
        let preview = out.preview();
        *CAMERA.lock().unwrap() = Some((out, preview));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_cameraStop(_: EnvUnowned, _: JClass) {
    *CAMERA.lock().unwrap() = None;
}

/// One camera image (Android's YUV_420_888: three planes, strides as given), turned upright by
/// `rotation` degrees clockwise (the sensor's orientation).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_cameraFrame<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    y: JByteBuffer<'l>,
    u: JByteBuffer<'l>,
    v: JByteBuffer<'l>,
    size: jlong,
    strides: jlong,
    rotation: jint,
) {
    with_env(env, |env| {
        let (Some(y), Some(u), Some(v)) = (buffer(env, &y), buffer(env, &u), buffer(env, &v))
        else {
            return;
        };
        // Packed by Java two to a long: width, height; then row stride, chroma row and pixel strides.
        let (w, h) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
        let (ys, uvs, uvp) = (
            (strides >> 32) as usize,
            ((strides >> 16) & 0xffff) as usize,
            (strides & 0xffff) as usize,
        );
        let image = Yuv {
            y,
            u,
            v,
            w,
            h,
            ys,
            uvs,
            uvp,
        };
        let (rgba, ow, oh) = image.to_rgba(rotation);
        if let Some((out, _)) = &mut *CAMERA.lock().unwrap() {
            out.push(&rgba, ow, oh);
        }
    })
}

/// Starts sharing the screen at most `width`×`height` and `fps` images/s, with its sound when
/// `sound`; images come through screenFrame, sound through screenSound. "" or the error.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_screenStart<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    width: jint,
    height: jint,
    fps: jint,
    sound: jboolean,
) -> JString<'l> {
    report(env, || {
        let quality = Quality {
            width: width.max(2) as u32,
            height: height.max(2) as u32,
            fps: fps.clamp(1, 60) as u32,
        };
        let (out, audio) = session(|s| -> Result<_, Box<dyn Error>> {
            Ok((
                s.video_out(Kind::Screen, quality)?,
                sound.then(|| s.screen_audio().ok()).flatten(),
            ))
        })
        .ok_or("pas d'appel")??;
        let preview = out.preview();
        *SCREEN.lock().unwrap() = Some((out, preview, audio));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_screenStop(_: EnvUnowned, _: JClass) {
    *SCREEN.lock().unwrap() = None;
}

/// One screen image, RGBA rows of `row_stride` bytes (ImageReader may pad them).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_screenFrame<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    pixels: JByteBuffer<'l>,
    width: jint,
    height: jint,
    row_stride: jint,
) {
    with_env(env, |env| {
        let Some(px) = buffer(env, &pixels) else {
            return;
        };
        let (w, h, stride) = (width as usize, height as usize, row_stride as usize);
        if stride < w * 4 || px.len() < stride * h.saturating_sub(1) + w * 4 {
            return;
        }
        let mut screen = SCREEN.lock().unwrap();
        // The screen changes up to its refresh rate (120 Hz in a game): copy only the images sent.
        let Some((out, _, _)) = screen.as_mut().filter(|(out, ..)| out.due()) else {
            return;
        };
        let rgba: Vec<u8> = (0..h)
            .flat_map(|r| &px[r * stride..r * stride + w * 4])
            .copied()
            .collect();
        out.push(&rgba, w as u32, h as u32);
    })
}

/// The screen's sound: `bytes` bytes of mono 32-bit float samples at 48 kHz.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_screenSound<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    samples: JByteBuffer<'l>,
    bytes: jint,
) {
    with_env(env, |env| {
        let Some(raw) = buffer(env, &samples) else {
            return;
        };
        let raw = &raw[..(bytes.max(0) as usize).min(raw.len())];
        let samples: Vec<f32> = (raw.as_chunks::<4>().0.iter())
            .map(|b| f32::from_ne_bytes(*b))
            .collect();
        if let Some((_, _, Some(audio))) = &mut *SCREEN.lock().unwrap() {
            audio.push(&samples, 1, 48_000);
        }
    })
}

/// The videos to show, ours first: one line each, "version|kind|me|width|height|name". kind is
/// c (camera) or s (screen); version changes with every new image (copy it with videoCopy).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_videos<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
) -> JString<'l> {
    let text: Vec<String> = pictures()
        .iter()
        .map(|(kind, me, name, p)| {
            let k = if *kind == Kind::Camera { 'c' } else { 's' };
            let version = p.seq as i64;
            format!(
                "{version}|{k}|{}|{}|{}|{name}",
                *me as u8, p.width, p.height
            )
        })
        .collect();
    let mut env = env;
    env.with_env(|env| -> Result<_, jni::errors::Error> { JString::from_str(env, text.join("\n")) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

type Shown = (Kind, bool, String, Arc<voix::video::Picture>);

/// Our previews, then the others' videos.
fn pictures() -> Vec<Shown> {
    let mut all: Vec<Shown> = vec![];
    let mine = |p: &Preview| p.lock().unwrap().clone();
    if let Some(p) = CAMERA.lock().unwrap().as_ref().and_then(|(_, p)| mine(p)) {
        all.push((Kind::Camera, true, String::new(), p));
    }
    if let Some(p) = SCREEN
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|(_, p, _)| mine(p))
    {
        all.push((Kind::Screen, true, String::new(), p));
    }
    let others = session(|s| s.video_feed().videos()).unwrap_or_default();
    all.extend(
        others
            .into_iter()
            .map(|v| (v.kind, false, v.name, v.picture)),
    );
    all
}

/// Copies the picture of `version` (from videos) into `dst` (RGBA, width×height×4 bytes, the
/// layout of an ARGB_8888 Bitmap). False if it is gone or `dst` has the wrong size.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_videoCopy<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    version: jlong,
    dst: JByteBuffer<'l>,
) -> jboolean {
    with_env(env, |env| {
        let Some(dst) = buffer(env, &dst) else {
            return false;
        };
        let found = pictures()
            .into_iter()
            .find(|(.., p)| p.seq as jlong == version);
        match found {
            Some((.., p)) if p.rgba.len() == dst.len() => {
                dst.copy_from_slice(&p.rgba);
                true
            }
            _ => false,
        }
    })
}

/// A camera image as Android gives it: YUV 4:2:0 planes with their strides.
struct Yuv<'a> {
    y: &'a [u8],
    u: &'a [u8],
    v: &'a [u8],
    w: usize,
    h: usize,
    /// Bytes per row of Y, of U and V, between two U (or V) samples.
    ys: usize,
    uvs: usize,
    uvp: usize,
}

impl Yuv<'_> {
    /// RGBA turned `rotation` degrees clockwise (0, 90, 180, 270), and its size.
    fn to_rgba(&self, rotation: i32) -> (Vec<u8>, u32, u32) {
        let (w, h) = (self.w, self.h);
        let turned = rotation == 90 || rotation == 270;
        let (ow, oh) = if turned { (h, w) } else { (w, h) };
        let mut out = vec![255; ow * oh * 4];
        for oy in 0..oh {
            for ox in 0..ow {
                let (sx, sy) = match rotation {
                    90 => (oy, h - 1 - ox),
                    180 => (w - 1 - ox, h - 1 - oy),
                    270 => (w - 1 - oy, ox),
                    _ => (ox, oy),
                };
                let at = |plane: &[u8], i: usize| plane.get(i).copied().unwrap_or(128) as f32;
                let y = at(self.y, sy * self.ys + sx);
                let c = (sy / 2) * self.uvs + (sx / 2) * self.uvp;
                let (u, v) = (at(self.u, c) - 128.0, at(self.v, c) - 128.0);
                // BT.601, as camera sensors deliver.
                let px = &mut out[(oy * ow + ox) * 4..][..3];
                px[0] = (y + 1.402 * v).clamp(0.0, 255.0) as u8;
                px[1] = (y - 0.344 * u - 0.714 * v).clamp(0.0, 255.0) as u8;
                px[2] = (y + 1.772 * u).clamp(0.0, 255.0) as u8;
            }
        }
        (out, ow as u32, oh as u32)
    }
}

/// A sensor mounted sideways (90°, as on most phones): the picture comes out upright, the
/// size swapped, the top-left source pixel at the top right.
#[test]
fn camera_images_are_turned_upright() {
    // 4×2 grey image, one bright pixel at the top left (x 0, y 0); chroma neutral.
    let mut y = vec![0u8; 8];
    y[0] = 255;
    let uv = vec![128u8; 4];
    let image = Yuv {
        y: &y,
        u: &uv,
        v: &uv,
        w: 4,
        h: 2,
        ys: 4,
        uvs: 2,
        uvp: 1,
    };
    let bright = |rgba: &[u8], w: u32| {
        let i = rgba.chunks(4).position(|p| p[0] > 200).unwrap() as u32;
        (i % w, i / w)
    };
    let (rgba, w, h) = image.to_rgba(90);
    assert_eq!((w, h), (2, 4));
    assert_eq!(bright(&rgba, w), (1, 0)); // top right
    let (rgba, w, h) = image.to_rgba(270);
    assert_eq!((w, h), (2, 4));
    assert_eq!(bright(&rgba, w), (0, 3)); // bottom left
    let (rgba, w, _) = image.to_rgba(0);
    assert_eq!(bright(&rgba, w), (0, 0));
    assert_eq!(&rgba[4..8], &[0, 0, 0, 255]); // grey stays grey: no colour cast
}
