//! Pont JNI entre l'appli Android (`app.sight.Sight`) et `sight::Session`.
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
use sight::{
    AudioOut, Session, VideoOut,
    video::{Kind, Preview, Quality},
};

#[cfg(target_os = "android")]
mod call_out;
#[cfg(target_os = "android")]
use call_out::call_output;
/// Elsewhere (tests on the build machine): as is.
#[cfg(not(target_os = "android"))]
fn call_output(dev: cpal::Device) -> cpal::Device {
    dev
}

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
        sight::default_device(input)
    } else {
        cpal::default_host().device_by_id(&format!("aaudio:{id}").parse()?)
    };
    let dev = dev.ok_or("périphérique audio débranché")?;
    Ok(if input { dev } else { call_output(dev) })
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
pub extern "system" fn Java_app_sight_Sight_init<'l>(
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
pub extern "system" fn Java_app_sight_Sight_start<'l>(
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
pub extern "system" fn Java_app_sight_Sight_setMic<'l>(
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
pub extern "system" fn Java_app_sight_Sight_setOutput<'l>(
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
pub extern "system" fn Java_app_sight_Sight_stop(_: EnvUnowned, _: JClass) {
    *CAMERA.lock().unwrap() = None;
    *SCREEN.lock().unwrap() = None;
    *SESSION.lock().unwrap() = None;
}

/// Loudest mic RMS since the previous call.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_level(_: EnvUnowned, _: JClass) -> jfloat {
    session(|s| s.take_level()).unwrap_or(0.0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_talking(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.talking()).unwrap_or(false)
}

/// Players in the call, us included.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_players(_: EnvUnowned, _: JClass) -> jint {
    session(|s| s.players() as jint).unwrap_or(0)
}

/// The server stopped answering (new invite or unreachable): the call is over.
/// Rejoining after a network drop: the player count is meaningless meanwhile.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_reconnecting(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.reconnecting()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_lost(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.lost()).unwrap_or(false)
}

/// After a device failure the session moves to another device: its Android id (-1 = automatic),
/// or -2 if nothing changed. Call it at every poll.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_recover(
    _: EnvUnowned,
    _: JClass,
    input: jboolean,
) -> jint {
    session(|s| {
        let d = s.recover(input)?;
        if !input {
            let _ = s.set_output(&call_output(d.clone())); // opened by cpal as media: as a call again
        }
        Some(d)
    })
    .flatten()
    .and_then(|d| d.id().ok()?.id().parse().ok())
        .unwrap_or(-2)
}

/// One line per player, us first: 5 flags as '1'/'0' (talking, muted, deafened, me, poor
/// connection), the signal bars ('0' while measured, '1' poor to '3' good, Person::bars), the
/// connection in words (Person::quality), a tab, then the name (names never contain a tab or
/// line break: control characters are removed).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_people<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
) -> JString<'l> {
    let text = session(|s| {
        let rows: Vec<String> = s.people().iter().map(person_line).collect();
        rows.join("\n")
    })
    .unwrap_or_default();
    java_string(env, text)
}

/// One player's line of `people`, as MainActivity.showPeople reads it.
fn person_line(p: &sight::Person) -> String {
    let flag = |b: bool| if b { '1' } else { '0' };
    let flags = [p.talking, p.muted, p.deafened, p.me, p.poor()].map(flag);
    let bars = p.bars().unwrap_or(0);
    format!("{}{bars}{}\t{}", String::from_iter(flags), p.quality(), p.name)
}

/// The Java side reads 5 flags and the bars, the words up to the tab, the name after it: a change here
/// without the same change there throws on every poll of the call screen.
#[test]
fn person_lines_keep_their_format() {
    let p = sight::Person {
        name: "Léa (2)".into(),
        talking: true,
        muted: false,
        deafened: false,
        me: false,
        volume: 1.0,
        ping: Some(42),
        direct: false,
        loss: Some(8),
    };
    // flags 1,0,0,0,1 (talking, poor), 1 bar, the words, a tab, the name.
    assert_eq!(person_line(&p), "10001142 ms · relais · 8 % perdus\tLéa (2)");
    let unnamed = sight::Person { name: String::new(), ping: None, loss: None, ..p };
    assert_eq!(person_line(&unnamed), "100000\t");
}

