//! What the kernel knows about the input devices and rdev does not say: which
//! keys are down before a grab begins, and whether devices are still arriving.
//!
//! Linux only. Hooks on Windows and macOS leave the system's own idea of what is
//! down intact, and need no device to be opened.

use std::time::Duration;

pub use imp::Keyboards;

/// Wait until no key or mouse button is down.
///
/// A grab takes the device away from the display server, which then never
/// learns that a key held at that moment was let go, and repeats it for ever.
/// `held_up` is called if this takes long enough for the user to wonder.
///
/// Returns the devices it looked at, still open, so that looking again when the
/// grab has begun is quick: a key pressed while it looks would seem to have been
/// down before the one it looks for.
pub fn wait_until_released(held_up: impl FnOnce()) -> Keyboards {
    const WONDER: Duration = Duration::from_secs(1);
    const POLL: Duration = Duration::from_millis(20);
    let keyboards = Keyboards::open();
    let mut held_up = Some(held_up);
    let started = std::time::Instant::now();
    while keyboards.codes_down().any(blocks_grab) {
        if started.elapsed() >= WONDER {
            if let Some(held_up) = held_up.take() {
                held_up();
            }
        }
        std::thread::sleep(POLL);
    }
    keyboards
}

/// Wait `delay`, and longer while devices keep coming or going: one keyboard
/// can arrive as several devices, each a moment after the last.
pub fn wait_until_settled(delay: Duration) {
    const MOST: usize = 10;
    let mut before = imp::nodes();
    for _ in 0..MOST {
        std::thread::sleep(delay);
        let now = imp::nodes();
        if now == before {
            return;
        }
        before = now;
    }
}

impl Keyboards {
    /// The modifiers that are physically down, by rdev's names.
    #[cfg_attr(not(feature = "suppress"), allow(dead_code))]
    pub fn modifiers_down(&self) -> Vec<&'static str> {
        self.codes_down().filter_map(modifier_name).collect()
    }
}

/// Keys that repeat and mouse buttons that drag. Not the rest of the codes: a
/// finger resting on a touchpad is a "key" too.
fn blocks_grab(code: u16) -> bool {
    matches!(code, 1..=127 | 0x110..=0x117)
}

/// By code from `linux/input-event-codes.h`.
#[cfg_attr(not(feature = "suppress"), allow(dead_code))]
fn modifier_name(code: u16) -> Option<&'static str> {
    Some(match code {
        29 => "ControlLeft",
        97 => "ControlRight",
        42 => "ShiftLeft",
        54 => "ShiftRight",
        56 => "Alt",
        100 => "AltGr",
        125 => "MetaLeft",
        126 => "MetaRight",
        _ => return None,
    })
}

/// The codes set in the kernel's key bitmap.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn codes(bitmap: &[u8]) -> impl Iterator<Item = u16> + '_ {
    (0..bitmap.len() * 8)
        .filter(|code| bitmap[code / 8] & (1 << (code % 8)) != 0)
        .map(|code| code as u16)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::BTreeSet;
    use std::ffi::{c_int, c_ulong};
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::path::PathBuf;

    /// Room for every key code there is (`KEY_CNT` bits).
    const BITMAP: usize = 0x300 / 8;
    /// `EVIOCGKEY(BITMAP)`, which only C macros spell out.
    const GET_KEYS: c_ulong = 2 << 30 | (BITMAP as c_ulong) << 16 | 0x45 << 8 | 0x18;

    extern "C" {
        // std links libc already; naming the one function avoids a dependency.
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }

    pub fn nodes() -> BTreeSet<PathBuf> {
        let Ok(dir) = std::fs::read_dir("/dev/input") else {
            return BTreeSet::new();
        };
        dir.flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
            .map(|e| e.path())
            .collect()
    }

    /// The input devices, open for asking which keys are down.
    pub struct Keyboards(Vec<File>);

    impl Keyboards {
        /// A device that cannot be opened counts as idle: the grab will fail on
        /// it and say why.
        pub fn open() -> Self {
            let devices = nodes().into_iter();
            Self(devices.filter_map(|n| File::open(n).ok()).collect())
        }

        /// Every key down on any device.
        pub fn codes_down(&self) -> impl Iterator<Item = u16> {
            let mut all = BTreeSet::new();
            for device in &self.0 {
                let mut bitmap = [0_u8; BITMAP];
                // SAFETY: the request encodes the buffer's length, and the
                // kernel writes no more than that.
                let written = unsafe { ioctl(device.as_raw_fd(), GET_KEYS, bitmap.as_mut_ptr()) };
                if written >= 0 {
                    all.extend(super::codes(&bitmap));
                }
            }
            all.into_iter()
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn nodes() -> usize {
        0
    }

    pub struct Keyboards;

    impl Keyboards {
        pub fn open() -> Self {
            Self
        }

        pub fn codes_down(&self) -> impl Iterator<Item = u16> {
            std::iter::empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bitmap_is_read_as_the_kernel_writes_it() {
        let mut bitmap = [0_u8; 96];
        bitmap[29 / 8] |= 1 << (29 % 8);
        bitmap[0x110 / 8] |= 1 << (0x110 % 8);
        assert_eq!(codes(&bitmap).collect::<Vec<_>>(), [29, 0x110]);
    }

    #[test]
    fn keys_and_mouse_buttons_hold_a_grab_up_but_a_resting_finger_does_not() {
        const KEY_Z: u16 = 44;
        const BTN_LEFT: u16 = 0x110;
        const BTN_TOUCH: u16 = 0x14a;
        assert!(blocks_grab(KEY_Z) && blocks_grab(BTN_LEFT));
        assert!(!blocks_grab(BTN_TOUCH));
    }
}
