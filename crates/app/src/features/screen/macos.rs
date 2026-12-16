//! `gentle-screen` on macOS: windows from the window server
//! (`CGWindowListCopyWindowInfo`), pictures from it too
//! (`CGWindowListCreateImage`, in points), input in the background when it
//! can (`macos_background.rs`), else as Quartz events posted at the
//! window's place after bringing its app forward. Coordinates are points.
//! Window titles and pictures need Screen
//! Recording permission, input needs Accessibility; both are granted to the
//! app the agent runs in (Gentle Shell), which macOS asks about once.

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_graphics::image::CGImage;
use core_graphics::window::{
    copy_window_info, create_image, kCGNullWindowID, kCGWindowBounds,
    kCGWindowImageBoundsIgnoreFraming, kCGWindowImageNominalResolution, kCGWindowIsOnscreen,
    kCGWindowLayer, kCGWindowListExcludeDesktopElements, kCGWindowListOptionIncludingWindow,
    kCGWindowListOptionOnScreenOnly, kCGWindowName, kCGWindowNumber, kCGWindowOwnerName,
    kCGWindowOwnerPID,
};
use gentle_core::screen::{Button, Chord, Key, Window, text_chunks};
use image::RgbImage;
use std::time::Duration;

#[path = "macos_background.rs"]
mod background;

pub use background::input as background;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> core_foundation::base::CFTypeRef;
    fn AXUIElementCopyAttributeValue(
        element: core_foundation::base::CFTypeRef,
        attribute: core_foundation::string::CFStringRef,
        value: *mut core_foundation::base::CFTypeRef,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(
        element: core_foundation::base::CFTypeRef,
        seconds: f32,
    ) -> i32;
}

/// Whether the app itself says it is the front app (its `AXFrontmost`,
/// answered by its own main thread once it has handled the activation).
/// `isActive` can read true earlier, and macOS drops a click on a window
/// of an app that isn't in front: the app never sees it, not even as a
/// click that brings it forward (measured with Calculator); keys sent then
/// went to the app before it. An app with no such attribute counts as in
/// front; one too busy to answer, as not yet.
fn frontmost(pid: u32) -> bool {
    // SAFETY: an owned AX element for the process, released on drop.
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid as i32)) };
    let mut value = std::ptr::null();
    // SAFETY: a live AX element and CF string; a busy app answers within
    // the timeout or not at all, and the value comes retained.
    let error = unsafe {
        AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 0.25);
        AXUIElementCopyAttributeValue(
            app.as_CFTypeRef(),
            CFString::new("AXFrontmost").as_concrete_TypeRef(),
            &mut value,
        )
    };
    // kAXErrorAttributeUnsupported, kAXErrorNotImplemented, kAXErrorNoValue.
    if matches!(error, -25205 | -25208 | -25212) {
        return true;
    }
    if error != 0 || value.is_null() {
        return false;
    }
    // SAFETY: on success the value is an owned CF object.
    let value = unsafe { CFType::wrap_under_create_rule(value) };
    value.downcast::<CFBoolean>().is_some_and(bool::from)
}

const LOST_FRONT: &str = "the launched app stopped being the front app before the click (another app came forward); nothing was clicked. Retry";
const LOST_DURING: &str = "the launched app stopped being the front app during the click (another app came forward); it may not have got the click. Look before retrying";

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut std::ffi::c_void,
        size: i32,
    ) -> i32;
}

/// `proc_pidinfo`'s `PROC_PIDT_SHORTBSDINFO` answer (`struct
/// proc_bsdshortinfo`, `<sys/proc_info.h>`).
#[repr(C)]
#[derive(Default)]
struct ShortBsdInfo {
    pid: u32,
    ppid: u32,
    pgid: u32,
    status: u32,
    comm: [u8; 16],
    flags: u32,
    uid: u32,
    gid: u32,
    ruid: u32,
    rgid: u32,
    svuid: u32,
    svgid: u32,
    rfu: u32,
}
const PROC_PIDT_SHORTBSDINFO: i32 = 13;

/// On-screen app windows (layer 0), frontmost first, as the window server
/// orders them.
pub fn windows() -> Result<Vec<Window>, String> {
    let list = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )
    .ok_or("the window server gave no window list")?;
    // SAFETY: the window list holds dictionaries.
    let list: CFArray<CFDictionary<CFString, CFType>> =
        unsafe { CFArray::wrap_under_get_rule(list.as_concrete_TypeRef()) };
    Ok(list.iter().filter_map(|info| describe(&info)).collect())
}

