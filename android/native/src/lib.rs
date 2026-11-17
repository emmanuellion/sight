//! Pont JNI entre l'appli Android (`app.voix.Voix`) et `voix::Session`.
//! Les périphériques sont désignés par leur id Android (`AudioDeviceInfo.getId()`),
//! -1 = automatique : Android route alors tout seul vers le casque branché.

use cpal::traits::HostTrait;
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
    let host = cpal::default_host();
    let dev = if id < 0 && input {
        host.default_input_device()
    } else if id < 0 {
        host.default_output_device()
    } else {
        host.device_by_id(&format!("aaudio:{id}").parse()?)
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
    threshold: jfloat,
    mic: jint,
    out: jint,
) -> JString<'l> {
    let invite = env
        .with_env(|_| -> Result<_, jni::errors::Error> { Ok(invite.to_string()) })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    report(env, || {
        *SESSION.lock().unwrap() = None; // hang up a previous call first
        let s = Session::start(
            &invite,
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
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_lost(_: EnvUnowned, _: JClass) -> jboolean {
    session(|s| s.lost()).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_voix_Voix_setThreshold(_: EnvUnowned, _: JClass, t: jfloat) {
    session(|s| s.set_threshold(t));
}
