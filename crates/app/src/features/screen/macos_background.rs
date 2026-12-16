//! The background path on macOS (see `docs/spikes/background-screen-input.md`):
//! input that reaches a launched app's window without bringing the app
//! forward or moving the user's pointer. A single left click goes through
//! Accessibility (the control at the point: `AXPress`; a text field or
//! area: focus, and the caret at the point); text and keys without ⌘ are
//! key events posted to the app's process; a scroll moves the vertical
//! scroll bar of the scroll area at the point. Nothing is posted to the HID
//! tap. What this path can't do (posted mouse clicks and wheels, menu key
//! equivalents: none act in an app that isn't active) answers `false`, and
//! the caller takes the foreground path. Which route a click takes is
//! `gentle_core::screen::click_route`.

use std::ffi::c_void;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFRelease, CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::geometry::CGPoint;
use gentle_core::screen::{
    AxElement, Button, CLICK_DEPTH, Chord, ClickRoute, Op, Window, ax_action_sent, caret_at,
    click_route, is_control, is_text_input, keys_in_background, may_click_in_background,
    parse_keys, text_chunks,
};

type EventRef = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCopyElementAtPosition(app: CFTypeRef, x: f32, y: f32, out: *mut CFTypeRef)
    -> i32;
    fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFStringRef, out: *mut CFTypeRef) -> i32;
    fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementIsAttributeSettable(el: CFTypeRef, attr: CFStringRef, out: *mut u8) -> i32;
    fn AXUIElementCopyActionNames(el: CFTypeRef, out: *mut CFArrayRef) -> i32;
    fn AXUIElementPerformAction(el: CFTypeRef, action: CFStringRef) -> i32;
    fn AXUIElementSetMessagingTimeout(el: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementCopyParameterizedAttributeValue(
        el: CFTypeRef,
        attr: CFStringRef,
        param: CFTypeRef,
        out: *mut CFTypeRef,
    ) -> i32;
    fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> bool;
}

/// `kAXValueCGPointType`, `kAXValueCGSizeType`, `kAXValueCFRangeType`.
const AX_POINT: u32 = 1;
const AX_SIZE: u32 = 2;
const AX_RANGE: u32 = 4;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateKeyboardEvent(source: EventRef, key: u16, down: bool) -> EventRef;
    fn CGEventSetFlags(event: EventRef, flags: u64);
    fn CGEventKeyboardSetUnicodeString(event: EventRef, len: usize, chars: *const u16);
    fn CGEventPostToPid(pid: i32, event: EventRef);
    fn CGEventSourceCreate(state: i32) -> EventRef;
}

/// A Quartz event made here, posted to one process only.
struct Event(EventRef);

impl Event {
    fn new(event: EventRef) -> Result<Self, String> {
        if event.is_null() {
            Err("couldn't make an input event".into())
        } else {
            Ok(Self(event))
        }
    }

    fn send(&self, w: &Window) {
        // SAFETY: a live event; posting doesn't take ownership.
        unsafe { CGEventPostToPid(w.pid as i32, self.0) };
        // The foreground path's gap: an event with no time after the
        // previous one is dropped here too.
        std::thread::sleep(super::GAP);
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: created by a Create call, released once.
        unsafe { CFRelease(self.0 as CFTypeRef) };
    }
}

/// An Accessibility element of the target app.
#[derive(Clone)]
struct Element(CFType);

