//! The in-app browser: a card that embeds the system's web view (WKWebView
//! on macOS, WebView2 on Windows, WebKitGTK on Linux), floating over the
//! window or docked in a column at its right. It shows Gentle Design's live
//! canvas and any other http(s) page, opened with `gentle-open`, `/web` or a
//! loopback URL printed by a tool. Pages an agent opens wait in the window's
//! instance tray (or open in the user's own browser when Configuration ›
//! Devices › Browser says so, see [`external`]); the native view (and its web
//! process) only exists while the card is shown. A lone floating card sits
//! at the bottom-right by default; multiple ones are tiled by the workspace.
//! Drag its header to move it, any edge or corner to resize it, or maximize
//! it; its dock button puts it in the column (the column's divider sets the
//! width), and later cards open the way the last one was left
//! ([`CardLayout`]). The canvas reloads itself as artboards change, so the
//! card shows the design in real time.
//!
//! The web view is a native view above everything GPUI draws, so it hides
//! while a screen covers the window. It stays up while the card is dragged:
//! AppKit keeps sending the drag to the view the mouse went down in.

use crate::shared::button::ActionButton;
use std::cell::Cell;
use std::rc::Rc;

use gentle_core::browser::{CardLayout, LAYOUT_KEY, Profile};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shared::floating::{self, CardState, DragKind, Mode};
use crate::shared::language;
use crate::shared::pane::{PaneId, PaneItem, PaneKind};
use crate::shared::ui;

pub mod automation;
pub mod cli;
pub mod external;
mod surface;
pub use surface::WebSurface;

/// The `browser` tool every agent loads (`gentle-browser.ts`), written into
/// the app's extensions folder with this executable's path in it.
pub fn install_extension() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let source = include_str!("gentle-browser.ts")
        .replace(
            "// __HOST_PATH__",
            include_str!("../../shared/host-path.ts"),
        )
        .replace(
            "__GENTLE_APP__",
            &serde_json::Value::from(exe.to_string_lossy()).to_string(),
        );
    let path = crate::shared::data_dir::app()?
        .join("extensions")
        .join("gentle-browser.ts");
    crate::features::genui::write_if_changed(&path, &source)?;
    Some(path)
}

/// What the profile chooser shows (in place of the page).
enum Choosing {
    List,
    /// New profile…: its name field.
    Naming {
        input: Entity<InputState>,
        _enter: Subscription,
    },
    /// Clear website data…: the confirmation.
    Clearing,
}

/// The scheme the app serves its own isolated pages from (generative UI's
/// HTML), so they get an origin of their own and nothing from the web.
const SANDBOX_SCHEME: &str = "gentleui";

/// Answers a [`Sandbox`]'s requests by path; `None` is a 404. Called on the
/// web view's threads.
pub type ServePage = dyn Fn(&str) -> Option<SandboxPage> + Send + Sync;

/// A page the app serves itself, cut off from the network, the files and
/// the app: every request outside its own scheme is refused unless its
/// policy allows it, no popups, downloads or device permissions, no stored
/// data, no devtools in release builds. Its scripts reach the app only
/// through `window.ipc.postMessage`.
#[derive(Clone)]
pub struct Sandbox {
    pub serve: Arc<ServePage>,
    /// Every `window.ipc.postMessage` string, in order.
    pub ipc: async_channel::Sender<String>,
    /// Other URLs a frame may navigate to (the page's declared frame
    /// origins).
    pub frames: Rc<dyn Fn(&str) -> bool>,
}

/// One response of a [`Sandbox`]: an HTML document and its
/// Content-Security-Policy.
pub struct SandboxPage {
    pub html: String,
    pub csp: String,
}

/// `path` on the sandbox's origin. WebView2 maps custom schemes to
/// `http://<scheme>.localhost`.
pub fn sandbox_url(path: &str) -> String {
    if cfg!(windows) {
        format!("http://{SANDBOX_SCHEME}.localhost/{path}")
    } else {
        format!("{SANDBOX_SCHEME}://localhost/{path}")
    }
}

/// Where a page's requests for a new window (`target="_blank"`,
/// `window.open`) go: the card loads them itself.
type Popups = async_channel::Sender<String>;

/// Where Esc a page didn't use goes ([`ESCAPE_SCRIPT`]): its card.
type Escapes = async_channel::Sender<()>;

/// What a page tells its browser card, when the card listens.
struct Relays {
    popups: Option<Popups>,
    escapes: Option<Escapes>,
}

/// Host input only. Never exposed to `relay`, `isolate` or page automation.
#[cfg(target_os = "macos")]
#[derive(Clone)]
struct PaneLeader {
    prefix: Rc<std::cell::RefCell<Option<String>>>,
    /// Must not touch the app: AppKit calls the monitor whenever it likes,
    /// even while the app is mid-update. It only schedules the workspace.
    enter: Rc<dyn Fn(Keystroke)>,
}

/// A surface's current binding, shared with its native view's monitor, so
/// binding or rebinding reaches a page that is already live.
#[cfg(target_os = "macos")]
type PaneLeaderSlot = Rc<std::cell::RefCell<Option<PaneLeader>>>;

#[cfg(target_os = "macos")]
impl PaneLeader {
    /// A key-down in the page: true when it is the leader, which the page
    /// then never sees; the workspace enters its guide afterwards.
    fn pressed(&self, modifiers: Modifiers, chars: &str, repeat: bool, composing: bool) -> bool {
        let prefix = self.prefix.borrow().clone();
        let Some(key) =
            native_leader_stroke(modifiers, chars, repeat, composing, prefix.as_deref())
        else {
            return false;
        };
        (self.enter)(key);
        true
    }
}

/// The keystroke a page's native key-down is, when it is the configured
/// leader (`prefix`; `None` turns the leader off). Every other key stays in
/// the page. `chars` is the key ignoring modifiers.
#[cfg(any(target_os = "macos", test))]
fn native_leader_stroke(
    modifiers: Modifiers,
    chars: &str,
    repeat: bool,
    composing: bool,
    prefix: Option<&str>,
) -> Option<Keystroke> {
    let prefix = prefix?;
    if repeat || composing {
        return None;
    }
    let chars = chars.to_lowercase();
    let key = match chars.as_str() {
        " " => "space",
        "\r" => "enter",
        "\t" => "tab",
        "\u{1b}" => "escape",
        "\u{7f}" => "backspace",
        key if key.chars().count() == 1 => key,
        _ => return None,
    };
    let key = Keystroke {
        modifiers,
        key: key.into(),
        key_char: None,
    };
    crate::app::matches_leader(&key, prefix).then_some(key)
}

/// The web view keeps the keyboard, so Esc inside a page never reaches the
/// app (WebKit doesn't pass it on even when the page ignores it). This tells
/// the card once the page's own handlers ran, unless one used it:
/// `preventDefault`, or `stopPropagation` before it reached the window (to
/// close its own menu, say). Esc ending an IME composition is the IME's.
const ESCAPE_SCRIPT: &str = r#"addEventListener("keydown",function(e){if(e.key==="Escape"&&!e.isComposing)setTimeout(function(){if(!e.defaultPrevented&&window.ipc)window.ipc.postMessage("gentle:escape")})})"#;

/// The message [`ESCAPE_SCRIPT`] posts.
const ESCAPE_MESSAGE: &str = "gentle:escape";

/// `builder` handing `relays` what the page asks for: new-window requests,
/// instead of opening a window (a sandbox's own rule, set after, still
/// denies them), and Esc the page didn't use. Any page could post that
/// message itself; all it can do is restore its own card.
fn relay<'a>(builder: wry::WebViewBuilder<'a>, relays: Relays) -> wry::WebViewBuilder<'a> {
    let builder = match relays.popups {
        Some(popups) => builder.with_new_window_req_handler(move |url, _| {
            if url.starts_with("http://") || url.starts_with("https://") {
                let _ = popups.try_send(url);
            }
            wry::NewWindowResponse::Deny
        }),
        None => builder,
    };
    match relays.escapes {
        Some(escapes) => builder
            .with_initialization_script(ESCAPE_SCRIPT)
            .with_ipc_handler(move |request| {
                if request.body() == ESCAPE_MESSAGE {
                    let _ = escapes.try_send(());
                }
            }),
        None => builder,
    }
}