/// Who in the call has another version, as a sentence; "" when all agree.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_versionWarning<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
) -> JString<'l> {
    java_string(env, session(|s| s.version_warning()).flatten().unwrap_or_default())
}

/// This build's version (sight::VERSION): the release tag, e.g. "v0.11.1".
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_version<'l>(env: EnvUnowned<'l>, _: JClass<'l>) -> JString<'l> {
    java_string(env, sight::VERSION.to_string())
}

fn java_string(mut env: EnvUnowned<'_>, text: String) -> JString<'_> {
    env.with_env(|env| -> Result<_, jni::errors::Error> { JString::from_str(env, text) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// Sends a chat message to the call.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_sendChat<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    text: JString<'l>,
) {
    let text = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(text.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    session(|s| s.send_chat(&text));
}

/// Every emoji reactions can use, by group (see sight::EMOJIS for the format).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_emojis<'l>(env: EnvUnowned<'l>, _: JClass<'l>) -> JString<'l> {
    java_string(env, sight::EMOJIS.to_string())
}

/// Answers message `to` (its index, see `chat`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_sendReply<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    to: jint,
    text: JString<'l>,
) {
    let text = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(text.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    session(|s| s.send_reply(to as u32, &text));
}

/// Puts `emoji` under message `to`, or takes it back.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_react<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    to: jint,
    emoji: JString<'l>,
) {
    let emoji = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(emoji.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    session(|s| s.react(to as u32, &emoji));
}

/// The chat's history is in: the messages that came before are not news (no notification).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_chatSynced(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.chat_synced()).unwrap_or(false)
}

/// Changes with every message, reaction and note: take `chat(0)` again then.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_chatVersion(_: EnvUnowned, _: JClass) -> jlong {
    session(|s| s.chat_version() as jlong).unwrap_or(0)
}

/// The chat from message `from` on, one line each (see `chat_line`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_chat<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    from: jint,
) -> JString<'l> {
    let text = session(|s| {
        let lines: Vec<String> = s.chat(from.max(0) as usize).iter().map(chat_line).collect();
        lines.join("\n")
    })
    .unwrap_or_default();
    java_string(env, text)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// One message of `chat`, 8 fields split by tabs: '1' if ours else '0'; the name ("" for a note
/// from sight); the text; its index (-1 for a note); '1' if it names us; what it answers ("" or
/// index, name, start, split by \x1f); its file ("" or id, size, name, split by \x1f); its
/// reactions, split by \x1e, each emoji, count, '1' if ours, names (", "), split by \x1f.
/// No field has a tab, a line break or those two: control characters are removed.
fn chat_line(l: &sight::ChatLine) -> String {
    let flag = |b: bool| if b { "1" } else { "0" };
    let reply = (l.reply.as_ref()).map(|(i, n, t)| format!("{i}\x1f{n}\x1f{t}")).unwrap_or_default();
    let file = (l.file.as_ref()).map(|f| format!("{}\x1f{}\x1f{}", hex(&f.id), f.size, f.name)).unwrap_or_default();
    let reactions: Vec<String> = (l.reactions.iter())
        .map(|r| format!("{}\x1f{}\x1f{}\x1f{}", r.emoji, r.names.len(), flag(r.mine), r.names.join(", ")))
        .collect();
    let index = l.index.map_or(-1, |i| i as i64);
    [flag(l.me), &l.name, &l.text, &index.to_string(), flag(l.mention), &reply, &file, &reactions.join("\x1e")].join("\t")
}

