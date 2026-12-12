//! The Rust side of mac.m.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr, slice,
    sync::{Mutex, PoisonError},
};

use core_graphics::geometry::CGRect;
use mdesk_core::{Picture, Screen, ScreenSender, SoundSender};

unsafe extern "C" {
    fn mdesk_extra_start(
        name: *const c_char,
        serial: u32,
        width: i32,
        height: i32,
        rate: i32,
        picture: unsafe extern "C" fn(*mut c_void, *const u8, usize, bool, u64) -> i32,
        ended: unsafe extern "C" fn(*mut c_void),
        sound: unsafe extern "C" fn(*mut c_void, *const u8, usize),
        to: *mut c_void,
        why: *mut *mut c_char,
    ) -> *mut c_void;
    fn mdesk_extra_warm();
    fn mdesk_extra_refresh(extra: *mut c_void);
    fn mdesk_extra_sound(extra: *mut c_void, on: bool) -> bool;
    fn mdesk_extra_bounds(extra: *mut c_void) -> CGRect;
    fn mdesk_extra_stop(extra: *mut c_void);
    fn free(text: *mut c_void);
}

/// Makes the first start quicker. Blocks for a second or more, once.
pub fn warm() {
    unsafe { mdesk_extra_warm() }
}

/// A screen that only exists on another device. Dropping it takes it away.
pub struct Extra {
    handle: *mut c_void,
    to: *mut To,
}

// mac.m works on a queue of its own, and `To` is only read.
unsafe impl Send for Extra {}

struct To {
    screen: ScreenSender,
    sound: Mutex<Option<SoundSender>>,
    size: (u16, u16),
    ended: Box<dyn Fn() + Send + Sync>,
}

impl Extra {
    /// Blocks for up to a few seconds. `ended` is called when the user stops it in the menu bar, or when
    /// the device is gone. It must not drop this.
    pub fn start(
        name: &str,
        serial: u32,
        size: (u16, u16),
        rate: u8,
        screen: ScreenSender,
        ended: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let name = CString::new(name.replace('\0', "")).unwrap_or_default();
        let to = Box::into_raw(Box::new(To { screen, sound: Mutex::default(), size, ended: Box::new(ended) }));
        let mut why = ptr::null_mut();
        unsafe {
            let (width, height) = (size.0.into(), size.1.into());
            let handle = mdesk_extra_start(name.as_ptr(), serial, width, height, rate.into(), picture, over, sound, to.cast(), &mut why);
            if handle.is_null() {
                drop(Box::from_raw(to));
                let problem = CStr::from_ptr(why).to_string_lossy().into_owned();
                free(why.cast());
                return Err(problem);
            }
            Ok(Self { handle, to })
        }
    }

    pub fn size(&self) -> (u16, u16) {
        unsafe { (*self.to).size }
    }

    /// Sends a key picture soon.
    pub fn refresh(&self) {
        unsafe { mdesk_extra_refresh(self.handle) }
    }

    pub fn has_sound(&self) -> bool {
        unsafe { &*self.to }.sound.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    /// The device plays what this Mac plays, which is quiet meanwhile. None gives the sound back.
    pub fn play_on(&self, sound: Option<SoundSender>) {
        let on = unsafe { mdesk_extra_sound(self.handle, sound.is_some()) };
        *unsafe { &*self.to }.sound.lock().unwrap_or_else(PoisonError::into_inner) = sound.filter(|_| on);
    }

    /// Where it is among the other screens.
    pub fn bounds(&self) -> Screen {
        let at = unsafe { mdesk_extra_bounds(self.handle) };
        Screen { x: at.origin.x, y: at.origin.y, width: at.size.width, height: at.size.height }
    }
}

impl Drop for Extra {
    fn drop(&mut self) {
        unsafe {
            mdesk_extra_stop(self.handle);
            drop(Box::from_raw(self.to));
        }
    }
}

unsafe extern "C" fn picture(to: *mut c_void, data: *const u8, size: usize, key: bool, time: u64) -> i32 {
    let (to, data) = unsafe { (&*to.cast::<To>(), slice::from_raw_parts(data, size)) };
    let (width, height) = to.size;
    match to.screen.send(Picture { width, height, key, time, data: data.to_vec() }) {
        Ok(true) => to.screen.percent().into(),
        Ok(false) => 0,
        Err(_) => {
            (to.ended)();
            100
        }
    }
}

unsafe extern "C" fn sound(to: *mut c_void, data: *const u8, size: usize) {
    let (to, data) = unsafe { (&*to.cast::<To>(), slice::from_raw_parts(data, size)) };
    if let Some(sound) = &*to.sound.lock().unwrap_or_else(PoisonError::into_inner) {
        // When the device is gone, its screen says so.
        let _ = sound.send(data.to_vec());
    }
}

unsafe extern "C" fn over(to: *mut c_void) {
    (unsafe { &*to.cast::<To>() }.ended)();
}