/// `builder` locked down for `sandbox` (see [`Sandbox`]).
fn isolate<'a>(builder: wry::WebViewBuilder<'a>, sandbox: &Sandbox) -> wry::WebViewBuilder<'a> {
    let serve = sandbox.serve.clone();
    let ipc = sandbox.ipc.clone();
    let frames = sandbox.frames.clone();
    let origin = sandbox_url("");
    builder
        .with_custom_protocol(SANDBOX_SCHEME.into(), move |_, request| {
            let path = request.uri().path().trim_start_matches('/');
            let response = wry::http::Response::builder().header("Cache-Control", "no-store");
            match serve(path) {
                Some(page) => response
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("Content-Security-Policy", page.csp)
                    .header("X-Content-Type-Options", "nosniff")
                    .body(page.html.into_bytes().into()),
                None => response.status(404).body(Vec::new().into()),
            }
            .unwrap_or_else(|_| wry::http::Response::new(Vec::new().into()))
        })
        .with_ipc_handler(move |request| {
            let _ = ipc.try_send(request.into_body());
        })
        .with_navigation_handler(move |url| {
            url.starts_with(&origin)
                || url == "about:blank"
                || url == "about:srcdoc"
                || frames(&url)
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_permission_handler(|_| wry::PermissionResponse::Deny)
        .with_incognito(true)
        .with_devtools(cfg!(debug_assertions))
}

/// A mouse-down reached GPUI rather than a page: give GPUI the keyboard
/// back if a page had taken it (see `macos::give_keyboard_to`).
pub fn reclaim_keyboard(window: &Window) {
    native::reclaim_keyboard(window);
}

/// The window's own popovers and menus that are open (the bell, the music
/// player, the instance tray, title-bar menus), by id. Native web views draw
/// above everything GPUI draws, so they step aside while any is open.
#[derive(Default)]
struct OpenPopovers(std::collections::HashSet<&'static str>);

impl Global for OpenPopovers {}

/// Popover `id` opened or closed: pass it as the popover's `on_open_change`.
pub fn popover_open(id: &'static str, open: bool, window: &mut Window, cx: &mut App) {
    let popovers = &mut cx.default_global::<OpenPopovers>().0;
    let changed = if open {
        popovers.insert(id)
    } else {
        popovers.remove(id)
    };
    if changed {
        window.refresh();
    }
}

/// A popover registered with [`popover_open`] is open.
pub fn popovers_open(cx: &App) -> bool {
    cx.try_global::<OpenPopovers>()
        .is_some_and(|popovers| !popovers.0.is_empty())
}

// The native web view, one module per system with the same interface:
// `host` (the window to build in, taken during a frame), `NativeView::{new,
// place, load_url, reload}`, plus `pump` for a toolkit loop GPUI doesn't run
// (`NEEDS_PUMP`) and `page_focused` for how often it runs.
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod native;

/// How often GTK's loop is pumped while a native view exists (Linux): about
/// a display frame while the app is in front, and only enough to keep pages
/// alive while it is in the background.
const PUMP_EVERY: Duration = Duration::from_millis(16);
const PUMP_IDLE: Duration = Duration::from_millis(100);

/// The wait before the next pump: the app is in front while one of its
/// windows is active or a page holds the keyboard (GPUI counts a window as
/// inactive once its page takes the keyboard, so scrolling would crawl).
fn pump_interval(app_active: bool, page_focused: bool) -> Duration {
    if app_active || page_focused {
        PUMP_EVERY
    } else {
        PUMP_IDLE
    }
}

/// `bounds` (window coordinates) as `wry` takes them.
#[cfg(target_os = "macos")]
fn logical_rect(bounds: Bounds<Pixels>) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::LogicalPosition::new(
            bounds.origin.x.as_f32() as f64,
            bounds.origin.y.as_f32() as f64,
        )
        .into(),
        size: wry::dpi::LogicalSize::new(
            bounds.size.width.as_f32().max(1.) as f64,
            bounds.size.height.as_f32().max(1.) as f64,
        )
        .into(),
    }
}

/// The page's background before it paints: the card body's color.
fn page_background() -> (u8, u8, u8, u8) {
    let well = Rgba::from(ui::well());
    let byte = |c: f32| (c.clamp(0., 1.) * 255.) as u8;
    (byte(well.r), byte(well.g), byte(well.b), 255)
}

/// Called once with a page's picture as PNG bytes (on the main thread).
type Shot = Box<dyn FnOnce(Result<Vec<u8>, String>) + Send>;

/// Any picture a web view hands over (TIFF on macOS), as PNG bytes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn png_from(bytes: &[u8]) -> Result<Vec<u8>, String> {
    png_from_image(image::load_from_memory(bytes).map_err(|error| error.to_string())?)
}

/// Straight RGBA pixels as PNG bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn png_from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "the picture's size doesn't match its pixels".to_string())?;
    png_from_image(image::DynamicImage::ImageRgba8(image))
}

#[cfg_attr(windows, allow(dead_code))]
fn png_from_image(image: image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(out.into_inner())
}

/// Where a profile keeps its website data on Windows and Linux
/// (`<data dir>/browser-profiles/<folder>`); macOS names WebKit data stores
/// by [`Profile::store_id`] instead.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn profile_dir(profile: &Profile) -> Option<std::path::PathBuf> {
    Some(
        crate::shared::data_dir::app()?
            .join("browser-profiles")
            .join(profile.folder()),
    )
}

/// What Gentle Shell reported about its design canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanvasNotice {
    /// The canvas shows `url`; `refreshed` when it was already open.
    Open {
        url: String,
        refreshed: bool,
    },
    /// A new `open` of the URL already shown. Gentle Shell sends `open` only
    /// while no page shows the canvas (a connected page gets `refresh`), so a
    /// browser tab outside the app was closed and is opened again; the card
    /// inside the app still holds the page and is left as it is.
    Reopen {
        url: String,
    },
    Stopped,
}

/// The canvas notice in a `notify` message or a `gentle_design` tool result
/// text: "Design canvas: <url>", "Design canvas refreshed: <url>" or "Design
/// canvas stopped.". Only the canvas server's loopback URLs count.
pub fn canvas_notice(text: &str) -> Option<CanvasNotice> {
    if text.trim_start().starts_with("Design canvas stopped.") {
        return Some(CanvasNotice::Stopped);
    }
    for (prefix, refreshed) in [
        ("Design canvas refreshed: ", true),
        ("Design canvas: ", false),
    ] {
        let Some(at) = text.find(prefix) else {
            continue;
        };
        let url = text[at + prefix.len()..]
            .split_whitespace()
            .next()
            .unwrap_or_default();
        if is_loopback(url) {
            return Some(CanvasNotice::Open {
                url: url.to_string(),
                refreshed,
            });
        }
    }
    None
}

/// The page an address field opens for what was typed (see
/// [`gentle_core::web_browsers::typed_address`]), once it parses with a host.
fn address_url(text: &str) -> Option<String> {
    gentle_core::web_browsers::typed_address(text).filter(|url| {
        url.parse::<wry::http::Uri>()
            .ok()
            .is_some_and(|uri| uri.host().is_some_and(|host| !host.is_empty()))
    })
}

fn is_loopback(url: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:"]
        .iter()
        .any(|prefix| url.starts_with(prefix) && url.len() > prefix.len())
}

/// The design a canvas URL shows (`/<token>/d/<slug>/`), for the title.
fn design_slug(url: &str) -> Option<&str> {
    let (_, path) = url.split_once("/d/")?;
    path.split('/').next().filter(|slug| !slug.is_empty())
}

/// A generic web page's title: the host, without the scheme or path.
fn host_label(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        "Web".to_string()
    } else {
        host.to_string()
    }
}

/// The card's place when it opens: bottom-right, at the size the user last
/// gave a floating card. Tiling scales it.
pub fn opening_frame(cx: &App) -> floating::Frame {
    let layout = card_layout(cx);
    floating::Frame {
        right: 16.,
        bottom: 16.,
        w: layout.width,
        h: layout.height,
    }
}