#[test]
fn chat_lines_keep_their_format() {
    let l = sight::ChatLine {
        name: "Tom".into(),
        text: "yo @Léa".into(),
        index: Some(3),
        reply: Some((1, "Léa".into(), "salut".into())),
        reactions: vec![sight::Reaction { emoji: "👍".into(), names: vec!["Léa".into(), "Zoé".into()], mine: true }],
        mention: true,
        ..Default::default()
    };
    assert_eq!(chat_line(&l), "0\tTom\tyo @Léa\t3\t1\t1\x1fLéa\x1fsalut\t\t👍\x1f2\x1f1\x1fLéa, Zoé");
    let note = sight::ChatLine { text: "x".into(), me: true, ..Default::default() };
    assert_eq!(chat_line(&note), "1\t\tx\t-1\t0\t\t\t");
}

/// Shares a file: `fd` is a file descriptor this takes over (ParcelFileDescriptor.detachFd),
/// `name` the name shown. "" if it goes, else why not.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_sendFile<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    fd: jint,
    name: JString<'l>,
) -> JString<'l> {
    let name = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(name.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    report(env, || {
        let file = owned_file(fd)?;
        session(|s| s.send_file(file, &name, None)).unwrap_or(Ok(())).map_err(Into::into)
    })
}

/// Fetches the file `id` (hex, from `chat`) of the chat into `fd`, taken over like sendFile's.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_fetchFile<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    id: JString<'l>,
    fd: jint,
) -> JString<'l> {
    let id = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(id.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    report(env, || {
        let file = owned_file(fd)?;
        session(|s| {
            let lines = s.chat(0);
            let f = (lines.iter().filter_map(|l| l.file.as_ref())).find(|f| hex(&f.id) == id);
            let f = f.ok_or("fichier introuvable dans le chat")?;
            s.fetch(f, file, None);
            Ok(())
        })
        .unwrap_or(Ok(()))
    })
}

/// Stops the transfer of file `id` (hex).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_cancelFile<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, id: JString<'l>) {
    let id = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(id.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    session(|s| {
        if let Some(t) = s.transfers().iter().find(|t| hex(&t.id) == id) {
            s.cancel(t.id);
        }
    });
}

/// Files sent and fetched, one line each, split by tabs: id (hex), '1' if ours being sent,
/// bytes done, size, "" while it goes on else "ok" or why it stopped, the name.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_transfers<'l>(env: EnvUnowned<'l>, _: JClass<'l>) -> JString<'l> {
    let text = session(|s| {
        let lines: Vec<String> = (s.transfers().iter())
            .map(|t| {
                let end = match &t.end {
                    None => String::new(),
                    Some(Ok(())) => "ok".into(),
                    Some(Err(e)) => e.replace(['\t', '\n'], " "),
                };
                let up = if t.up { '1' } else { '0' };
                format!("{}\t{up}\t{}\t{}\t{end}\t{}", hex(&t.id), t.done, t.size, t.name)
            })
            .collect();
        lines.join("\n")
    })
    .unwrap_or_default();
    java_string(env, text)
}

/// A file descriptor handed over by Java, as a File that closes it.
fn owned_file(fd: jint) -> Result<std::fs::File, Box<dyn Error>> {
    if fd < 0 {
        return Err("fichier illisible".into());
    }
    #[cfg(unix)]
    return Ok(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) });
    #[cfg(not(unix))]
    Err("fichiers : Android seulement".into())
}