impl Element {
    fn app(pid: u32) -> Self {
        // SAFETY: a Create call; the CFType owns the reference.
        let app =
            unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid as i32)) };
        // SAFETY: a Create call and a live element. A hung app must not hang
        // the tool: on the system-wide element the timeout covers every
        // element this process asks, not only the application's.
        unsafe {
            let all = CFType::wrap_under_create_rule(AXUIElementCreateSystemWide());
            AXUIElementSetMessagingTimeout(all.as_CFTypeRef(), 1.0);
        }
        Self(app)
    }

    fn at(&self, at: CGPoint) -> Result<Self, i32> {
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a live element and an out pointer for a Copy result.
        let code = unsafe {
            AXUIElementCopyElementAtPosition(
                self.0.as_CFTypeRef(),
                at.x as f32,
                at.y as f32,
                &mut out,
            )
        };
        if code != 0 || out.is_null() {
            return Err(code);
        }
        // SAFETY: a Copy result, owned from here.
        Ok(Self(unsafe { CFType::wrap_under_create_rule(out) }))
    }

    fn get(&self, attr: &str) -> Option<CFType> {
        let mut out: CFTypeRef = std::ptr::null();
        let name = CFString::new(attr);
        // SAFETY: a live element and an out pointer for a Copy result.
        let code = unsafe {
            AXUIElementCopyAttributeValue(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                &mut out,
            )
        };
        // SAFETY: a Copy result, owned from here.
        (code == 0 && !out.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(out) })
    }

    fn text(&self, attr: &str) -> Option<String> {
        self.get(attr)?
            .downcast::<CFString>()
            .map(|s| s.to_string())
    }

    fn role(&self) -> String {
        self.text("AXRole").unwrap_or_default()
    }

    fn subrole(&self) -> String {
        self.text("AXSubrole").unwrap_or_default()
    }

    fn parent(&self) -> Option<Self> {
        self.get("AXParent").map(Self)
    }

    fn actions(&self) -> Vec<String> {
        let mut out: CFArrayRef = std::ptr::null();
        // SAFETY: a live element and an out pointer for a Copy result.
        let code = unsafe { AXUIElementCopyActionNames(self.0.as_CFTypeRef(), &mut out) };
        if code != 0 || out.is_null() {
            return Vec::new();
        }
        // SAFETY: a Copy result holding action-name strings.
        let names: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(out) };
        names.iter().map(|s| s.to_string()).collect()
    }

    fn perform(&self, action: &str) -> i32 {
        let name = CFString::new(action);
        // SAFETY: a live element and action name.
        unsafe { AXUIElementPerformAction(self.0.as_CFTypeRef(), name.as_concrete_TypeRef()) }
    }

    fn settable(&self, attr: &str) -> bool {
        let name = CFString::new(attr);
        let mut out = 0u8;
        // SAFETY: a live element and an out pointer.
        let code = unsafe {
            AXUIElementIsAttributeSettable(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                &mut out,
            )
        };
        code == 0 && out != 0
    }

    fn param(&self, attr: &str, param: &CFType) -> Option<CFType> {
        let mut out: CFTypeRef = std::ptr::null();
        let name = CFString::new(attr);
        // SAFETY: a live element, name and parameter; a Copy result.
        let code = unsafe {
            AXUIElementCopyParameterizedAttributeValue(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                param.as_CFTypeRef(),
                &mut out,
            )
        };
        // SAFETY: a Copy result, owned from here.
        (code == 0 && !out.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(out) })
    }

    /// An attribute holding a list of elements (AXChildren, AXWindows).
    fn elements(&self, attr: &str) -> Vec<Self> {
        self.get(attr)
            .and_then(|v| v.downcast::<CFArray>())
            .map(|list| {
                // SAFETY: these attributes hold AXUIElements.
                let list: CFArray<CFType> =
                    unsafe { CFArray::wrap_under_get_rule(list.as_concrete_TypeRef()) };
                list.iter().map(|e| Self(e.clone())).collect()
            })
            .unwrap_or_default()
    }

    /// Its frame on screen (x, y, width, height), top-left origin.
    fn frame(&self) -> Option<(f64, f64, f64, f64)> {
        let mut at = CGPoint::new(0., 0.);
        let mut size = core_graphics::geometry::CGSize::new(0., 0.);
        let (p, s) = (self.get("AXPosition")?, self.get("AXSize")?);
        // SAFETY: AXPosition/AXSize are AXValues of these types.
        let ok = unsafe {
            AXValueGetValue(p.as_CFTypeRef(), AX_POINT, (&raw mut at).cast())
                && AXValueGetValue(s.as_CFTypeRef(), AX_SIZE, (&raw mut size).cast())
        };
        ok.then_some((at.x, at.y, size.width, size.height))
    }

    fn contains(&self, at: CGPoint) -> bool {
        self.frame()
            .is_some_and(|(x, y, w, h)| (x..x + w).contains(&at.x) && (y..y + h).contains(&at.y))
    }

    /// Whether it has window `w`'s frame (the window server's and
    /// Accessibility's are the same points).
    fn is_window(&self, w: &Window) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 2.;
        self.frame().is_some_and(|(x, y, width, height)| {
            near(x, w.x) && near(y, w.y) && near(width, w.width) && near(height, w.height)
        })
    }

    /// Whether it sits in window `w`.
    fn in_window(&self, w: &Window) -> bool {
        self.get("AXWindow")
            .map(Self)
            .is_some_and(|win| win.is_window(w))
    }

    fn set(&self, attr: &str, value: &CFType) -> i32 {
        let name = CFString::new(attr);
        // SAFETY: a live element, attribute name and value.
        unsafe {
            AXUIElementSetAttributeValue(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            )
        }
    }
}

