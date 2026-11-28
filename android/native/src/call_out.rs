//! The call's sound played as a call (AAudio usage VOICE_COMMUNICATION), not as media: its
//! volume is the call volume, apart from the game's sound and videos, and it goes where Android
//! sends calls, the communication device MainActivity picks (earpiece, loudspeaker, Bluetooth
//! headset in call mode…). cpal opens every stream as media: this device wraps one of cpal's
//! and opens the output itself, with AAudio's C API (the usage is API 28, the `ndk` crate only
//! offers it to apps that need 28 to start; sight starts from 26).

use cpal::{
    BufferSize, Data, DeviceDescription, DeviceId, Error, ErrorKind, FrameCount, InputCallbackInfo,
    OutputCallbackInfo, OutputStreamTimestamp, SampleFormat, StreamConfig, StreamInstant,
    SupportedStreamConfig, SupportedStreamConfigRange,
    platform::CustomDevice,
    traits::{DeviceTrait, StreamTrait},
};
use std::{
    ffi::{CStr, c_char, c_void},
    fmt,
    time::{Duration, Instant},
};

/// An output of cpal's AAudio host, played as a call.
pub fn call_output(dev: cpal::Device) -> cpal::Device {
    cpal::Device::from(CustomDevice::from_device(CallOut(dev)))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CallOut(cpal::Device);

impl fmt::Display for CallOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl DeviceTrait for CallOut {
    type SupportedInputConfigs = std::vec::IntoIter<SupportedStreamConfigRange>;
    type SupportedOutputConfigs = std::vec::IntoIter<SupportedStreamConfigRange>;
    type Stream = CallStream;

    fn description(&self) -> Result<DeviceDescription, Error> {
        self.0.description()
    }

    /// cpal's own id: the session tells the device in use from the others by it.
    fn id(&self) -> Result<DeviceId, Error> {
        self.0.id()
    }

    fn supported_input_configs(&self) -> Result<Self::SupportedInputConfigs, Error> {
        Err(Error::new(ErrorKind::UnsupportedOperation))
    }

    fn supported_output_configs(&self) -> Result<Self::SupportedOutputConfigs, Error> {
        Ok(self.0.supported_output_configs()?.collect::<Vec<_>>().into_iter())
    }

    fn default_input_config(&self) -> Result<SupportedStreamConfig, Error> {
        Err(Error::new(ErrorKind::UnsupportedOperation))
    }

    fn default_output_config(&self) -> Result<SupportedStreamConfig, Error> {
        self.0.default_output_config()
    }

    fn build_input_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        _: D,
        _: E,
        _: Option<Duration>,
    ) -> Result<CallStream, Error>
    where
        D: FnMut(&Data, &InputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        Err(Error::new(ErrorKind::UnsupportedOperation))
    }

    /// Like cpal's AAudio output, f32 only (the session opens nothing else), as a call.
    fn build_output_stream_raw<D, E>(
        &self,
        config: StreamConfig,
        format: SampleFormat,
        mut data_callback: D,
        mut error_callback: E,
        _: Option<Duration>,
    ) -> Result<CallStream, Error>
    where
        D: FnMut(&mut Data, &OutputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        if format != SampleFormat::F32 {
            return Err(Error::new(ErrorKind::UnsupportedConfig));
        }
        let channels = config.channels as usize;
        let start = Instant::now();
        let data: Box<DataFn> = Box::new(move |buf: *mut c_void, frames: i32| {
            let len = frames.max(0) as usize * channels;
            // Safety: AAudio hands `frames` frames of f32 to fill, valid during this call.
            let mut data = unsafe { Data::from_parts(buf.cast(), len, SampleFormat::F32) };
            let now = since(start);
            let ts = OutputStreamTimestamp { callback: now, playback: now };
            data_callback(&mut data, &OutputCallbackInfo::new(ts));
        });
        let error: Box<ErrorFn> = Box::new(move |code: i32| error_callback(error_of(code)));
        // Each its own allocation: AAudio may run them at once, on two threads.
        let (data, error) = (Box::into_raw(Box::new(data)), Box::into_raw(Box::new(error)));
        let mut stream = CallStream { stream: std::ptr::null_mut(), data, error, start };
        let id = self.0.id()?.id().parse::<i32>().unwrap_or(-1);
        // Safety: the builder lives until deleted below; the callbacks' data until the stream
        // closes (CallStream's drop, also on failure here).
        unsafe {
            let mut b = std::ptr::null_mut();
            check(AAudio_createStreamBuilder(&mut b))?;
            AAudioStreamBuilder_setDirection(b, AAUDIO_DIRECTION_OUTPUT);
            if id >= 0 {
                AAudioStreamBuilder_setDeviceId(b, id); // else wherever Android routes calls
            }
            AAudioStreamBuilder_setSampleRate(b, config.sample_rate as i32);
            AAudioStreamBuilder_setChannelCount(b, channels as i32);
            AAudioStreamBuilder_setFormat(b, AAUDIO_FORMAT_PCM_FLOAT);
            AAudioStreamBuilder_setPerformanceMode(b, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
            if let BufferSize::Fixed(n) = config.buffer_size {
                AAudioStreamBuilder_setFramesPerDataCallback(b, n as i32);
            }
            // API 28, looked up: on Android 8 the call plays as media, at the media volume.
            for (name, value) in [
                (c"AAudioStreamBuilder_setUsage", AAUDIO_USAGE_VOICE_COMMUNICATION),
                (c"AAudioStreamBuilder_setContentType", AAUDIO_CONTENT_TYPE_SPEECH),
            ] {
                let f = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
                if !f.is_null() {
                    std::mem::transmute::<*mut c_void, SetFn>(f)(b, value);
                }
            }
            AAudioStreamBuilder_setDataCallback(b, on_data, data.cast());
            AAudioStreamBuilder_setErrorCallback(b, on_error, error.cast());
            let opened = check(AAudioStreamBuilder_openStream(b, &mut stream.stream));
            AAudioStreamBuilder_delete(b);
            opened?;
        }
        Ok(stream)
    }
}

type DataFn = dyn FnMut(*mut c_void, i32) + Send;
type ErrorFn = dyn FnMut(i32) + Send;
type SetFn = unsafe extern "C" fn(*mut c_void, i32);

unsafe extern "C" fn on_data(_: *mut c_void, user: *mut c_void, buf: *mut c_void, frames: i32) -> i32 {
    // Safety: `user` is CallStream's `data`, freed only once the stream is closed.
    unsafe { (*user.cast::<Box<DataFn>>())(buf, frames) };
    AAUDIO_CALLBACK_RESULT_CONTINUE
}

unsafe extern "C" fn on_error(_: *mut c_void, user: *mut c_void, code: i32) {
    // Safety: as on_data, with `error`.
    unsafe { (*user.cast::<Box<ErrorFn>>())(code) };
}

fn error_of(code: i32) -> Error {
    // Safety: AAudio returns a static string for any code.
    let text = unsafe { CStr::from_ptr(AAudio_convertResultToText(code)) };
    let kind = match code {
        AAUDIO_ERROR_DISCONNECTED => ErrorKind::DeviceNotAvailable,
        _ => ErrorKind::BackendError,
    };
    Error::with_message(kind, text.to_string_lossy().into_owned())
}

fn check(code: i32) -> Result<(), Error> {
    if code < 0 { Err(error_of(code)) } else { Ok(()) }
}

fn since(start: Instant) -> StreamInstant {
    let t = start.elapsed();
    StreamInstant::new(t.as_secs(), t.subsec_nanos())
}

pub struct CallStream {
    stream: *mut c_void,
    data: *mut Box<DataFn>,
    error: *mut Box<ErrorFn>,
    start: Instant,
}

// Safety: AAudio's stream calls are thread-safe; the callbacks' data is only touched by AAudio
// until the stream is closed.
unsafe impl Send for CallStream {}
unsafe impl Sync for CallStream {}

impl StreamTrait for CallStream {
    fn play(&self) -> Result<(), Error> {
        check(unsafe { AAudioStream_requestStart(self.stream) })
    }

    fn pause(&self) -> Result<(), Error> {
        check(unsafe { AAudioStream_requestPause(self.stream) })
    }

    fn now(&self) -> StreamInstant {
        since(self.start)
    }

    fn buffer_size(&self) -> Result<FrameCount, Error> {
        Ok(unsafe { AAudioStream_getBufferSizeInFrames(self.stream) }.max(0) as FrameCount)
    }
}

impl Drop for CallStream {
    fn drop(&mut self) {
        // Safety: closed first, so no callback runs any more when their data is freed.
        unsafe {
            if !self.stream.is_null() {
                AAudioStream_requestStop(self.stream);
                AAudioStream_close(self.stream);
            }
            drop(Box::from_raw(self.data));
            drop(Box::from_raw(self.error));
        }
    }
}

const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
const AAUDIO_USAGE_VOICE_COMMUNICATION: i32 = 2;
const AAUDIO_CONTENT_TYPE_SPEECH: i32 = 1;
const AAUDIO_CALLBACK_RESULT_CONTINUE: i32 = 0;
const AAUDIO_ERROR_DISCONNECTED: i32 = -899;

type DataCallback = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, i32) -> i32;
type ErrorCallback = unsafe extern "C" fn(*mut c_void, *mut c_void, i32);