/// False once hung up, including from the notification (CallService).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_inCall(_: EnvUnowned, _: JClass) -> jboolean {
    SESSION.lock().unwrap().is_some()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_muted(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.muted()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_deafened(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.deafened()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_setMuted(_: EnvUnowned, _: JClass, on: jboolean) {
    session(|s| s.set_muted(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_setDeafened(_: EnvUnowned, _: JClass, on: jboolean) {
    session(|s| s.set_deafened(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_setNoiseReduction(
    _: EnvUnowned,
    _: JClass,
    on: jboolean,
) {
    session(|s| s.set_noise_reduction(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_setEchoCancellation(
    _: EnvUnowned,
    _: JClass,
    on: jboolean,
) {
    session(|s| s.set_echo_cancellation(on));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_setThreshold(_: EnvUnowned, _: JClass, t: jfloat) {
    session(|s| s.set_threshold(t));
}

/// How loud the player named `name` plays for us: 0 to 2 (sight::MAX_VOLUME), 1 as sent.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_setVolume<'l>(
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
pub extern "system" fn Java_app_sight_Sight_cameraStart<'l>(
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
pub extern "system" fn Java_app_sight_Sight_cameraStop(_: EnvUnowned, _: JClass) {
    *CAMERA.lock().unwrap() = None;
}

/// One camera image (Android's YUV_420_888: three planes, strides as given), turned upright by
/// `rotation` degrees clockwise (the sensor's orientation).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_cameraFrame<'l>(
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
pub extern "system" fn Java_app_sight_Sight_screenStart<'l>(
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
pub extern "system" fn Java_app_sight_Sight_screenStop(_: EnvUnowned, _: JClass) {
    *SCREEN.lock().unwrap() = None;
}

/// One screen image, RGBA rows of `row_stride` bytes (ImageReader may pad them).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_screenFrame<'l>(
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
pub extern "system" fn Java_app_sight_Sight_screenSound<'l>(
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
pub extern "system" fn Java_app_sight_Sight_videos<'l>(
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

type Shown = (Kind, bool, String, Arc<sight::video::Picture>);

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

/// Copies the picture of `version` (from videos) straight into `bitmap` (ARGB_8888, its bytes in
/// RGBA order, the picture's size): one copy, where a buffer in between made two of every
/// image. False if it is gone or the bitmap does not fit.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sight_Sight_videoCopy<'l>(
    env: EnvUnowned<'l>,
    _: JClass<'l>,
    version: jlong,
    bitmap: JObject<'l>,
) -> jboolean {
    with_env(env, |env| {
        let found = pictures()
            .into_iter()
            .find(|(.., p)| p.seq as jlong == version);
        let Some((.., p)) = found else {
            return false;
        };
        copy_to_bitmap(env, &bitmap, &p).is_some()
    })
}

#[cfg(target_os = "android")]
#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

#[cfg(target_os = "android")]
#[link(name = "jnigraphics")]
unsafe extern "C" {
    fn AndroidBitmap_getInfo(env: *mut jni::sys::JNIEnv, bitmap: jni::sys::jobject, info: *mut BitmapInfo) -> i32;
    fn AndroidBitmap_lockPixels(env: *mut jni::sys::JNIEnv, bitmap: jni::sys::jobject, addr: *mut *mut std::ffi::c_void) -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut jni::sys::JNIEnv, bitmap: jni::sys::jobject) -> i32;
}

#[cfg(target_os = "android")]
fn copy_to_bitmap(env: &mut jni::Env, bitmap: &JObject, p: &sight::video::Picture) -> Option<()> {
    const RGBA_8888: i32 = 1; // ANDROID_BITMAP_FORMAT_RGBA_8888, what ARGB_8888 is in memory
    let (raw, obj) = (env.get_raw(), bitmap.as_raw());
    let mut info = BitmapInfo::default();
    // Safety: a live Bitmap passed by Java for this call; its pixels are written only between
    // lock and unlock, row by row within its stride.
    unsafe {
        let fits = AndroidBitmap_getInfo(raw, obj, &mut info) == 0
            && info.format == RGBA_8888
            && (info.width, info.height) == (p.width, p.height)
            && info.stride as usize >= p.width as usize * 4
            && p.rgba.len() == p.width as usize * p.height as usize * 4;
        if !fits {
            return None;
        }
        let mut addr = std::ptr::null_mut();
        if AndroidBitmap_lockPixels(raw, obj, &mut addr) != 0 || addr.is_null() {
            return None;
        }
        let row = p.width as usize * 4;
        for (y, line) in p.rgba.chunks_exact(row).enumerate() {
            let at = (addr as *mut u8).add(y * info.stride as usize);
            std::ptr::copy_nonoverlapping(line.as_ptr(), at, row);
        }
        AndroidBitmap_unlockPixels(raw, obj);
    }
    Some(())
}

/// Elsewhere (the host's `cargo check`): no Bitmap to write.
#[cfg(not(target_os = "android"))]
fn copy_to_bitmap(_: &mut jni::Env, _: &JObject, _: &sight::video::Picture) -> Option<()> {
    None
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
