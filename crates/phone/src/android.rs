//! For Kotlin: see `Core.kt` for the other side.

use std::{
    error::Error,
    path::Path,
    sync::{Arc, PoisonError},
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue},
    sys::{jboolean, jint, jlong, jstring},
};
use mdesk_core::Picture;
use serde_json::Value;

use crate::{Result, SCREEN, SOUND};

/// `Core.start(dir, name, downloads)`: does nothing when it already runs.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_start<'a>(
    mut env: JNIEnv<'a>,
    class: JClass<'a>,
    dir: JString<'a>,
    name: JString<'a>,
    downloads: JString<'a>,
) {
    let mut start = || -> Result<()> {
        let dir: String = env.get_string(&dir)?.into();
        let name: String = env.get_string(&name)?.into();
        let downloads: String = env.get_string(&downloads)?.into();
        let (vm, class) = (env.get_java_vm()?, env.new_global_ref(&class)?);
        let (screen_vm, screen_class) = (env.get_java_vm()?, class.clone());
        let (sound_vm, sound_class) = (env.get_java_vm()?, class.clone());
        let tell = move |event: &Value| {
            if let Err(e) = tell(&vm, &class, event) {
                eprintln!("the app did not hear an event: {e}");
            }
        };
        let show = move |picture: Option<&Picture>| {
            if let Err(e) = show(&screen_vm, &screen_class, picture) {
                eprintln!("the app did not get a picture: {e}");
            }
        };
        let hear = move |sound: &[u8]| {
            if let Err(e) = hear(&sound_vm, &sound_class, sound) {
                eprintln!("the app did not get a sound: {e}");
            }
        };
        crate::start(Path::new(&dir), name, downloads.into(), Arc::new(tell), show, hear)
    };
    if let Err(e) = start() {
        throw(&mut env, &*e);
    }
}

/// `Core.stop()`
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_stop<'a>(_env: JNIEnv<'a>, _class: JClass<'a>) {
    crate::stop();
}

/// `Core.call(command, args)`: waits for the answer, so never call it on the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_call<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    command: JString<'a>,
    args: JString<'a>,
) -> jstring {
    let mut call = || -> Result<jstring> {
        let command: String = env.get_string(&command)?.into();
        let args: String = env.get_string(&args)?.into();
        let answer = crate::call(&command, &args)?;
        Ok(env.new_string(answer.to_string())?.into_raw())
    };
    call().unwrap_or_else(|e| {
        throw(&mut env, &*e);
        std::ptr::null_mut()
    })
}

/// `Core.picture(data, width, height, key, time)`: sends a frame of this screen. Returns the
/// quality that the link takes now, in percent, 0 when a key picture is needed next, and -1 when nobody watches
/// any more.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_picture<'a>(
    env: JNIEnv<'a>,
    _class: JClass<'a>,
    data: JByteArray<'a>,
    width: jint,
    height: jint,
    key: jboolean,
    time: jlong,
) -> jint {
    let screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let (Some(screen), Ok(data)) = (&*screen, env.convert_byte_array(&data)) else { return -1 };
    let picture = Picture { width: width as u16, height: height as u16, key: key != 0, time: time as u64, data };
    screen.send(picture).map_or(-1, |sent| if sent { screen.percent().into() } else { 0 })
}

/// `Core.sound(data)`: sends what this phone plays. False when nobody hears it any more.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_sound<'a>(env: JNIEnv<'a>, _class: JClass<'a>, data: JByteArray<'a>) -> jboolean {
    let sound = SOUND.lock().unwrap_or_else(PoisonError::into_inner);
    let (Some(sound), Ok(data)) = (&*sound, env.convert_byte_array(&data)) else { return 0 };
    sound.send(data).is_ok().into()
}