/// Window `id` as `windows` would list it, asking the window server for
/// that one window only; `None` when it isn't an on-screen app window.
pub fn window(id: u64) -> Result<Option<Window>, String> {
    let Ok(number) = u32::try_from(id) else {
        return Ok(None);
    };
    let list = copy_window_info(kCGWindowListOptionIncludingWindow, number)
        .ok_or("the window server gave no window list")?;
    // SAFETY: the window list holds dictionaries.
    let list: CFArray<CFDictionary<CFString, CFType>> =
        unsafe { CFArray::wrap_under_get_rule(list.as_concrete_TypeRef()) };
    Ok(list.iter().find_map(|info| {
        // SAFETY: the key is the window server's own constant.
        let onscreen = info
            .find(unsafe { CFString::wrap_under_get_rule(kCGWindowIsOnscreen) })
            .and_then(|v| v.downcast::<CFBoolean>())
            .is_some_and(bool::from);
        describe(&info).filter(|w| onscreen && w.id == id)
    }))
}

/// One window server entry as a `Window`, unless it isn't an app's window.
fn describe(info: &CFDictionary<CFString, CFType>) -> Option<Window> {
    // SAFETY: the keys are the window server's own constants.
    let key = |k| unsafe { CFString::wrap_under_get_rule(k) };
    let number = |k| {
        info.find(key(k))
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i64())
    };
    let text = |k| {
        info.find(key(k))
            .and_then(|v| v.downcast::<CFString>())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    if number(unsafe { kCGWindowLayer }) != Some(0) {
        return None;
    }
    let id = number(unsafe { kCGWindowNumber })?;
    let pid = number(unsafe { kCGWindowOwnerPID })?;
    let bounds = info
        .find(key(unsafe { kCGWindowBounds }))
        .and_then(|v| v.downcast::<CFDictionary>())?;
    // SAFETY: the bounds dictionary maps X, Y, Width, Height to numbers.
    let bounds: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_get_rule(bounds.as_concrete_TypeRef()) };
    let field = |name: &str| {
        bounds
            .find(CFString::new(name))
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_f64())
            .unwrap_or(0.)
    };
    let (width, height) = (field("Width"), field("Height"));
    // Menu-bar extras and invisible helpers come as tiny windows.
    if width < 40. || height < 40. {
        return None;
    }
    Some(Window {
        id: id as u64,
        pid: pid as u32,
        app: text(unsafe { kCGWindowOwnerName }),
        title: text(unsafe { kCGWindowName }),
        x: field("X"),
        y: field("Y"),
        width,
        height,
    })
}

/// The window alone (no shadow), one pixel per point: its pixels are
/// already the coordinates input takes.
pub fn capture_window(w: &Window) -> Result<RgbImage, String> {
    // CGRectNull: the window's own bounds.
    let null = CGRect::new(
        &CGPoint::new(f64::INFINITY, f64::INFINITY),
        &CGSize::new(0., 0.),
    );
    let id = u32::try_from(w.id).map_err(|_| "no such window".to_string())?;
    rgb(create_image(
        null,
        kCGWindowListOptionIncludingWindow,
        id,
        kCGWindowImageBoundsIgnoreFraming | kCGWindowImageNominalResolution,
    ))
}

/// The main display, one pixel per point.
pub fn capture_screen() -> Result<RgbImage, String> {
    rgb(create_image(
        CGDisplay::main().bounds(),
        kCGWindowListOptionOnScreenOnly,
        kCGNullWindowID,
        kCGWindowImageNominalResolution,
    ))
}