/// What an Accessibility attempt did.
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    /// Nothing under the point: worth asking a web app for its tree.
    Nothing,
    /// Found, but this path can't do it; nothing was sent.
    Foreground,
    /// An action or value was sent. An error doesn't prove it didn't run (a
    /// press that opens a menu or a slow handler times out after acting), so
    /// it is never sent again, here or in the foreground.
    Sent,
}

/// The outcome of sending an action or value that answered `code`
/// ([`ax_action_sent`]).
fn sent(code: i32) -> Outcome {
    if ax_action_sent(code) {
        Outcome::Sent
    } else {
        Outcome::Foreground
    }
}

/// Runs input `op` in window `w` without the foreground: `Ok(false)` when
/// this path can't (the caller takes the foreground one; nothing was sent).
pub fn input(w: &Window, op: &Op) -> Result<bool, String> {
    match op {
        Op::Click {
            x,
            y,
            button,
            count,
            ..
        } => Ok(may_click_in_background(*button, *count) && click(w, *x, *y)),
        Op::Type { text, per_key, .. } => type_text(w, text, *per_key).map(|()| true),
        Op::Key { keys, .. } => {
            let chords = parse_keys(keys)?;
            if !keys_in_background(&chords) {
                return Ok(false);
            }
            chords.iter().try_for_each(|c| key(w, c))?;
            Ok(true)
        }
        Op::Scroll {
            x: Some(x),
            y: Some(y),
            dy,
            ..
        } => Ok(scroll(w, *x, *y, *dy)),
        _ => Ok(false),
    }
}

/// `attempt`, and when it finds nothing under the point, once more after
/// asking the app to build its Accessibility tree: Chromium and Electron
/// build it only for assistive apps (`AXManualAccessibility`, which other
/// apps refuse). VS Code then switches to its screen-reader mode. Whether
/// something was sent.
fn with_web_tree(app: &Element, attempt: impl Fn() -> Outcome) -> bool {
    let mut outcome = attempt();
    if outcome == Outcome::Nothing {
        let asked = app.set(
            "AXManualAccessibility",
            &CFBoolean::true_value().as_CFType(),
        );
        if asked == 0 {
            outcome = attempt();
        }
    }
    outcome == Outcome::Sent
}

/// The element of window `w` at `at`: the app's own hit-test when it lands
/// in `w`, else a walk down `w`'s tree. The hit-test follows the screen's
/// z-order, so where another app's window covers `w` it answers something
/// else (TextEdit: its AXMenuBar).
fn element_at(app: &Element, w: &Window, at: CGPoint) -> Option<Element> {
    if let Ok(hit) = app.at(at)
        && hit.in_window(w)
    {
        return Some(hit);
    }
    let window = app
        .elements("AXWindows")
        .into_iter()
        .find(|e| e.is_window(w))?;
    walk(window, at)
}