/// `Core.qr(luma, stride, width, height)`: the text of a QR code in a camera picture, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_qr<'a>(
    env: JNIEnv<'a>,
    _class: JClass<'a>,
    luma: JByteArray<'a>,
    stride: jint,
    width: jint,
    height: jint,
) -> jstring {
    let found = env.convert_byte_array(&luma).ok().and_then(|l| read_qr(&l, stride as usize, width as usize, height as usize));
    found.and_then(|text| env.new_string(text).ok()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

fn read_qr(luma: &[u8], stride: usize, width: usize, height: usize) -> Option<String> {
    // The last row may be shorter than the others.
    let at = |x, y| luma.get(y * stride + x).copied().unwrap_or(255);
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(width, height, at);
    image.detect_grids().iter().find_map(|grid| grid.decode().ok()).map(|(_, text)| text)
}

/// Kotlin gets it as an exception with this message.
fn throw(env: &mut JNIEnv, e: &dyn Error) {
    if !env.exception_check().unwrap_or(true) {
        let _ = env.throw_new("java/lang/RuntimeException", e.to_string());
    }
}

fn tell(vm: &JavaVM, class: &GlobalRef, event: &Value) -> jni::errors::Result<()> {
    with_app(vm, class, |env, class| {
        let json = env.new_string(event.to_string())?;
        env.call_static_method(class, "onEvent", "(Ljava/lang/String;)V", &[JValue::Object(&json)]).map(drop)
    })
}

/// None when the computer's extra screen is gone.
fn show(vm: &JavaVM, class: &GlobalRef, picture: Option<&Picture>) -> jni::errors::Result<()> {
    with_app(vm, class, |env, class| {
        let data = picture.map_or(Ok(JObject::null()), |p| env.byte_array_from_slice(&p.data).map(JObject::from))?;
        let (width, height, key) = picture.map_or((0, 0, false), |p| (p.width, p.height, p.key));
        let args = [JValue::Object(&data), JValue::Int(width.into()), JValue::Int(height.into()), JValue::Bool(key.into())];
        env.call_static_method(class, "onPicture", "([BIIZ)V", &args).map(drop)
    })
}

fn hear(vm: &JavaVM, class: &GlobalRef, sound: &[u8]) -> jni::errors::Result<()> {
    with_app(vm, class, |env, class| {
        let data = env.byte_array_from_slice(sound)?;
        env.call_static_method(class, "onSound", "([B)V", &[JValue::Object(&data)]).map(drop)
    })
}

/// Calls Kotlin. Its exceptions end here.
fn with_app(
    vm: &JavaVM,
    class: &GlobalRef,
    call: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<()>,
) -> jni::errors::Result<()> {
    // Stays attached: only the runtime's two threads and the one for the mouse get here.
    let mut env = vm.attach_current_thread_permanently()?;
    env.with_local_frame(4, |env| {
        let called = call(env, <&JClass>::from(class.as_obj()));
        if called.is_err() && env.exception_check()? {
            env.exception_describe()?;
            env.exception_clear()?;
        }
        called
    })
}

#[cfg(test)]
mod tests {
    use super::read_qr;

    /// The same code that the desktop app shows, drawn into a camera picture with wider rows.
    #[test]
    fn reads_the_pairing_code() {
        let link = "https://192.168.43.121:47123/#482915";
        let code = qrcode::QrCode::new(link).unwrap();
        let (modules, width) = (code.to_colors(), code.width());
        let (dot, edge, stride, w, h) = (6, 80, 704, 640, 480);
        let mut luma = vec![230_u8; stride * h];
        for (i, _) in modules.iter().enumerate().filter(|(_, m)| **m == qrcode::Color::Dark) {
            for (dx, dy) in (0..dot * dot).map(|n| (n % dot, n / dot)) {
                luma[(edge + i / width * dot + dy) * stride + edge + i % width * dot + dx] = 30;
            }
        }
        assert_eq!(read_qr(&luma, stride, w, h).as_deref(), Some(link));
        assert_eq!(read_qr(&[200; 640 * 480], 640, 640, 480), None);
    }
}