// ── How cards open ──────────────────────────────────────────────────────────

struct Layout(CardLayout);

impl Global for Layout {}

/// Docked or floating, the docked column's width and a floating card's size,
/// as the user last left them.
pub fn card_layout(cx: &App) -> CardLayout {
    cx.try_global::<Layout>()
        .map(|layout| layout.0)
        .unwrap_or_default()
}

/// Remember how cards open; `save` writes it to `settings.json` too (a
/// divider drag saves once, when it ends).
pub fn set_card_layout(layout: CardLayout, save: bool, cx: &mut App) {
    cx.set_global(Layout(layout));
    if save
        && let Some(path) = crate::shared::themes::store_path()
        && let Err(err) = crate::shared::themes::write_key(&path, LAYOUT_KEY, layout.to_json())
    {
        eprintln!("gentle-shell-gpui: could not save the browser card's layout: {err}");
    }
}

// ── The panel ───────────────────────────────────────────────────────────────

/// The key context of a browser card that has the keyboard.
pub const CONTEXT: &str = "BrowserCard";

actions!(browser, [RestoreCard]);

pub enum BrowserEvent {
    /// A web address typed in a blank card's field or over a page's header
    /// address; the workspace resolves duplicates (a card already showing
    /// it is shown instead).
    OpenAddress(String),
    /// The card's − button: send it to the instance tray.
    Hide,
    /// The card's X button: close it, page and all (as the tray's X).
    Close,
    /// Toggle the workspace split's zoom for this promoted page.
    ZoomPane,
    /// Tile this live page beside the focused workspace pane.
    Promote,
    /// A docked card was dropped on this header.
    ReorderDock(EntityId),
    /// Docked or floated: the window lays its cards out again.
    Layout,
}

#[derive(Clone)]
struct DockDrag(Entity<BrowserPanel>);

impl Render for DockDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ui::chip(self.0.read(cx).title(cx), ui::petal())
    }
}

// ── Profiles the user named ──────────────────────────────────────────────────

/// The `settings.json` key listing the profiles made with New profile.
const PROFILES_KEY: &str = "browserProfiles";

struct NamedProfiles(Vec<String>);

impl Global for NamedProfiles {}

/// Read the profiles the user made, how cards open, and where pages outside
/// the app open.
pub fn init(cx: &mut App) {
    external::init(cx);
    let layout = crate::shared::themes::store_path()
        .and_then(|path| crate::shared::themes::read_key(&path, LAYOUT_KEY))
        .map(|value| CardLayout::from_json(&value))
        .unwrap_or_default();
    cx.set_global(Layout(layout));
    let names = crate::shared::themes::store_path()
        .and_then(|path| crate::shared::themes::read_key(&path, PROFILES_KEY))
        .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
        .unwrap_or_default();
    cx.set_global(NamedProfiles(names));
}

fn named_profiles(cx: &App) -> Vec<String> {
    cx.try_global::<NamedProfiles>()
        .map(|p| p.0.clone())
        .unwrap_or_default()
}

/// Remember a profile the user named, for every card's menu.
fn add_named_profile(name: &str, cx: &mut App) {
    let mut names = named_profiles(cx);
    if names.iter().any(|n| n == name) {
        return;
    }
    names.push(name.to_string());
    if let Some(path) = crate::shared::themes::store_path()
        && let Err(err) =
            crate::shared::themes::write_key(&path, PROFILES_KEY, serde_json::json!(names))
    {
        eprintln!("gentle-shell-gpui: could not save the browser profiles: {err}");
    }
    cx.set_global(NamedProfiles(names));
}

struct AddressField {
    input: Entity<InputState>,
    invalid: bool,
    _enter: Subscription,
}

pub struct BrowserPanel {
    url: String,
    address_field: Option<AddressField>,
    /// The header's address, while the user types another one over it.
    editing: Option<AddressField>,
    /// What the header calls this page. `None` derives it from the URL (the
    /// host), so any web app can use the card, not only Gentle Design.
    label: Option<String>,
    /// The name an agent opened it with (`gentle-browser open --name`).
    name: Option<String>,
    /// An agent drives it: the header says so, and the page keeps running
    /// out of sight until the user takes it back.
    driven: bool,
    /// The workspace's folder, offered as the Repository profile.
    repository: Option<String>,
    /// The profile chooser over the page, while it is open.
    choosing: Option<Choosing>,
    /// Window coordinates supplied by GPUI layout, not saved card geometry.
    pub(crate) geometry: Rc<CardGeometry>,
    /// A screen covers the window (see [`Self::set_covered`]).
    screen_covered: bool,
    /// Docked in the window's right column, or floating over the window.
    mode: Mode,
    /// While set, the split tree owns placement instead of the card layout.
    pane: Option<PaneId>,
    // The tree owns pane zoom; reflect its presentation in the header.
    pane_zoomed: bool,
    /// Sticky pane mode's selection is on this card.
    pane_mode_marked: bool,
    responsive_floating: bool,
    responsive_suspended: bool,
    requested_at: Instant,
    card: CardState,
    /// The page itself.
    surface: Entity<WebSurface>,
    /// The card's own keyboard focus (a click on it, maximizing it), where
    /// Esc restores it.
    focus: FocusHandle,
    /// Esc the page didn't use: restores the card.
    _escapes: Task<()>,
    /// Pages the page opens in a new window: they load here.
    _popups: Task<()>,
}

#[derive(Default)]
pub(crate) struct CardGeometry {
    /// Where GPUI drew the card this frame; `None` when it was not drawn
    /// (the workspace clears it before each frame and under a screen).
    pub card: Cell<Option<Bounds<Pixels>>>,
    pub page: Cell<Option<Bounds<Pixels>>>,
    pub tooltip: Cell<Option<Bounds<Pixels>>>,
}

impl CardGeometry {
    fn measure(self: &Rc<Self>, record: fn(&Self, Bounds<Pixels>)) -> impl IntoElement + use<> {
        let geometry = self.clone();
        canvas(
            move |bounds, _, _| record(&geometry, bounds),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn measure_card(self: &Rc<Self>) -> impl IntoElement + use<> {
        self.measure(|geometry, bounds| {
            geometry.card.set(Some(bounds));
            // The body and any tooltip are laid out after the card. Only use
            // this frame's measurements, never yesterday's dismissed tooltip.
            geometry.page.set(None);
            geometry.tooltip.set(None);
        })
    }
}

/// Keep GPUI's tooltip placement and lifetime; measure the element it actually
/// draws (including when the window edge forces it to the other side).
struct HeaderTooltip {
    tip: AnyView,
    geometry: Rc<CardGeometry>,
}

impl Render for HeaderTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().relative().child(self.tip.clone()).child(
            self.geometry
                .measure(|g, bounds| g.tooltip.set(Some(bounds))),
        )
    }
}

impl EventEmitter<BrowserEvent> for BrowserPanel {}