/// The window server's picture (32-bit BGRA) as RGB. Without Screen
/// Recording permission macOS answers with the desktop only, or nothing.
fn rgb(image: Option<CGImage>) -> Result<RgbImage, String> {
    let refused = || {
        "macOS gave no picture: allow Gentle Shell in System Settings › Privacy & Security › Screen & System Audio Recording".to_string()
    };
    let image = image.ok_or_else(refused)?;
    let (width, height, row) = (image.width(), image.height(), image.bytes_per_row());
    if width == 0 || height == 0 {
        return Err(refused());
    }
    if image.bits_per_pixel() != 32 || image.bits_per_component() != 8 {
        return Err(format!(
            "unexpected picture format ({} bits per pixel)",
            image.bits_per_pixel()
        ));
    }
    let data = image.data();
    let bytes = data.bytes();
    let mut pixels = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let line = bytes
            .get(y * row..y * row + width * 4)
            .ok_or("the picture is shorter than its size")?;
        for [b, g, r, _] in line.as_chunks::<4>().0 {
            pixels.extend_from_slice(&[*r, *g, *b]);
        }
    }
    RgbImage::from_raw(width as u32, height as u32, pixels)
        .ok_or_else(|| "bad picture size".to_string())
}

/// A process's parent, from the kernel (`proc_pidinfo`); no process spawned.
pub fn parent(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    let mut info = ShortBsdInfo::default();
    let size = size_of::<ShortBsdInfo>() as i32;
    // SAFETY: the buffer is a `proc_bsdshortinfo` of exactly `size` bytes.
    let read =
        unsafe { proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, (&raw mut info).cast(), size) };
    (read == size).then_some(info.ppid)
}

pub fn alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: `kill(pid, 0)` with `pid > 0` sends no signal; it only checks
    // whether the process exists and whether this user may signal it.
    let result = unsafe { kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied
}

/// Posting events needs Accessibility; asking also shows macOS's prompt.
pub fn input_ready() -> Result<(), String> {
    let options = CFDictionary::from_CFType_pairs(&[(
        CFString::new("AXTrustedCheckOptionPrompt"),
        CFBoolean::true_value(),
    )]);
    // SAFETY: a plain CF dictionary, as the call expects.
    if unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) } {
        Ok(())
    } else {
        Err("allow Gentle Shell in System Settings › Privacy & Security › Accessibility, then try again".into())
    }
}

/// Bring `w`'s app forward and, for input at `point`, wait until no other
/// app's window covers it there; `w` as it is then (a window manager may
/// have moved it).
pub fn focus(w: &Window, point: Option<(f64, f64)>) -> Result<Window, String> {
    use core_foundation::runloop::{CFRunLoop, kCFRunLoopDefaultMode};
    use objc2_app_kit::{
        NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
    };

    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(w.pid as i32)
        .ok_or("the window's app is gone")?;
    // The window server reorders the windows a few frames after the app
    // reads as active (about 30 ms here): a click before that lands on the
    // window that was over it, and the app never sees it. So input waits
    // until no other app's window covers the point (typing and keys go to
    // the active app wherever its window is). Windows of apps that aren't
    // regular (a window manager's focus border, an overlay) take no clicks
    // and stay over it, so they don't count. Every op also waits for the
    // app itself to say it's in front (`frontmost`).
    let regular = |pid: u32| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)
            .is_some_and(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
    };
    let in_front = || {
        if !frontmost(w.pid) {
            return None;
        }
        let Some(point) = point else {
            return Some(w.clone());
        };
        let list = windows().ok()?;
        // Only the windows above it matter: ask about their apps alone.
        let at = list.iter().position(|other| other.id == w.id)?;
        let list: Vec<Window> = list
            .into_iter()
            .take(at + 1)
            .filter(|other| other.pid == w.pid || regular(other.pid))
            .collect();
        gentle_core::screen::in_front(&list, w.id, point).cloned()
    };
    // Already active: activating again would make the next click only
    // bring its window forward in some apps.
    if app.isActive() {
        if let Some(now) = in_front() {
            return Ok(now);
        }
    } else {
        #[allow(deprecated)]
        app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
    // Activation is only a request. NSRunningApplication caches isActive
    // until the main run loop turns in a common mode. This CLI runs on the
    // main thread without an event loop, so run it briefly between checks
    // (up to a second, by the clock: each check also reads the window list
    // and asks the app; an app usually answers within tens of ms).
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while std::time::Instant::now() < deadline {
        // SAFETY: Core Foundation supplies the default run loop mode.
        CFRunLoop::run_in_mode(
            unsafe { kCFRunLoopDefaultMode },
            Duration::from_millis(5),
            false,
        );
        if app.isActive()
            && let Some(now) = in_front()
        {
            return Ok(now);
        }
    }
    Err(super::FOCUS_FAILED.into())
}

fn source() -> Result<CGEventSource, String> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| "couldn't make an input event".to_string())
}

