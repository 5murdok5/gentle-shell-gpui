//! Spike (`GENTLE_SCREEN_BACKGROUND=1`, see `docs/spikes/background-screen-input.md`):
//! input that reaches a launched app's window without bringing the app
//! forward or moving the pointer. A left click goes through Accessibility
//! first (the control at the point: `AXPress`; a text field or area: focus
//! and caret there), else as mouse events posted to the app's process and
//! stamped with the window; text and keys are key events posted to the
//! process; a scroll moves the scroll bar of the scroll area at the point,
//! else a stamped move and wheel posted to the process. Nothing is posted
//! to the HID tap. What each op did goes to stderr as one JSON line, for
//! the spike's matrix. `GENTLE_SCREEN_BACKGROUND=post` skips Accessibility
//! to measure the posted events alone.

use std::ffi::c_void;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFRelease, CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::geometry::CGPoint;
use gentle_core::screen::{Button, Chord, Window};
use serde_json::{Value, json};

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
    fn CGEventCreateMouseEvent(source: EventRef, kind: u32, at: CGPoint, button: u32) -> EventRef;
    fn CGEventCreateKeyboardEvent(source: EventRef, key: u16, down: bool) -> EventRef;
    fn CGEventCreateScrollWheelEvent2(
        source: EventRef,
        unit: u32,
        count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> EventRef;
    fn CGEventSetLocation(event: EventRef, at: CGPoint);
    fn CGEventSetIntegerValueField(event: EventRef, field: u32, value: i64);
    fn CGEventSetFlags(event: EventRef, flags: u64);
    fn CGEventKeyboardSetUnicodeString(event: EventRef, len: usize, chars: *const u16);
    fn CGEventPostToPid(pid: i32, event: EventRef);
    fn CGEventSourceCreate(state: i32) -> EventRef;
}

/// Whether this run uses the background path: `1`, or `post` to skip
/// Accessibility and measure the posted events alone.
pub fn on() -> bool {
    std::env::var("GENTLE_SCREEN_BACKGROUND").is_ok_and(|v| v == "1" || v == "post")
}

fn posted_only() -> bool {
    std::env::var("GENTLE_SCREEN_BACKGROUND").is_ok_and(|v| v == "post")
}

/// One stderr line: what the op did, and the app's focused element after
/// it (role, text length, selection, line), the read-back a screenshot of
/// a background window can't always give.
fn report(w: &Window, what: Value) {
    std::thread::sleep(std::time::Duration::from_millis(150));
    let focused = Element::app(w.pid).get("AXFocusedUIElement").map(Element);
    let after = focused.map(|f| {
        json!({
            "role": f.role(),
            "len": f.text("AXValue").map(|v| v.chars().count()),
            "selected": f.get("AXSelectedTextRange").map(|r| format!("{r:?}")),
            "line": f.get("AXInsertionPointLineNumber").map(|n| format!("{n:?}")),
        })
    });
    eprintln!("{}", json!({ "background": what, "focused": after }));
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

    fn field(&self, field: u32, value: i64) -> &Self {
        // SAFETY: a live event this struct owns.
        unsafe { CGEventSetIntegerValueField(self.0, field, value) };
        self
    }

    /// The window the event is for, as the window server stamps a real
    /// one: without it AppKit gets a window-less event and no view acts.
    fn stamp(&self, w: &Window) -> &Self {
        // 40: target pid; 51: window number (undocumented); 91/92: the
        // window under the pointer (that can handle the event).
        self.field(40, i64::from(w.pid))
            .field(51, w.id as i64)
            .field(91, w.id as i64)
            .field(92, w.id as i64)
    }

    fn send(&self, w: &Window) {
        // SAFETY: a live event; posting doesn't take ownership.
        unsafe { CGEventPostToPid(w.pid as i32, self.0) };
        std::thread::sleep(std::time::Duration::from_millis(12));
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
        // SAFETY: a live element. A hung app must not hang the tool.
        unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 1.0) };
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

/// Roles whose press would act on a whole region, not a control: the walk
/// up from the element at the point stops there.
const CONTAINERS: [&str; 5] = [
    "AXWindow",
    "AXWebArea",
    "AXApplication",
    "AXScrollArea",
    "AXSplitGroup",
];
/// Controls a press actuates. Web content gives `AXPress` to any clickable
/// `AXGroup` too (VS Code's editor lines): pressing one reports success and
/// does nothing a click would (no focus, no caret), so those fall back.
const CONTROLS: [&str; 8] = [
    "AXButton",
    "AXRadioButton",
    "AXCheckBox",
    "AXLink",
    "AXMenuItem",
    "AXMenuButton",
    "AXPopUpButton",
    "AXDisclosureTriangle",
];
const TEXT_INPUTS: [&str; 4] = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];