impl Focusable for BrowserPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BrowserPanel {
    pub fn new(url: String, label: Option<String>, cx: &mut Context<Self>) -> Self {
        let (escapes, escaped) = async_channel::bounded(1);
        let (popups, popped) = async_channel::bounded::<String>(8);
        let surface = cx.new(|_| {
            let mut surface = WebSurface::new(url.clone(), None);
            surface.follow_popups(popups);
            surface.relay_escape(escapes);
            surface
        });
        let escaped = cx.spawn(async move |this, cx| {
            while escaped.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.restore(cx)).is_err() {
                    return;
                }
            }
        });
        let popped = cx.spawn(async move |this, cx| {
            while let Ok(url) = popped.recv().await {
                if this
                    .update(cx, |this, cx| this.follow_popup(url, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        Self {
            url,
            label,
            name: None,
            driven: false,
            repository: None,
            choosing: None,
            address_field: None,
            editing: None,
            geometry: Rc::default(),
            screen_covered: false,
            mode: if card_layout(cx).docked {
                Mode::Docked
            } else {
                Mode::Floating
            },
            pane: None,
            pane_zoomed: false,
            pane_mode_marked: false,
            responsive_floating: false,
            responsive_suspended: false,
            requested_at: Instant::now(),
            card: CardState::new(opening_frame(cx)),
            surface,
            focus: cx.focus_handle(),
            _escapes: escaped,
            _popups: popped,
        }
    }

    /// A user-requested card starts beside the chat, independently of the
    /// saved placement. Its native view is not laid out until it has a URL.
    pub fn blank(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut panel = Self::new(String::new(), None, cx);
        panel.mode = Mode::Docked;
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "browser.address_placeholder"))
        });
        let focus = input.read(cx).focus_handle(cx);
        window.defer(cx, move |window, cx| focus.focus(window, cx));
        let enter = cx.subscribe(&input, |this, input, event, cx| {
            if this.driven || !matches!(event, InputEvent::PressEnter { .. }) {
                return;
            }
            if let Some(url) = address_url(&input.read(cx).value()) {
                cx.emit(BrowserEvent::OpenAddress(url));
            } else if let Some(field) = &mut this.address_field {
                field.invalid = true;
                cx.notify();
            }
        });
        panel.address_field = Some(AddressField {
            input,
            invalid: false,
            _enter: enter,
        });
        panel
    }

    /// Bind the native page to its owning workspace and no other surface.
    #[cfg(target_os = "macos")]
    pub(crate) fn bind_pane_leader(&self, enter: impl Fn(Keystroke) + 'static, cx: &mut App) {
        let prefix = crate::app::native_leader_setting(cx);
        self.surface.update(cx, |surface, _| {
            surface.set_pane_leader(PaneLeader {
                prefix,
                enter: Rc::new(enter),
            })
        });
    }

    /// What the page's native monitor does with a key-down, for tests.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn press_in_page(&self, modifiers: Modifiers, chars: &str, cx: &App) -> bool {
        let leader = self.surface.read(cx).pane_leader.borrow().clone();
        leader.is_some_and(|leader| leader.pressed(modifiers, chars, false, false))
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The card as drawn this frame, while it is a navigation target of its
    /// own: a promoted page navigates as its pane leaf instead. Whether its
    /// native page is concealed (by a card or tooltip above) does not matter.
    pub(crate) fn navigation_bounds(&self) -> Option<Bounds<Pixels>> {
        let bounds = self.geometry.card.get()?;
        (self.pane.is_none() && !self.responsive_suspended && !bounds.is_empty()).then_some(bounds)
    }

    pub(crate) fn pane_mode_marked(&self) -> bool {
        self.pane_mode_marked
    }

    pub(crate) fn set_pane_mode_marked(&mut self, marked: bool, cx: &mut Context<Self>) {
        if self.pane_mode_marked != marked {
            self.pane_mode_marked = marked;
            cx.notify();
        }
    }

    pub(crate) fn pane(&self) -> Option<PaneId> {
        self.pane
    }

    pub(crate) fn set_pane(&mut self, pane: Option<PaneId>, cx: &mut Context<Self>) {
        self.pane = pane;
        self.pane_zoomed = false;
        self.restore(cx);
        self.responsive_floating = false;
        self.responsive_suspended = false;
        cx.notify();
    }

    /// Whether its pane is zoomed over the others.
    pub(crate) fn pane_zoomed(&self) -> bool {
        self.pane_zoomed
    }

    pub(crate) fn set_pane_zoomed(&mut self, zoomed: bool, cx: &mut Context<Self>) {
        if self.pane_zoomed != zoomed {
            self.pane_zoomed = zoomed;
            cx.notify();
        }
    }

    pub(crate) fn pane_item(panel: &Entity<Self>, cx: &App) -> PaneItem {
        let title = panel.clone();
        PaneItem {
            kind: PaneKind::Browser,
            view: panel.clone().into(),
            focus: panel.read(cx).focus_handle(cx),
            title: Rc::new(move |cx| title.read(cx).title(cx).into()),
            unsaved: None,
        }
    }

    pub fn mode(&self) -> Mode {
        if self.responsive_floating {
            Mode::Floating
        } else {
            self.mode
        }
    }

    pub(crate) fn preferred_mode(&self) -> Mode {
        self.mode
    }

    pub(crate) fn requested_at(&self) -> Instant {
        self.requested_at
    }

    pub(crate) fn request_attention(&mut self) {
        self.requested_at = Instant::now();
    }

    pub(crate) fn responsive_floating(&self) -> bool {
        self.responsive_floating
    }

    pub(crate) fn responsive_suspended(&self) -> bool {
        self.responsive_suspended
    }

    /// Change only the effective placement; keep the requested mode intact.
    pub(crate) fn set_responsive_placement(
        &mut self,
        floating: bool,
        suspended: bool,
        area: (f32, f32, f32),
        cx: &mut Context<Self>,
    ) {
        // A maximized card lives in the window layer, not the responsive slot.
        let area_changed = floating && !self.card.maximized() && self.card.set_area(area);
        if area_changed
            || self.responsive_floating != floating
            || self.responsive_suspended != suspended
        {
            self.responsive_floating = floating;
            self.responsive_suspended = suspended;
            cx.notify();
        }
    }

    /// Dock the card or float it; later cards open the same way.
    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.responsive_floating = false;
        self.responsive_suspended = false;
        self.requested_at = Instant::now();
        if self.card.maximized() {
            self.card.toggle_maximized();
        }
        let layout = CardLayout {
            docked: mode == Mode::Docked,
            ..card_layout(cx)
        };
        set_card_layout(layout, true, cx);
        cx.emit(BrowserEvent::Layout);
        cx.notify();
    }

    pub fn surface(&self) -> &Entity<WebSurface> {
        &self.surface
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn set_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.name = name;
        cx.notify();
    }

    pub fn set_repository(&mut self, repository: Option<String>) {
        self.repository = repository;
    }

    pub fn is_driven(&self) -> bool {
        self.driven
    }

    /// An agent starts or stops driving the page.
    pub fn set_driven(&mut self, driven: bool, cx: &mut Context<Self>) {
        if self.driven != driven {
            self.driven = driven;
            // An agent takes the page: what the user was typing doesn't apply.
            if driven {
                self.editing = None;
            }
            self.surface
                .update(cx, |surface, cx| surface.set_live(driven, cx));
            cx.notify();
        }
    }

    pub fn profile(&self, cx: &App) -> Profile {
        self.surface.read(cx).profile().clone()
    }

    pub fn set_profile(&mut self, profile: Profile, cx: &mut Context<Self>) {
        self.surface
            .update(cx, |surface, cx| surface.set_profile(profile, cx));
        cx.notify();
    }

    /// Turn the header's address into a field holding the whole URL,
    /// selected, to copy it or type another page over it.
    fn edit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.driven || self.address_field.is_some() || self.editing.is_some() {
            return;
        }
        let url = self.url.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(language::text(cx, "browser.address_placeholder"));
            state.set_value(url, window, cx);
            state
        });
        // After the click that asked for it, which focuses the card; the
        // page's native view holds the keyboard until it is taken back.
        let field = input.clone();
        window.defer(cx, move |window, cx| {
            reclaim_keyboard(window);
            field.update(cx, |state, cx| {
                state.focus(window, cx);
                state.select_all(window, cx);
            });
        });
        let enter = cx.subscribe(&input, |this, input, event, cx| match event {
            InputEvent::PressEnter { .. } if !this.driven => {
                match address_url(&input.read(cx).value()) {
                    Some(url) => {
                        this.editing = None;
                        if url == this.url {
                            this.reload(cx);
                        } else {
                            cx.emit(BrowserEvent::OpenAddress(url));
                        }
                    }
                    None => {
                        if let Some(field) = &mut this.editing {
                            field.invalid = true;
                        }
                    }
                }
                cx.notify();
            }
            InputEvent::Blur => this.stop_editing_address(cx),
            _ => {}
        });
        self.editing = Some(AddressField {
            input,
            invalid: false,
            _enter: enter,
        });
        cx.notify();
    }

    fn stop_editing_address(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            cx.notify();
        }
    }

    /// Follow the page's own navigation (an agent's link), for the header.
    pub fn set_url(&mut self, url: String, cx: &mut Context<Self>) {
        if self.url != url {
            self.url = url;
            cx.notify();
        }
    }

    /// Load what the page opened in a new window in its place; the header
    /// (and what Copy copies) follows it, unless the page can't load.
    fn follow_popup(&mut self, url: String, cx: &mut Context<Self>) {
        if gentle_core::web::loadable_url(&url).is_none() {
            return;
        }
        self.surface
            .update(cx, |surface, cx| surface.load(url.clone(), cx));
        self.set_url(url, cx);
    }

    /// Put the card in a stage slot; see [`crate::shared::floating::CardState`].
    pub fn set_frame(&mut self, frame: floating::Frame, cx: &mut Context<Self>) {
        self.card.set_frame(frame);
        cx.notify();
    }

    /// Whether the card is showing Gentle Design's canvas (so a canvas
    /// `Stopped` notice may close it) rather than a generic web app.
    pub fn is_design(&self) -> bool {
        self.label.is_some()
    }

    /// Show `url`, or reload when it is already showing (the canvas was
    /// refreshed). A URL the page can't load leaves the card as it was.
    pub fn navigate(&mut self, url: String, label: Option<String>, cx: &mut Context<Self>) {
        if gentle_core::web::loadable_url(&url).is_none() {
            return;
        }
        self.surface
            .update(cx, |surface, cx| surface.navigate(url.clone(), cx));
        self.url = url;
        self.label = label;
        self.address_field = None;
        cx.notify();
    }

    /// A screen opened or closed over the window.
    pub fn set_covered(&mut self, covered: bool, cx: &mut Context<Self>) {
        self.screen_covered = covered;
        self.cover(cx);
    }

    /// The page's native view hides under a screen and under the profile
    /// chooser (it would draw over both).
    fn cover(&mut self, cx: &mut Context<Self>) {
        let covered = self.screen_covered || self.choosing.is_some();
        self.surface
            .update(cx, |surface, cx| surface.set_covered(covered, cx));
    }

    fn choose(&mut self, choosing: Option<Choosing>, cx: &mut Context<Self>) {
        self.choosing = choosing;
        self.cover(cx);
        cx.notify();
    }

    /// The profiles the chooser offers, current one included.
    fn profiles(&self, cx: &App) -> Vec<Profile> {
        let mut profiles = vec![Profile::Shared];
        if let Some(root) = &self.repository {
            profiles.push(Profile::Repository(root.clone()));
        }
        profiles.push(Profile::Agent);
        profiles.push(Profile::Private);
        profiles.extend(named_profiles(cx).into_iter().map(Profile::Named));
        let current = self.profile(cx);
        if !profiles.contains(&current) {
            profiles.push(current);
        }
        profiles
    }

    fn pick_profile(&mut self, profile: Profile, cx: &mut Context<Self>) {
        self.set_profile(profile, cx);
        self.choose(None, cx);
    }

    fn start_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "browser.profiles.name_placeholder"))
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        let subscription = cx.subscribe_in(&input, window, |this, input, event, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let name = input.read(cx).value().trim().to_string();
                if !name.is_empty() {
                    add_named_profile(&name, cx);
                    this.pick_profile(Profile::Named(name), cx);
                }
            }
        });
        self.choose(
            Some(Choosing::Naming {
                input,
                _enter: subscription,
            }),
            cx,
        );
    }

    fn clear_data(&mut self, cx: &mut Context<Self>) {
        self.surface
            .update(cx, |surface, cx| surface.clear_data(cx));
        self.choose(None, cx);
    }

    /// The card went to the instance tray: drop the native view, and the web
    /// process behind it, so a hidden page costs nothing. Showing it again
    /// builds a fresh view on [`Self::url`].
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.restore(cx);
        self.surface.update(cx, |surface, cx| surface.hide(cx));
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.request_attention();
        self.surface.update(cx, |surface, cx| surface.show(cx));
    }

    /// What the header and the tray call this page.
    pub fn title(&self, cx: &App) -> String {
        if self.address_field.is_some() {
            return language::text(cx, "browser.new_page");
        }
        match (&self.label, design_slug(&self.url)) {
            (Some(_), Some(slug)) => format!("Design · {slug}"),
            (Some(label), None) => label.clone(),
            (None, _) => host_label(&self.url),
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.surface.update(cx, |surface, cx| surface.reload(cx));
    }

    pub fn is_maximized(&self) -> bool {
        self.card.maximized()
    }

    /// The keyboard is in this card: on the card itself, or in its page.
    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx) || self.surface.read(cx).has_keyboard()
    }

    /// Fill the window without changing the card's frame or dock preference.
    /// The card takes the keyboard, so Esc restores it.
    pub fn maximize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane.is_none() && !self.card.maximized() {
            self.card.toggle_maximized();
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Back to its size and place; false when it wasn't maximized.
    pub fn restore(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.card.maximized() {
            return false;
        }
        self.card.toggle_maximized();
        cx.notify();
        true
    }

    fn toggle_maximized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.restore(cx) {
            self.maximize(window, cx);
        }
    }

    /// The header's Zoom action: pane zoom when promoted, else maximization.
    pub(crate) fn toggle_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane.is_some() {
            cx.emit(BrowserEvent::ZoomPane);
        } else {
            self.toggle_maximized(window, cx);
        }
    }

    /// Esc with the keyboard on the card: restores it when maximized, and
    /// otherwise goes on to the window (a screen's Esc).
    fn on_restore(&mut self, _: &RestoreCard, _: &mut Window, cx: &mut Context<Self>) {
        if !self.restore(cx) {
            cx.propagate();
        }
    }

    fn start_drag(&mut self, kind: DragKind, start: Point<Pixels>, cx: &mut Context<Self>) {
        self.card.start(kind, start);
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.card.drag_to(position) {
            cx.notify();
        }
    }

    /// A drag ended; a resize makes that the size later cards open at.
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let resized = self.card.resizing();
        if self.card.end_drag() {
            if resized {
                let (width, height) = self.card.size();
                let layout = CardLayout {
                    width,
                    height,
                    ..card_layout(cx)
                };
                set_card_layout(layout, true, cx);
            }
            cx.notify();
        }
    }

    fn tipped(&self, control: impl IntoElement, label: impl Into<SharedString>) -> Stateful<Div> {
        let geometry = self.geometry.clone();
        let label = label.into();
        let selector = label.clone();
        div()
            .id(label.clone())
            .debug_selector(move || selector.to_string())
            .child(control)
            .tooltip(move |window, cx| {
                let tip = ui::tooltip(label.clone()).build(window, cx);
                cx.new(|_| HeaderTooltip {
                    tip,
                    geometry: geometry.clone(),
                })
                .into()
            })
    }

    /// [`Self::tipped`] for an icon-only button, which takes its tooltip as
    /// its accessible name (a label it shows wins over it).
    fn tipped_button(&self, button: ActionButton, label: impl Into<SharedString>) -> Stateful<Div> {
        let label = label.into();
        self.tipped(button.aria_label(label.clone()), label)
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.title(cx);
        let icon = if self.label.is_some() {
            IconName::Palette
        } else {
            IconName::Globe
        };
        let address = self
            .url
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .to_string();
        let url = self.url.clone();
        let copied_url = self.url.clone();
        let editable = !self.driven && self.address_field.is_none();
        let maximized = self.card.maximized();
        let zoomed = maximized || self.pane_zoomed;
        let id = cx.entity_id().as_u64();
        let in_pane = self.pane.is_some();
        let docked = !in_pane && self.mode() == Mode::Docked;
        let floating = !in_pane && !docked;
        let preferred_docked = !in_pane && self.mode == Mode::Docked;
        let profile = self.profile(cx);
        let profile_label = profile
            .name_part()
            .unwrap_or_else(|| language::text(cx, profile.label_key()));
        h_flex()
            .id("browser-header")
            .min_h(rems(floating::HEADER / 16.))
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .items_center()
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
            // Only a floating card moves freely.
            .when(floating, |header| {
                header.cursor(CursorStyle::OpenHand).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        if event.click_count == 2 {
                            this.toggle_maximized(window, cx);
                        } else {
                            this.start_drag(DragKind::Move, event.position, cx);
                        }
                    }),
                )
            })
            .when(docked && !zoomed, |header| {
                let panel = cx.entity();
                let id = panel.entity_id().as_u64();
                header
                    .drag_over::<DockDrag>(|s, _, _, _| s.bg(ui::surface_hover()))
                    .on_drop(cx.listener(|_, drag: &DockDrag, _, cx| {
                        cx.emit(BrowserEvent::ReorderDock(drag.0.entity_id()));
                    }))
                    .child(
                        div()
                            .id("browser-dock-grip")
                            .debug_selector(move || format!("browser-dock-grip-{id}"))
                            .flex_none()
                            .cursor(CursorStyle::OpenHand)
                            .on_drag(DockDrag(panel), |drag, _, _, cx| cx.new(|_| drag.clone()))
                            .child(
                                Icon::new(IconName::GripVertical)
                                    .small()
                                    .text_color(ui::petal()),
                            )
                            .map(|grip| {
                                self.tipped(grip, language::text(cx, "browser.dock_grip_tip"))
                            }),
                    )
            })
            .when(!docked || zoomed, |header| {
                header.child(Icon::new(icon).small().text_color(ui::petal()))
            })
            .child(
                // In a narrow card the title gives way before the buttons.
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .overflow_hidden()
                    .child(
                        // At most half, so a long title leaves the address
                        // room to be read and clicked.
                        div()
                            .min_w_0()
                            .max_w(relative(0.5))
                            .text_size(rems(12.5 / 16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ui::fg())
                            .truncate()
                            .child(title),
                    )
                    .child(match &self.editing {
                        Some(field) => div()
                            .debug_selector(|| "browser-address-edit".into())
                            .min_w_0()
                            .flex_1()
                            // Before the field's own Escape (which only clears it).
                            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    this.stop_editing_address(cx);
                                }
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                ui::field()
                                    .h(rems(24. / 16.))
                                    .px_2()
                                    .when(field.invalid, |f| f.border_color(ui::danger()))
                                    .child(Input::new(&field.input).appearance(false).xsmall()),
                            )
                            .into_any_element(),
                        None => div()
                            .id("browser-address")
                            .debug_selector(|| "browser-address".into())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(10.5))
                            .text_color(ui::faint())
                            .when(editable, |address| {
                                address
                                    .cursor(CursorStyle::IBeam)
                                    .hover(|s| s.text_color(ui::muted()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.edit_address(window, cx);
                                        }),
                                    )
                            })
                            .child(address)
                            .into_any_element(),
                    }),
            )
            .child(
                // Buttons keep their mouse-down from starting a drag.
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_end()
                    .gap_0p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(self.driven, |row| {
                        row.child(
                            ActionButton::new("browser-take-over")
                                .secondary()
                                .xsmall()
                                .icon(Icon::new(IconName::Bot).text_color(ui::accent()))
                                .label(language::text(cx, "browser.take_over"))
                                .on_click(cx.listener(|this, _, _, cx| this.set_driven(false, cx)))
                                .map(|button| {
                                    self.tipped(button, language::text(cx, "browser.take_over_tip"))
                                }),
                        )
                    })
                    .child(
                        ActionButton::new("browser-profile")
                            .aria_expanded(self.choosing.is_some())
                            .disabled(self.address_field.is_some())
                            .secondary()
                            .xsmall()
                            .icon(Icon::new(IconName::User))
                            .label(profile_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let next = if this.choosing.is_some() {
                                    None
                                } else {
                                    Some(Choosing::List)
                                };
                                this.choose(next, cx);
                            }))
                            .map(|button| {
                                self.tipped(button, language::text(cx, "browser.profile_tip"))
                            }),
                    )
                    .child(
                        ActionButton::new("browser-reload")
                            .disabled(self.address_field.is_some())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::RotateCw))
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                            .map(|button| {
                                self.tipped_button(button, language::text(cx, "browser.reload"))
                            }),
                    )
                    .child(
                        ActionButton::new("browser-copy-url")
                            .disabled(self.address_field.is_some())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Copy))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied_url.clone()))
                            })
                            .map(|button| {
                                self.tipped_button(button, language::text(cx, "browser.copy_url"))
                            }),
                    )
                    .child(
                        ActionButton::new("browser-clear-data")
                            .disabled(self.address_field.is_some())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Trash))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choose(Some(Choosing::Clearing), cx)
                            }))
                            .map(|button| {
                                self.tipped_button(
                                    button,
                                    language::text(cx, "browser.profiles.clear"),
                                )
                            }),
                    )
                    .child(
                        ActionButton::new("browser-external")
                            .disabled(self.address_field.is_some())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::ArrowUpRight))
                            .on_click(move |_, _, cx| external::open(&url, cx))
                            .map(|button| {
                                self.tipped_button(
                                    button,
                                    language::text(cx, "browser.open_external"),
                                )
                            }),
                    )
                    .when(!in_pane, |row| {
                        row.child(
                            div().debug_selector(|| "browser-to-pane".into()).child(
                                ActionButton::new("browser-pane")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Columns2))
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(BrowserEvent::Promote)),
                                    )
                                    .map(|button| {
                                        self.tipped_button(
                                            button,
                                            language::text(cx, "browser.to_pane"),
                                        )
                                    }),
                            ),
                        )
                    })
                    .child(
                        div().debug_selector(|| "browser-dock-toggle".into()).child(
                            ActionButton::new("browser-dock")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(if preferred_docked {
                                    IconName::PictureInPicture2
                                } else {
                                    IconName::PanelRight
                                }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_mode(
                                        if preferred_docked {
                                            Mode::Floating
                                        } else {
                                            Mode::Docked
                                        },
                                        cx,
                                    )
                                }))
                                .map(|button| {
                                    self.tipped_button(
                                        button,
                                        language::text(
                                            cx,
                                            if !preferred_docked {
                                                "browser.mode.dock"
                                            } else if docked {
                                                "browser.mode.float"
                                            } else {
                                                "browser.mode.keep_floating"
                                            },
                                        ),
                                    )
                                }),
                        ),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("browser-zoom-{id}"))
                            .child(
                                // Zoomed, the way back is named: an icon among
                                // the others is easy to miss with the page this big.
                                if zoomed {
                                    ActionButton::new("browser-maximize")
                                        .secondary()
                                        .xsmall()
                                        .icon(Icon::new(IconName::Minimize2))
                                        .label(language::text(cx, "browser.restore"))
                                } else {
                                    ActionButton::new("browser-maximize")
                                        .ghost()
                                        .xsmall()
                                        .icon(Icon::new(IconName::Maximize2))
                                }
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.toggle_zoom(window, cx)),
                                )
                                .map(|button| {
                                    self.tipped_button(
                                        button,
                                        language::text(
                                            cx,
                                            if maximized {
                                                "browser.restore_tip"
                                            } else if zoomed {
                                                "browser.restore_layout"
                                            } else {
                                                "browser.zoom"
                                            },
                                        ),
                                    )
                                }),
                            ),
                    )
                    .child(
                        ActionButton::new("browser-hide")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Minus))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(BrowserEvent::Hide)))
                            .map(|button| {
                                self.tipped_button(button, language::text(cx, "browser.hide_tip"))
                            }),
                    )
                    .child(
                        ActionButton::new("browser-close")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(BrowserEvent::Close)))
                            .map(|button| {
                                self.tipped_button(button, language::text(cx, "browser.close"))
                            }),
                    ),
            )
    }

    fn body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_h_0()
            .mx(px(floating::GRIP))
            .mb(px(floating::GRIP))
            .rounded(px(floating::BODY_RADIUS))
            .bg(ui::well())
            .overflow_hidden()
            .map(|body| match (&self.address_field, &self.choosing) {
                (Some(field), _) => body.child(
                    v_flex()
                        .p_3()
                        .gap_1()
                        .child(
                            ui::field()
                                .w_full()
                                .child(Input::new(&field.input).appearance(false).small()),
                        )
                        .when(field.invalid, |col| {
                            col.child(
                                div()
                                    .debug_selector(|| "address-error".into())
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .text_color(ui::danger())
                                    .child(language::text(cx, "browser.address_error")),
                            )
                        }),
                ),
                (_, Some(choosing)) => body.child(self.chooser(choosing, cx)),
                _ => body
                    .relative()
                    .child(self.surface.clone())
                    .child(self.geometry.measure(|g, bounds| g.page.set(Some(bounds)))),
            })
    }

    /// The profile chooser, drawn in place of the page (its native view
    /// would cover a menu).
    fn chooser(&self, choosing: &Choosing, cx: &mut Context<Self>) -> AnyElement {
        let note = |text: String| {
            div()
                .text_size(ui::code_rems(11.))
                .text_color(ui::faint())
                .child(text)
        };
        let pane = v_flex().size_full().p_3().gap_1().items_start();
        match choosing {
            Choosing::List => {
                let current = self.profile(cx);
                let rows = self
                    .profiles(cx)
                    .into_iter()
                    .enumerate()
                    .map(|(ix, profile)| {
                        let kind = language::text(cx, profile.label_key());
                        let label = profile
                            .name_part()
                            .map_or_else(|| kind.clone(), |name| format!("{name} · {kind}"));
                        let selected = profile == current;
                        ActionButton::new(("browser-profile-pick", ix))
                            .aria_toggled(selected.into())
                            .secondary()
                            .small()
                            .icon(Icon::new(if selected {
                                IconName::Check
                            } else {
                                IconName::User
                            }))
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick_profile(profile.clone(), cx)
                            }))
                    });
                pane.child(note(language::text(cx, "browser.profiles.note")))
                    .children(rows)
                    .child(
                        ActionButton::new("browser-profile-new")
                            .secondary()
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .label(language::text(cx, "browser.profiles.new"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_naming(window, cx)),
                            ),
                    )
                    .child(
                        ActionButton::new("browser-profile-clear")
                            .secondary()
                            .small()
                            .icon(Icon::new(IconName::Trash))
                            .label(language::text(cx, "browser.profiles.clear"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choose(Some(Choosing::Clearing), cx)
                            })),
                    )
                    .into_any_element()
            }
            Choosing::Naming { input, .. } => pane
                .child(note(language::text(cx, "browser.profiles.naming_note")))
                .child(
                    ui::field()
                        .w_full()
                        .child(Input::new(input).appearance(false).small()),
                )
                .child(
                    h_flex().pt_1().child(
                        ActionButton::new("browser-profile-cancel")
                            .secondary()
                            .small()
                            .label(language::text(cx, "browser.cancel"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.choose(Some(Choosing::List), cx)),
                            ),
                    ),
                )
                .into_any_element(),
            Choosing::Clearing => {
                let profile = self.profile(cx);
                let name = profile
                    .name_part()
                    .unwrap_or_else(|| language::text(cx, profile.label_key()));
                pane.child(div().text_sm().text_color(ui::fg()).child(format!(
                    "{} {name}{}",
                    language::text(cx, "browser.profiles.clear_prefix"),
                    language::text(cx, "browser.profiles.clear_suffix")
                )))
                .child(note(language::text(cx, "browser.profiles.clear_note")))
                .child(
                    h_flex()
                        .pt_1()
                        .gap_1()
                        .child(
                            ActionButton::new("browser-clear-ok")
                                .danger()
                                .small()
                                .label(language::text(cx, "browser.profiles.clear_ok"))
                                .on_click(cx.listener(|this, _, _, cx| this.clear_data(cx))),
                        )
                        .child(
                            ActionButton::new("browser-clear-cancel")
                                .secondary()
                                .small()
                                .label(language::text(cx, "browser.cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.choose(Some(Choosing::List), cx)
                                })),
                        ),
                )
                .into_any_element()
            }
        }
    }

    /// Pane mode's selection: the focused pane's petal edge.
    fn marked(&self, card: Div) -> Div {
        card.when(self.pane_mode_marked, |card| {
            card.border_color(ui::petal().opacity(0.45))
                .debug_selector(|| "browser-card-marked".into())
        })
    }

    /// The bands along the card's edges and corners that resize it.
    fn grips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        floating::grips(&self.card, cx, "browser-grip", |this, kind, start, cx| {
            this.start_drag(kind, start, cx)
        })
    }
}