/// Depth first from `from` through the children under `at`.
fn walk(from: Element, at: CGPoint) -> Option<Element> {
    // Depth first through the children under the point, the last drawn
    // (topmost) first: the first control or text input, else the deepest
    // element of the first branch. A full-window overlay (web content's
    // notification layer) contains every point, so one branch isn't enough.
    let mut stack = vec![(from, 0)];
    let (mut deepest, mut deepest_depth) = (None, -1);
    let mut visited = 0;
    while let Some((el, depth)) = stack.pop() {
        visited += 1;
        if visited > 4000 {
            break;
        }
        let role = el.role();
        if is_control(&role) || is_text_input(&role) {
            return Some(el);
        }
        let under: Vec<Element> = el
            .elements("AXChildren")
            .into_iter()
            .filter(|c| c.contains(at))
            .collect();
        if under.is_empty() && depth > deepest_depth {
            (deepest, deepest_depth) = (Some(el.clone()), depth);
        }
        // Pushed in drawing order, so the topmost pops first.
        stack.extend(under.into_iter().map(|c| (c, depth + 1)));
    }
    deepest
}

/// A single left click at `x`, `y` through Accessibility: whether it was
/// done (a control pressed, or a text input focused).
fn click(w: &Window, x: f64, y: f64) -> bool {
    let at = CGPoint::new(w.x + x, w.y + y);
    let app = Element::app(w.pid);
    with_web_tree(&app, || {
        let Some(hit) = element_at(&app, w, at) else {
            return Outcome::Nothing;
        };
        let mut chain = vec![hit];
        while chain.len() < CLICK_DEPTH {
            let Some(parent) = chain.last().and_then(Element::parent) else {
                break;
            };
            chain.push(parent);
        }
        let seen: Vec<AxElement> = chain
            .iter()
            .map(|e| AxElement {
                role: e.role(),
                subrole: e.subrole(),
                pressable: e.actions().iter().any(|a| a == "AXPress"),
                focusable: e.settable("AXFocused"),
            })
            .collect();
        match click_route(Button::Left, 1, &seen) {
            ClickRoute::Press(n) => sent(chain[n].perform("AXPress")),
            ClickRoute::Focus => focus_at(&chain[0], at),
            ClickRoute::Foreground => Outcome::Foreground,
        }
    })
}

/// Focus text input `el` and put the caret where a click at `at` would
/// (`caret_at`).
fn focus_at(el: &Element, at: CGPoint) -> Outcome {
    let focused = sent(el.set("AXFocused", &CFBoolean::true_value().as_CFType()));
    if focused != Outcome::Sent {
        return focused;
    }
    // SAFETY: a CGPoint for an AXValue of the point type.
    let point =
        unsafe { CFType::wrap_under_create_rule(AXValueCreate(AX_POINT, (&raw const at).cast())) };
    let length = el
        .get("AXNumberOfCharacters")
        .and_then(|n| n.downcast::<core_foundation::number::CFNumber>())
        .and_then(|n| n.to_i64());
    // A field that answers neither keeps its own caret, focused.
    if let (Some(range), Some(length)) = (el.param("AXRangeForPosition", &point), length) {
        let mut r = core_foundation::base::CFRange::init(0, 0);
        // SAFETY: AXRangeForPosition answers a CFRange AXValue.
        unsafe { AXValueGetValue(range.as_CFTypeRef(), AX_RANGE, (&raw mut r).cast()) };
        let caret = caret_at((r.location as i64, r.length as i64), length);
        let r = core_foundation::base::CFRange::init(caret as _, 0);
        // SAFETY: a CFRange for an AXValue of the range type.
        let collapsed = unsafe {
            CFType::wrap_under_create_rule(AXValueCreate(AX_RANGE, (&raw const r).cast()))
        };
        el.set("AXSelectedTextRange", &collapsed);
    }
    Outcome::Sent
}