fn post(event: Result<CGEvent, ()>) -> Result<(), String> {
    event
        .map_err(|()| "couldn't make an input event".to_string())?
        .post(CGEventTapLocation::HID);
    std::thread::sleep(GAP);
    Ok(())
}

/// After every event: macOS drops an event posted with no time after the
/// previous one (measured with TextEdit: text sent with no gap between key
/// events typed nothing, with 1 ms all of it; an Enter right after its
/// press was lost the same way). 12 ms before this.
const GAP: Duration = Duration::from_millis(4);
/// After the pointer arrives, before the press: apps miss a press that
/// comes with the pointer's arrival.
const ARRIVE: Duration = Duration::from_millis(25);
/// Between a press and its release, and between the clicks of a double
/// click: apps miss a release in the same instant as the press.
const HOLD: Duration = Duration::from_millis(15);
/// What one key event carries when typing text (the most
/// `CGEventKeyboardSetUnicodeString` takes).
const CHUNK: usize = 20;
/// Added to GAP between per-key events (`--per-key`): 12 ms per event in
/// all, as typing always paced them before.
const PER_KEY: Duration = Duration::from_millis(8);

pub fn click(w: &Window, x: f64, y: f64, button: Button, count: u8) -> Result<(), String> {
    let at = CGPoint::new(w.x + x, w.y + y);
    let (down, up, which) = match button {
        Button::Left => (
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGMouseButton::Left,
        ),
        Button::Right => (
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGMouseButton::Right,
        ),
        Button::Middle => (
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
            CGMouseButton::Center,
        ),
    };
    let source = source()?;
    post(CGEvent::new_mouse_event(
        source.clone(),
        CGEventType::MouseMoved,
        at,
        which,
    ))?;
    // A person takes tens of ms between these; an app given none loses the
    // click (see ARRIVE and HOLD).
    std::thread::sleep(ARRIVE);
    let press = |kind, n: u8| {
        let event = CGEvent::new_mouse_event(source.clone(), kind, at, which)
            .map_err(|()| "couldn't make an input event".to_string())?;
        // The click count makes the second of two a double click.
        event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, i64::from(n));
        post(Ok(event))
    };
    // Another app can take the front after `focus` (a window manager, a
    // person, an app that just opened a window): the click would vanish
    // while this answered `done`. Checked right before the press and after
    // the release.
    if !frontmost(w.pid) {
        return Err(LOST_FRONT.into());
    }
    for n in 1..=count.max(1) {
        if n > 1 {
            std::thread::sleep(HOLD);
        }
        press(down, n)?;
        std::thread::sleep(HOLD);
        press(up, n)?;
    }
    if !frontmost(w.pid) {
        return Err(LOST_DURING.into());
    }
    Ok(())
}

/// Text rides on key events, up to CHUNK UTF-16 units each. Apps that read
/// keys (not text) take only the first character of a longer string:
/// `per_key` sends one character per event for them, paced as before.
pub fn type_text(_w: &Window, text: &str, per_key: bool) -> Result<(), String> {
    let source = source()?;
    let chunks = text_chunks(text, if per_key { 1 } else { CHUNK });
    for chunk in chunks {
        let units: Vec<u16> = chunk.encode_utf16().collect();
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(source.clone(), 0, down)
                .map_err(|()| "couldn't make an input event".to_string())?;
            event.set_string_from_utf16_unchecked(&units);
            post(Ok(event))?;
            if per_key {
                std::thread::sleep(PER_KEY);
            }
        }
    }
    Ok(())
}

pub fn key(_w: &Window, chord: &Chord) -> Result<(), String> {
    let code = keycode(chord.key).ok_or_else(|| format!("no key for {:?} here", chord.key))?;
    let m = chord.modifiers;
    let mut flags = CGEventFlags::empty();
    let mut held: Vec<u16> = Vec::new();
    for (on, flag, key) in [
        (m.cmd, CGEventFlags::CGEventFlagCommand, 0x37),
        (m.ctrl, CGEventFlags::CGEventFlagControl, 0x3B),
        (m.alt, CGEventFlags::CGEventFlagAlternate, 0x3A),
        (m.shift, CGEventFlags::CGEventFlagShift, 0x38),
    ] {
        if on {
            flags |= flag;
            held.push(key);
            let event = CGEvent::new_keyboard_event(source()?, key, true)
                .map_err(|()| "couldn't make an input event".to_string())?;
            event.set_flags(flags);
            post(Ok(event))?;
        }
    }
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(source()?, code, down)
            .map_err(|()| "couldn't make an input event".to_string())?;
        event.set_flags(flags);
        post(Ok(event))?;
    }
    for key in held.into_iter().rev() {
        let event = CGEvent::new_keyboard_event(source()?, key, false)
            .map_err(|()| "couldn't make an input event".to_string())?;
        event.set_flags(CGEventFlags::empty());
        post(Ok(event))?;
    }
    Ok(())
}