/// The element of window `w` at `at`: the app's own hit-test when it lands
/// in `w`, else a walk down `w`'s tree. The hit-test follows the screen's
/// z-order, so where another app's window covers `w` it answers something
/// else (TextEdit: its AXMenuBar).
fn element_at(w: &Window, at: CGPoint) -> Result<(Element, &'static str), Value> {
    let app = Element::app(w.pid);
    // Chromium/Electron build their tree only for assistive apps; this asks
    // for it (other apps answer an error, ignored).
    app.set(
        "AXManualAccessibility",
        &CFBoolean::true_value().as_CFType(),
    );
    let direct = app.at(at);
    if let Ok(hit) = &direct
        && hit.in_window(w)
    {
        return Ok((hit.clone(), "hit-test"));
    }
    let missed = match &direct {
        Ok(hit) => json!({ "hit_test": hit.role() }),
        Err(code) => json!({ "hit_test_error": code }),
    };
    let window = app
        .elements("AXWindows")
        .into_iter()
        .find(|e| e.is_window(w))
        .ok_or_else(|| json!({ "missed": missed, "walk": "no AXWindow with this frame" }))?;
    // Depth first through the children under the point, the last drawn
    // (topmost) first: the first control or text input, else the deepest
    // element of the first branch. A full-window overlay (web content's
    // notification layer) contains every point, so one branch isn't enough.
    let mut stack = vec![(window, 0)];
    let (mut deepest, mut deepest_depth) = (None, -1);
    let mut visited = 0;
    while let Some((el, depth)) = stack.pop() {
        visited += 1;
        if visited > 4000 {
            break;
        }
        let r = el.role();
        if CONTROLS.contains(&r.as_str()) || TEXT_INPUTS.contains(&r.as_str()) {
            return Ok((el, "walk"));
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
        .map(|el| (el, "walk"))
        .ok_or_else(|| json!({ "missed": missed, "walk": "nothing under the point" }))
}

/// A left click through Accessibility: `Ok` with what was done, or `Err`
/// with what was found, for the posted fallback.
fn ax_click(w: &Window, at: CGPoint) -> Result<Value, Value> {
    let (hit, how) = element_at(w, at)?;
    let role = hit.role();
    let mut el = Some(hit.clone());
    for depth in 0..5 {
        let Some(e) = el else { break };
        let r = e.role();
        if CONTAINERS.contains(&r.as_str()) {
            break;
        }
        if CONTROLS.contains(&r.as_str()) && e.actions().iter().any(|a| a == "AXPress") {
            let code = e.perform("AXPress");
            if code == 0 {
                std::thread::sleep(std::time::Duration::from_millis(150));
                // A radio button or check box answers its state after the press.
                let value = e.get("AXValue").map(|v| format!("{v:?}"));
                return Ok(json!({
                    "path": "ax-press",
                    "found_by": how,
                    "hit": role,
                    "pressed": r,
                    "depth": depth,
                    "value_after": value,
                    "label": e.text("AXDescription").or_else(|| e.text("AXTitle")),
                }));
            }
            return Err(json!({ "hit": role, "press_error": code, "pressed": r }));
        }
        el = e.parent();
    }
    if TEXT_INPUTS.contains(&role.as_str()) && hit.settable("AXFocused") {
        let code = hit.set("AXFocused", &CFBoolean::true_value().as_CFType());
        if code != 0 {
            return Err(json!({ "hit": role, "focus_error": code }));
        }
        // The caret where the click was, as a click puts it: before the
        // character at the point (its range, collapsed).
        // SAFETY: a CGPoint for an AXValue of the point type.
        let point = unsafe {
            CFType::wrap_under_create_rule(AXValueCreate(AX_POINT, (&raw const at).cast()))
        };
        let caret = hit.param("AXRangeForPosition", &point).map(|range| {
            let mut r = core_foundation::base::CFRange::init(0, 0);
            // SAFETY: AXRangeForPosition answers a CFRange AXValue.
            unsafe { AXValueGetValue(range.as_CFTypeRef(), AX_RANGE, (&raw mut r).cast()) };
            r.length = 0;
            // SAFETY: a CFRange for an AXValue of the range type.
            let collapsed = unsafe {
                CFType::wrap_under_create_rule(AXValueCreate(AX_RANGE, (&raw const r).cast()))
            };
            hit.set("AXSelectedTextRange", &collapsed)
        });
        return Ok(json!({ "path": "ax-focus", "found_by": how, "hit": role, "caret": caret }));
    }
    Err(json!({ "hit": role, "found_by": how }))
}

pub fn click(w: &Window, x: f64, y: f64, button: Button, count: u8) -> Result<(), String> {
    let at = CGPoint::new(w.x + x, w.y + y);
    let mut found = Value::Null;
    if matches!(button, Button::Left) && count <= 1 && !posted_only() {
        match ax_click(w, at) {
            Ok(done) => {
                report(w, json!({ "op": "click", "ax": done }));
                return Ok(());
            }
            Err(why) => found = why,
        }
    }
    // (down, up, CGEventType numbers; CGMouseButton number)
    let (down, up, which) = match button {
        Button::Left => (1, 2, 0),
        Button::Right => (3, 4, 1),
        Button::Middle => (25, 26, 2),
    };
    for n in 1..=count.max(1) {
        for kind in [down, up] {
            // SAFETY: a NULL source is allowed; the Event owns the result.
            let event = Event::new(unsafe {
                CGEventCreateMouseEvent(std::ptr::null_mut(), kind, at, which)
            })?;
            event
                .stamp(w)
                // 1: click state (2 makes a double click); 3: button.
                .field(1, i64::from(n))
                .field(3, i64::from(which))
                .send(w);
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
    report(w, json!({ "op": "click", "path": "post-pid", "ax": found }));
    Ok(())
}

pub fn type_text(w: &Window, text: &str) -> Result<(), String> {
    let mut buf = [0u16; 2];
    for c in text.chars() {
        let units = c.encode_utf16(&mut buf);
        for down in [true, false] {
            // SAFETY: a NULL source is allowed; the Event owns the result.
            let event =
                Event::new(unsafe { CGEventCreateKeyboardEvent(std::ptr::null_mut(), 0, down) })?;
            // SAFETY: a live event and `units.len()` UTF-16 units.
            unsafe { CGEventKeyboardSetUnicodeString(event.0, units.len(), units.as_ptr()) };
            event.send(w);
        }
    }
    report(w, json!({ "op": "type", "path": "post-pid" }));
    Ok(())
}

pub fn key(w: &Window, chord: &Chord) -> Result<(), String> {
    let code =
        super::keycode(chord.key).ok_or_else(|| format!("no key for {:?} here", chord.key))?;
    let m = chord.modifiers;
    // kCGEventFlagMask{Command, Control, Alternate, Shift}.
    let mut flags = 0u64;
    let mut held: Vec<u16> = Vec::new();
    for (on, flag, key) in [
        (m.cmd, 0x0010_0000, 0x37),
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
    report(w, json!({ "op": "key", "path": "post-pid" }));
    Ok(())
}

fn key_event(w: &Window, key: u16, down: bool, flags: u64) -> Result<(), String> {
    // The HID state source, as the default path uses, so the event gets the
    // keyboard layout's characters as a typed key does (a NULL source's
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
/// its content. `Err` with what was found, for the posted fallback.
fn ax_scroll(w: &Window, at: CGPoint, dy: f64) -> Result<Value, Value> {
    let (hit, how) = element_at(w, at)?;
    let mut el = Some(hit);
    let area = loop {
        let Some(e) = el else {
            return Err(json!({ "found_by": how, "scroll_area": null }));
        };
        if e.role() == "AXScrollArea" {
            break e;
        }
        el = e.parent();
    };
    let bar = area
        .get("AXVerticalScrollBar")
        .map(Element)
        .ok_or_else(|| json!({ "found_by": how, "scroll_bar": null }))?;
    let number = |v: CFType| {
        v.downcast::<core_foundation::number::CFNumber>()
            .and_then(|n| n.to_f64())
    };
    let before = bar
        .get("AXValue")
        .and_then(number)
        .ok_or_else(|| json!({ "scroll_value": null }))?;
    let (.., visible) = area.frame().ok_or_else(|| json!({ "area_frame": null }))?;
    // The content: the area's child that isn't a scroll bar.
    let content = area
        .elements("AXChildren")
        .into_iter()
        .find(|c| c.role() != "AXScrollBar")
        .and_then(|c| c.frame())
        .map(|(.., h)| h)
        .ok_or_else(|| json!({ "content_frame": null }))?;
    let range = (content - visible).max(1.);
    let after = (before + dy / range).clamp(0., 1.);
    let code = bar.set(
        "AXValue",
        &core_foundation::number::CFNumber::from(after).as_CFType(),
    );
    if code != 0 {
        return Err(json!({ "set_error": code, "settable": bar.settable("AXValue") }));
    }
    let now = bar.get("AXValue").and_then(number);
    Ok(json!({ "path": "ax-scroll-bar", "found_by": how, "from": before, "to": now }))
}

pub fn scroll(w: &Window, x: f64, y: f64, dy: f64) -> Result<(), String> {
    let at = CGPoint::new(w.x + x, w.y + y);
    let found = if posted_only() {
        Value::Null
    } else {
        match ax_scroll(w, at, dy) {
            Ok(done) => {
                report(w, json!({ "op": "scroll", "ax": done }));
                return Ok(());
            }
            Err(why) => why,
        }
    };
    // The app learns where the pointer is (for it) before the wheel.
    // SAFETY: a NULL source is allowed; the Event owns the result.
    let moved = Event::new(unsafe { CGEventCreateMouseEvent(std::ptr::null_mut(), 5, at, 0) })?;
    moved.stamp(w).send(w);
    std::thread::sleep(std::time::Duration::from_millis(30));
    // SAFETY: a NULL source is allowed; the Event owns the result. Unit 0
    // is pixels; positive wheel values scroll up on macOS.
    let wheel = Event::new(unsafe {
        CGEventCreateScrollWheelEvent2(std::ptr::null_mut(), 0, 1, -(dy.round() as i32), 0, 0)
    })?;
    // SAFETY: a live event.
    unsafe { CGEventSetLocation(wheel.0, at) };
    wheel.stamp(w).send(w);
    report(
        w,
        json!({ "op": "scroll", "path": "post-pid", "ax": found }),
    );
    Ok(())
}
