//! The Rust side of mac.m.

use std::ffi::{CStr, CString, c_char};

use mdesk_core::Notice;

unsafe extern "C" {
    fn mdesk_notes_start(on: unsafe extern "C" fn(*const c_char, *const c_char));
    fn mdesk_notes_show(
        id: *const c_char,
        app: *const c_char,
        title: *const c_char,
        body: *const c_char,
        logo: *const u8,
        size: usize,
        reply: bool,
    );
    fn mdesk_notes_gone(id: *const c_char);
}

pub fn start() {
    unsafe { mdesk_notes_start(answered) }
}

pub fn show(id: &str, n: &Notice) {
    let (id, app, title, body) = (text(id), text(&n.app), text(super::title(n)), text(&n.text));
    unsafe { mdesk_notes_show(id.as_ptr(), app.as_ptr(), title.as_ptr(), body.as_ptr(), n.icon.as_ptr(), n.icon.len(), n.reply) }
}

pub fn gone(id: &str) {
    unsafe { mdesk_notes_gone(text(id).as_ptr()) }
}

fn text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

unsafe extern "C" fn answered(id: *const c_char, text: *const c_char) {
    let read = |s: *const c_char| unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned();
    super::answered(&read(id), (!text.is_null()).then(|| read(text)));
}
