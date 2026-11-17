//! Pont JNI entre l'appli Android (`app.voix.Voix`) et `voix::Session`.
//! Les périphériques sont désignés par leur id Android (`AudioDeviceInfo.getId()`),
//! -1 = automatique : Android route alors tout seul vers le casque branché.

use cpal::traits::{DeviceTrait, HostTrait};
use jni::{
    EnvUnowned,
    objects::{JClass, JObject, JString},
    sys::{jboolean, jfloat, jint},
};
use std::{
    error::Error,
    sync::{Mutex, Once},
};
use voix::Session;

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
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