/// As the foreground path types (`super::type_text`): up to `CHUNK` UTF-16
/// units per key event, or one character per event, paced, with `per_key`.
fn type_text(w: &Window, text: &str, per_key: bool) -> Result<(), String> {
    for chunk in text_chunks(text, if per_key { 1 } else { super::CHUNK }) {
        let units: Vec<u16> = chunk.encode_utf16().collect();
        for down in [true, false] {
            // SAFETY: a NULL source is allowed; the Event owns the result.
            let event =
                Event::new(unsafe { CGEventCreateKeyboardEvent(std::ptr::null_mut(), 0, down) })?;
            // SAFETY: a live event and `units.len()` UTF-16 units.
            unsafe { CGEventKeyboardSetUnicodeString(event.0, units.len(), units.as_ptr()) };
            event.send(w);
            if per_key {
                std::thread::sleep(super::PER_KEY);
            }
        }
    }
    Ok(())
}

fn key(w: &Window, chord: &Chord) -> Result<(), String> {
    let code =
        super::keycode(chord.key).ok_or_else(|| format!("no key for {:?} here", chord.key))?;
    let m = chord.modifiers;
    // kCGEventFlagMask{Control, Alternate, Shift}; ⌘ chords take the
    // foreground path (`keys_in_background`).
    let mut flags = 0u64;
    let mut held: Vec<u16> = Vec::new();
    for (on, flag, key) in [
        (m.ctrl, 0x0004_0000, 0x3B),
        (m.alt, 0x0008_0000, 0x3A),
        (m.shift, 0x0002_0000, 0x38),
    ] {
        if on {
            flags |= flag;
            held.push(key);
            key_event(w, key, true, flags)?;
        }
    }
    key_event(w, code, true, flags)?;
    key_event(w, code, false, flags)?;
    for key in held.into_iter().rev() {
        key_event(w, key, false, 0)?;
    }
    Ok(())
}

fn key_event(w: &Window, key: u16, down: bool, flags: u64) -> Result<(), String> {
    // The HID state source, as the foreground path uses, so the event gets
    // the keyboard layout's characters as a typed key does (a NULL source's
    // Return showed no newline in TextEdit at first; see the spike doc).
    // It's a CF object, owned (released) like an event.
    // SAFETY: 1 is kCGEventSourceStateHIDSystemState.
    let source = Event::new(unsafe { CGEventSourceCreate(1) })?;
    // SAFETY: a live source; the Event owns the result.
    let event = Event::new(unsafe { CGEventCreateKeyboardEvent(source.0, key, down) })?;
    // SAFETY: a live event.
    unsafe { CGEventSetFlags(event.0, flags) };
    event.send(w);
    Ok(())
}

/// A scroll through Accessibility: the scroll area at the point, its
/// vertical scroll bar's value (0 top, 1 bottom) moved by `dy` points of
/// its content. Whether it moved.
fn scroll(w: &Window, x: f64, y: f64, dy: f64) -> bool {
    let at = CGPoint::new(w.x + x, w.y + y);
    let app = Element::app(w.pid);
    with_web_tree(&app, || {
        let Some(hit) = element_at(&app, w, at) else {
            return Outcome::Nothing;
        };
        // The scroll area holding it, within the click chain's depth.
        let mut el = Some(hit);
        let mut area = None;
        for _ in 0..CLICK_DEPTH {
            let Some(e) = el else { break };
            if e.role() == "AXScrollArea" {
                area = Some(e);
                break;
            }
            el = e.parent();
        }
        let step = || {
            let area = area.as_ref()?;
            let bar = area.get("AXVerticalScrollBar").map(Element)?;
            let before = bar
                .get("AXValue")?
                .downcast::<core_foundation::number::CFNumber>()?
                .to_f64()?;
            let (.., visible) = area.frame()?;
            // The content: the area's child that isn't a scroll bar.
            let (.., content) = area
                .elements("AXChildren")
                .into_iter()
                .find(|c| c.role() != "AXScrollBar")?
                .frame()?;
            // A child no taller than the area isn't the document.
            (content > visible).then_some(())?;
            Some((bar, (before + dy / (content - visible)).clamp(0., 1.)))
        };
        match step() {
            Some((bar, after)) => {
                let value = core_foundation::number::CFNumber::from(after);
                sent(bar.set("AXValue", &value.as_CFType()))
            }
            None => Outcome::Foreground,
        }
    })
}