impl Render for BrowserPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom = cx.listener(
            |this, _: &crate::features::workspace::TogglePaneZoom, window, cx| {
                this.toggle_zoom(window, cx)
            },
        );
        if self.pane.is_some() || (self.mode() == Mode::Docked && !self.card.maximized()) {
            // The dock or split tree owns the panel's bounds and dividers.
            return v_flex()
                .track_focus(&self.focus)
                .key_context(CONTEXT)
                .on_action(cx.listener(Self::on_restore))
                .on_action(zoom)
                .size_full()
                .rounded_xl()
                .bg(ui::panel())
                .when(self.pane.is_none(), |panel| {
                    panel
                        .border_1()
                        .border_color(crate::shared::panel_borders::edge(cx))
                })
                .map(|panel| self.marked(panel))
                .overflow_hidden()
                .relative()
                .child(self.geometry.measure_card())
                .child(self.header(cx))
                .child(self.body(cx))
                .into_any_element();
        }
        self.card.fit();
        let card = ui::island(cx)
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::on_restore))
            .on_action(zoom)
            .absolute()
            .flex()
            .flex_col()
            .occlude()
            .shadow(floating::shadow(self.card.dragging()))
            .map(|card| floating::position(&self.card, card))
            .map(|card| self.marked(card))
            .child(self.geometry.measure_card())
            .child(self.header(cx))
            .child(self.body(cx))
            .children(self.grips(cx));
        let drag_layer = floating::drag_layer(
            &self.card,
            cx,
            "browser-drag",
            |this, position, cx| this.drag_to(position, cx),
            |this, cx| this.end_drag(cx),
        );
        div()
            .absolute()
            .inset_0()
            .child(floating::area_canvas(&self.card))
            .child(card)
            .when_some(drag_layer, |root, layer| root.child(layer))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{KeyBinding, TestAppContext};

    use super::{
        BrowserPanel, CONTEXT, CanvasNotice, PUMP_EVERY, PUMP_IDLE, RestoreCard, canvas_notice,
        design_slug, host_label, pump_interval,
    };

    /// A page holding the keyboard keeps the pump at a display frame even
    /// though GPUI reports no active window; only an app in the background
    /// (no active window, no focused page) idles.
    #[test]
    fn pump_stays_fast_while_a_page_has_the_keyboard() {
        assert_eq!(pump_interval(false, true), PUMP_EVERY);
        assert_eq!(pump_interval(true, false), PUMP_EVERY);
        assert_eq!(pump_interval(true, true), PUMP_EVERY);
        assert_eq!(pump_interval(false, false), PUMP_IDLE);
    }

    /// The native page monitor's rule: the configured prefix, with or
    /// without modifiers, goes to the workspace; any other key, a repeat, a
    /// key while an input method composes, and every key with the leader
    /// off stay in the page.
    #[test]
    fn browser_page_leader_matches_only_the_configured_prefix() {
        use super::native_leader_stroke as stroke;
        use gpui_kit::Modifiers;
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let none = Modifiers::default();
        let key = |m, c, prefix| stroke(m, c, false, false, prefix).map(|k| k.key);
        assert_eq!(key(ctrl, "a", Some("ctrl-a")), Some("a".into()));
        assert_eq!(key(ctrl, " ", Some("ctrl-space")), Some("space".into()));
        assert_eq!(
            key(none, " ", Some("space")),
            Some("space".into()),
            "unmodified"
        );
        assert_eq!(
            key(none, "a", Some("space")),
            None,
            "typing stays in the page"
        );
        assert_eq!(key(ctrl, "b", Some("ctrl-a")), None);
        assert_eq!(key(none, "a", Some("ctrl-a")), None);
        assert_eq!(key(ctrl, "a", None), None, "leader off");
        assert_eq!(key(none, " ", None), None);
        assert!(
            stroke(none, " ", true, false, Some("space")).is_none(),
            "repeat"
        );
        assert!(
            stroke(none, " ", false, true, Some("space")).is_none(),
            "IME"
        );
        assert!(
            stroke(ctrl, "a", false, true, Some("ctrl-a")).is_none(),
            "IME"
        );
    }

    /// A page's native monitor follows the surface's current binding: one
    /// built before the binding gets it, and a rebind replaces the old one.
    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn browser_page_leader_rebinds_a_live_monitor(cx: &mut TestAppContext) {
        use super::PaneLeader;
        use gpui_kit::{AppContext as _, Modifiers};
        cx.update(gpui_kit::init);
        let surface = cx.new(|_| super::WebSurface::new("about:blank".into(), None));
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let leader = |name: &'static str| PaneLeader {
            prefix: Rc::new(std::cell::RefCell::new(Some("ctrl-a".into()))),
            enter: {
                let calls = calls.clone();
                Rc::new(move |_| calls.borrow_mut().push(name))
            },
        };
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        cx.update(|cx| {
            // What a native view built before any binding holds.
            let monitor = surface.read(cx).pane_leader.clone();
            surface.update(cx, |surface, _| surface.set_pane_leader(leader("old")));
            surface.update(cx, |surface, _| surface.set_pane_leader(leader("new")));
            let bound = monitor.borrow().clone().unwrap();
            assert!(bound.pressed(ctrl, "a", false, false));
        });
        assert_eq!(
            *calls.borrow(),
            ["new"],
            "the rebind replaces the stale binding"
        );
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn browser_pane_leader_only_forwards_the_live_prefix(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let calls = Rc::new(Cell::new(0));
        let (panel, cx) =
            cx.add_window_view(|_, cx| BrowserPanel::new("about:blank".into(), None, cx));
        panel.update_in(cx, |panel, _, cx| {
            let calls = calls.clone();
            panel.bind_pane_leader(move |_| calls.set(calls.get() + 1), cx);
            let leader = panel.surface.read(cx).pane_leader.borrow().clone().unwrap();
            let setting = crate::app::native_leader_setting(cx);
            let press = |key| {
                let key = gpui_kit::Keystroke::parse(key).unwrap();
                let chars = if key.key == "space" { " " } else { &key.key };
                leader.pressed(key.modifiers, chars, false, false)
            };
            *setting.borrow_mut() = Some("ctrl-a".into());
            assert!(!press("a"));
            assert!(!press("ctrl-space"));
            assert!(press("ctrl-a"));
            *setting.borrow_mut() = None;
            assert!(!press("ctrl-a"));
        });
        assert_eq!(calls.get(), 1);
    }

    /// Esc on a maximized card restores it and goes no further; on a card
    /// at its size it goes on to the window (whose Esc closes a screen).
    #[gpui::test]
    fn escape_restores_a_maximized_card_and_nothing_else(cx: &mut TestAppContext) {
        let passed_on = Rc::new(Cell::new(0));
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.bind_keys([KeyBinding::new("escape", RestoreCard, Some(CONTEXT))]);
            let passed_on = passed_on.clone();
            cx.on_action(move |_: &RestoreCard, _| passed_on.set(passed_on.get() + 1));
        });
        let (panel, cx) = cx
            .add_window_view(|_, cx| BrowserPanel::new("http://localhost:5173/".into(), None, cx));
        panel.update_in(cx, |panel, window, cx| panel.maximize(window, cx));
        cx.simulate_keystrokes("escape");
        assert!(!panel.read_with(cx, |panel, _| panel.is_maximized()));
        assert_eq!(passed_on.get(), 0);
        cx.simulate_keystrokes("escape");
        assert!(!panel.read_with(cx, |panel, _| panel.is_maximized()));
        assert_eq!(passed_on.get(), 1);
    }

    #[gpui::test]
    fn browser_occlusion_measures_the_drawn_header_tooltip(cx: &mut TestAppContext) {
        use gpui_kit::{Modifiers, point, px};
        cx.update(gpui_kit::init);
        let (panel, cx) =
            cx.add_window_view(|_, cx| BrowserPanel::new("http://localhost/".into(), None, cx));
        let geometry = panel.read_with(cx, |panel, _| panel.geometry.clone());
        let reload = cx.debug_bounds("Reload").expect("reload button");
        assert!(geometry.tooltip.get().is_none());
        cx.simulate_mouse_move(reload.center(), None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        let tip = geometry
            .tooltip
            .get()
            .expect("drawn tooltip has window bounds");
        assert!(tip.size.width > px(0.) && tip.size.height > px(0.));
        cx.simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(geometry.tooltip.get().is_none(), "dismissal frees the page");
    }

    /// A link the page opens in a new window loads in the card, and the
    /// header's address (what Copy copies and the editor starts from)
    /// follows it.
    #[gpui::test]
    fn a_page_opened_in_a_new_window_becomes_the_cards_address(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (panel, cx) =
            cx.add_window_view(|_, cx| BrowserPanel::new("http://localhost/".into(), None, cx));
        panel.read_with(cx, |panel, cx| {
            panel
                .surface()
                .read(cx)
                .request_popup("https://example.com/next")
        });
        cx.run_until_parked();
        panel.read_with(cx, |panel, _| {
            assert_eq!(panel.url(), "https://example.com/next")
        });
    }

    /// An address the web view can't load (a dev command's
    /// `localhost:${PORT}` placeholder) leaves the card as it was: the header
    /// keeps showing the page that is loaded, whether a navigation or a
    /// popup asked for it. A loadable address still takes the card.
    #[gpui::test]
    fn a_rejected_address_keeps_the_cards_address(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (panel, cx) = cx.add_window_view(|_, cx| {
            BrowserPanel::new("http://localhost:5173/".into(), Some("Design".into()), cx)
        });
        panel.update(cx, |panel, cx| {
            panel.navigate("http://localhost:${PORT}/".into(), None, cx)
        });
        panel.read_with(cx, |panel, cx| {
            assert_eq!(panel.url(), "http://localhost:5173/");
            assert!(panel.is_design());
            panel
                .surface()
                .read(cx)
                .request_popup("http://localhost:PORT/");
        });
        cx.run_until_parked();
        panel.read_with(cx, |panel, _| {
            assert_eq!(panel.url(), "http://localhost:5173/")
        });
        panel.update(cx, |panel, cx| {
            panel.navigate("http://localhost:3000/".into(), None, cx)
        });
        panel.read_with(cx, |panel, _| {
            assert_eq!(panel.url(), "http://localhost:3000/")
        });
    }

    #[test]
    fn canvas_notices_come_from_gentle_design_messages() {
        let open = canvas_notice("Design canvas: http://127.0.0.1:51234/tok/d/login/");
        assert_eq!(
            open,
            Some(CanvasNotice::Open {
                url: "http://127.0.0.1:51234/tok/d/login/".into(),
                refreshed: false
            })
        );
        // The browser-failed warning still carries the URL on its first line.
        let warned = canvas_notice(
            "Design canvas: http://localhost:4000/tok/\nThe browser could not be opened. Open the URL manually.",
        );
        assert_eq!(
            warned,
            Some(CanvasNotice::Open {
                url: "http://localhost:4000/tok/".into(),
                refreshed: false
            })
        );
        assert_eq!(
            canvas_notice("Design canvas refreshed: http://127.0.0.1:1/t/d/x/"),
            Some(CanvasNotice::Open {
                url: "http://127.0.0.1:1/t/d/x/".into(),
                refreshed: true
            })
        );
        assert_eq!(
            canvas_notice("Design canvas stopped."),
            Some(CanvasNotice::Stopped)
        );
        // Anything else, or a URL that isn't the loopback canvas, is ignored.
        assert_eq!(canvas_notice("No design canvas is running."), None);
        assert_eq!(canvas_notice("Design canvas: https://example.com/"), None);
        assert_eq!(canvas_notice("Design canvas: http://127.0.0.1:"), None);
        assert_eq!(
            design_slug("http://127.0.0.1:1/tok/d/login/"),
            Some("login")
        );
        assert_eq!(design_slug("http://127.0.0.1:1/tok/"), None);
        assert_eq!(host_label("http://localhost:3000/app"), "localhost:3000");
        assert_eq!(host_label("https://example.com/"), "example.com");
    }
}
