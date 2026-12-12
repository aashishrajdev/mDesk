//! For Swift: see `mdesk.h` for the other side.

use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    ptr,
    sync::Arc,
};

use mdesk_core::Picture;
use serde_json::{Value, json};

use crate::Result;

/// # Safety
/// `text` is null, or text that ends with a zero.
unsafe fn read(text: *const c_char) -> Result<String> {
    if text.is_null() {
        return Err("no text".into());
    }
    Ok(unsafe { CStr::from_ptr(text) }.to_str()?.to_owned())
}

/// JSON has no zeros in it: they are escaped.
fn c_string(text: String) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// Starts the node. Null when it runs, else why it doesn't, which goes to `mdesk_free`. `on_event`
/// hears JSON on other threads, and has to copy it. So does `on_picture`, with a computer's extra screen:
/// H.264 with start codes, and null when it ends. `on_sound` gets what that computer plays, as
/// `SoundSender` has it.
///
/// # Safety
/// The texts end with a zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mdesk_start(
    dir: *const c_char,
    name: *const c_char,
    downloads: *const c_char,
    ipad: bool,
    on_event: extern "C" fn(*const c_char),
    on_picture: extern "C" fn(*const u8, usize, bool),
    on_sound: extern "C" fn(*const u8, usize),
) -> *mut c_char {
    #[cfg(target_os = "ios")]
    mdesk_core::IPAD.store(ipad, std::sync::atomic::Ordering::Relaxed);
    let _ = ipad;
    let start = || -> Result<()> {
        let (dir, name, downloads) = unsafe { (read(dir)?, read(name)?, read(downloads)?) };
        let tell = move |event: &Value| on_event(c_string(event.to_string()).as_ptr());
        let show = move |picture: Option<&Picture>| match picture {
            Some(p) => on_picture(p.data.as_ptr(), p.data.len(), p.key),
            None => on_picture(ptr::null(), 0, false),
        };
        let hear = move |sound: &[u8]| on_sound(sound.as_ptr(), sound.len());
        crate::start(Path::new(&dir), name, downloads.into(), Arc::new(tell), show, hear)
    };
    start().map_or_else(|e| c_string(e.to_string()).into_raw(), |()| ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "C" fn mdesk_stop() {
    crate::stop();
}

/// Waits for the answer, so never call it on the main thread: `{"ok": …}` or `{"error": "…"}`, which
/// goes to `mdesk_free`.
///
/// # Safety
/// The texts end with a zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mdesk_call(command: *const c_char, args: *const c_char) -> *mut c_char {
    let answer = unsafe { read(command).and_then(|command| crate::call(&command, &read(args)?)) };
    let json = answer.map_or_else(|e| json!({ "error": e.to_string() }), |ok| json!({ "ok": ok }));
    c_string(json.to_string()).into_raw()
}

/// # Safety
/// `text` came from one of the functions above, and is not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mdesk_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn ignore(_: *const c_char) {}
    extern "C" fn blind(_: *const u8, _: usize, _: bool) {}
    extern "C" fn deaf(_: *const u8, _: usize) {}

    /// The whole way in and out, the way Swift goes it.
    #[test]
    fn starts_answers_and_stops() {
        let ask = |command: &str, args: &str| unsafe {
            let (command, args) = (CString::new(command).unwrap(), CString::new(args).unwrap());
            let answer = mdesk_call(command.as_ptr(), args.as_ptr());
            let json: Value = serde_json::from_str(&read(answer).unwrap()).unwrap();
            mdesk_free(answer);
            json
        };
        assert_eq!(ask("devices", "{}"), json!({ "error": "mDesk is not running" }));

        let dir = std::env::temp_dir().join(format!("mdesk-phone-{}", std::process::id()));
        let text = CString::new(dir.to_str().unwrap()).unwrap();
        unsafe {
            assert!(mdesk_start(text.as_ptr(), c"Phone".as_ptr(), text.as_ptr(), false, ignore, blind, deaf).is_null());
            assert!(mdesk_start(text.as_ptr(), c"Phone".as_ptr(), text.as_ptr(), false, ignore, blind, deaf).is_null(), "twice is fine");
            assert!(!mdesk_start(ptr::null(), c"Phone".as_ptr(), text.as_ptr(), false, ignore, blind, deaf).is_null(), "no folder");
        }
        assert_eq!(ask("devices", "{}")["ok"]["name"], "Phone");
        let fp = "ab".repeat(32);
        let found = json!({ "txt": { "fp": fp, "name": "PC", "kind": "windows", "v": "3" }, "addrs": ["10.0.0.9", "10.0.0.2"], "port": 5 });
        assert_eq!(ask("found", &found.to_string()), json!({ "ok": null }));
        assert!(ask("devices", "{}")["ok"]["nearby"].as_array().unwrap().iter().any(|d| d["addr"] == "10.0.0.2:5"));
        assert_eq!(ask("service", "{}")["ok"]["txt"]["name"], "Phone");
        assert_eq!(ask("what", "{}"), json!({ "error": "unknown command what" }));
        mdesk_stop();
        assert!(ask("devices", "{}")["error"].is_string());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