pub fn scroll(w: &Window, x: f64, y: f64, dy: f64) -> Result<(), String> {
    post(CGEvent::new_mouse_event(
        source()?,
        CGEventType::MouseMoved,
        CGPoint::new(w.x + x, w.y + y),
        CGMouseButton::Left,
    ))?;
    // Positive wheel values scroll up on macOS.
    post(CGEvent::new_scroll_event(
        source()?,
        ScrollEventUnit::PIXEL,
        1,
        -(dy.round() as i32),
        0,
        0,
    ))
}

/// The virtual key code of `key` on an ANSI keyboard.
fn keycode(key: Key) -> Option<u16> {
    Some(match key {
        Key::Enter => 0x24,
        Key::Tab => 0x30,
        Key::Escape => 0x35,
        Key::Backspace => 0x33,
        Key::Delete => 0x75,
        Key::Space => 0x31,
        Key::Up => 0x7E,
        Key::Down => 0x7D,
        Key::Left => 0x7B,
        Key::Right => 0x7C,
        Key::Home => 0x73,
        Key::End => 0x77,
        Key::PageUp => 0x74,
        Key::PageDown => 0x79,
        Key::F(n) => *[
            0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F,
        ]
        .get(usize::from(n).checked_sub(1)?)?,
        Key::Char(c) => match c {
            'a' => 0x00,
            's' => 0x01,
            'd' => 0x02,
            'f' => 0x03,
            'h' => 0x04,
            'g' => 0x05,
            'z' => 0x06,
            'x' => 0x07,
            'c' => 0x08,
            'v' => 0x09,
            'b' => 0x0B,
            'q' => 0x0C,
            'w' => 0x0D,
            'e' => 0x0E,
            'r' => 0x0F,
            'y' => 0x10,
            't' => 0x11,
            '1' => 0x12,
            '2' => 0x13,
            '3' => 0x14,
            '4' => 0x15,
            '6' => 0x16,
            '5' => 0x17,
            '=' => 0x18,
            '9' => 0x19,
            '7' => 0x1A,
            '-' => 0x1B,
            '8' => 0x1C,
            '0' => 0x1D,
            ']' => 0x1E,
            'o' => 0x1F,
            'u' => 0x20,
            '[' => 0x21,
            'i' => 0x22,
            'p' => 0x23,
            'l' => 0x25,
            'j' => 0x26,
            '\'' => 0x27,
            'k' => 0x28,
            ';' => 0x29,
            '\\' => 0x2A,
            ',' => 0x2B,
            '/' => 0x2C,
            'n' => 0x2D,
            'm' => 0x2E,
            '.' => 0x2F,
            '`' => 0x32,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{alive, parent};

    #[test]
    fn parent_comes_from_the_kernel_for_any_process() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .expect("spawn /bin/sleep");
        assert_eq!(parent(child.id()), Some(std::process::id()));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(
            parent(std::process::id()),
            Some(std::os::unix::process::parent_id())
        );
        // launchd belongs to root: still readable, and the walk ends there.
        assert_eq!(parent(1), Some(0));
        assert_eq!(parent(u32::MAX), None);
    }

    #[test]
    fn alive_treats_current_and_other_user_process_as_alive() {
        assert!(alive(std::process::id()), "current process must be alive");
        assert!(
            alive(1),
            "PID 1 owned by another user (EPERM) must count as alive"
        );
        assert!(!alive(0), "PID 0 must not count as alive");
        assert!(!alive(u32::MAX), "overflowing PID must not count as alive");

        let mut child = std::process::Command::new("/usr/bin/true")
            .spawn()
            .expect("spawn /usr/bin/true");
        let dead_pid = child.id();
        let _ = child.wait();
        assert!(!alive(dead_pid), "reaped child PID must not be alive");
    }
}