// AAudio as of API 26 (aaudio/AAudio.h); builders and streams as opaque pointers.
#[link(name = "aaudio")]
unsafe extern "C" {
    fn AAudio_createStreamBuilder(builder: *mut *mut c_void) -> i32;
    fn AAudio_convertResultToText(code: i32) -> *const c_char;
    fn AAudioStreamBuilder_setDirection(b: *mut c_void, direction: i32);
    fn AAudioStreamBuilder_setDeviceId(b: *mut c_void, id: i32);
    fn AAudioStreamBuilder_setSampleRate(b: *mut c_void, rate: i32);
    fn AAudioStreamBuilder_setChannelCount(b: *mut c_void, channels: i32);
    fn AAudioStreamBuilder_setFormat(b: *mut c_void, format: i32);
    fn AAudioStreamBuilder_setPerformanceMode(b: *mut c_void, mode: i32);
    fn AAudioStreamBuilder_setFramesPerDataCallback(b: *mut c_void, frames: i32);
    fn AAudioStreamBuilder_setDataCallback(b: *mut c_void, f: DataCallback, user: *mut c_void);
    fn AAudioStreamBuilder_setErrorCallback(b: *mut c_void, f: ErrorCallback, user: *mut c_void);
    fn AAudioStreamBuilder_openStream(b: *mut c_void, stream: *mut *mut c_void) -> i32;
    fn AAudioStreamBuilder_delete(b: *mut c_void) -> i32;
    fn AAudioStream_requestStart(s: *mut c_void) -> i32;
    fn AAudioStream_requestPause(s: *mut c_void) -> i32;
    fn AAudioStream_requestStop(s: *mut c_void) -> i32;
    fn AAudioStream_close(s: *mut c_void) -> i32;
    fn AAudioStream_getBufferSizeInFrames(s: *mut c_void) -> i32;
}
