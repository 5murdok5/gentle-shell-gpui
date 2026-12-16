//! Paths the agent names, on disk: code spans in its answers, after Tern's
//! (the folder muted and the name in the foreground, on the code spans'
//! backing), and the subject of its file tools' cards. Click one to open
//! it in the file viewer (or, ⌘/Ctrl-click, its default app when that is
//! safe: [`gentle_core::system_open`]); right-click to open, reveal it or
//! copy its path. A span that only looks like a path (`origin/dev`, a
//! domain) stays a plain code span: the TextView plugin claims a span when
//! it names something that exists ([`gentle_core::markdown::paths`] says
//! where to look).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gentle_core::markdown::paths;
use gentle_core::system_open::safe_to_open;
use gentle_core::transcript::{Item, ToolStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    markdown_ast::Node,
};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::{SessionEvent, SessionView};
use crate::features::files::REVEAL;
use crate::shared::{language, ui};

const NAME: &str = "answer-path";

/// How long a lookup stands before the disk is asked again: streaming
/// reparses an answer's last block per chunk, and a file the agent names
/// before writing it shows once it's there.
const RECHECK: Duration = Duration::from_secs(5);
const MAX_SEEN: usize = 512;

/// The places the answers of a tab name, under its folder: whether each
/// exists, asked once per [`RECHECK`] (parsing runs off the main thread;
/// rendering never touches the disk). A finished tool may have just made
/// one: [`PathLookup::forget_missing`].
pub(in crate::features::session) struct PathLookup {
    cwd: PathBuf,
    home: Option<PathBuf>,
    seen: Mutex<HashMap<String, (Instant, Option<Found>)>>,
}

/// A span that names something on disk.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub dir: bool,
    /// The system's default app (the file manager, for a folder) may open
    /// it: [`safe_to_open`] for its name and its target's, and not an
    /// executable file.
    pub system_open: bool,
}

impl PathLookup {
    pub(in crate::features::session) fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            home: dirs::home_dir(),
            seen: Mutex::default(),
        }
    }

    fn find(&self, text: &str) -> Option<Found> {
        let span = paths::resolve(text, &self.cwd, self.home.as_deref())?;
        {
            let seen = self.seen.lock().ok()?;
            if let Some((at, found)) = seen.get(text)
                && at.elapsed() < RECHECK
            {
                return found.clone();
            }
        }
        let found = probe_path(span);
        if let Ok(mut seen) = self.seen.lock() {
            Self::cache_insert(&mut seen, text.to_string(), Instant::now(), found.clone());
        }
        found
    }

    /// Forget the places found missing: a tool that just finished may have
    /// made one, and the answer that names it next asks the disk again.
    pub(in crate::features::session) fn forget_missing(&self) {
        if let Ok(mut seen) = self.seen.lock() {
            seen.retain(|_, (_, found)| found.is_some());
        }
    }

    fn cache_insert(
        seen: &mut HashMap<String, (Instant, Option<Found>)>,
        key: String,
        at: Instant,
        found: Option<Found>,
    ) {
        if seen.len() >= MAX_SEEN && !seen.contains_key(&key) {
            seen.retain(|_, (ts, _)| at.saturating_duration_since(*ts) < RECHECK);
            if seen.len() >= MAX_SEEN {
                let mut entries: Vec<(String, Instant)> =
                    seen.iter().map(|(k, (ts, _))| (k.clone(), *ts)).collect();
                entries.sort_by_key(|(_, ts)| *ts);
                for (old_key, _) in entries.into_iter().take(MAX_SEEN / 2) {
                    seen.remove(&old_key);
                }
            }
        }
        seen.insert(key, (at, found));
    }
}

/// Ask the disk about `span` (off the main thread).
fn probe_path(span: paths::SpanPath) -> Option<Found> {
    let meta = std::fs::metadata(&span.path).ok()?;
    let dir = meta.is_dir();
    // Opening a symlink opens its target: its name has to pass too.
    let system_open = !executable(&meta)
        && safe_to_open(&span.path, dir)
        && std::fs::canonicalize(&span.path).is_ok_and(|target| safe_to_open(&target, dir));
    Some(Found {
        path: span.path,
        line: span.line,
        dir,
        system_open,
    })
}

/// A file with an execute permission bit: opening it may run it.
fn executable(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

/// What a file tool's card links: the place its `path` argument names, as
/// found the last time the argument or the tool's status changed
/// ([`SessionView::sync_tool_paths`]).
pub(in crate::features::session) struct ToolPath {
    arg: String,
    status: ToolStatus,
    pub(super) found: Option<Rc<Found>>,
}

/// A file tool's (`read`, `edit`, `write`, `ls`) `path` argument and status.
fn tool_path(item: &Item) -> Option<(&str, ToolStatus)> {
    let Item::Tool {
        name, args, status, ..
    } = item
    else {
        return None;
    };
    if !matches!(name.as_str(), "read" | "edit" | "write" | "ls") {
        return None;
    }
    let arg = args["path"].as_str().filter(|arg| !arg.trim().is_empty())?;
    Some((arg, *status))
}

impl SessionView {
    /// Look up, off the main thread, the paths of the file tools from item
    /// `from` on whose argument or status changed (a written file exists
    /// once its write is done); their cards link what is found, so drawing
    /// one only reads [`Self::tool_paths`].
    pub(in crate::features::session) fn sync_tool_paths(
        &mut self,
        from: usize,
        reset: bool,
        cx: &mut Context<Self>,
    ) {
        if reset {
            self.tool_paths.clear();
        }
        let items = &self.transcript.items;
        self.tool_paths.retain(|&ix, _| ix < items.len());
        for (ix, item) in items.iter().enumerate().skip(from) {
            let known = self.tool_paths.get(&ix);
            let span = match tool_path(item) {
                Some((arg, status))
                    if known.is_some_and(|known| known.arg == arg && known.status == status) =>
                {
                    continue;
                }
                Some((arg, status)) => {
                    paths::resolve_tool_path(arg, &self.paths.cwd, self.paths.home.as_deref())
                        .map(|span| (arg, status, span))
                }
                None => None,
            };
            let Some((arg, status, span)) = span else {
                self.tool_paths.remove(&ix);
                continue;
            };
            // Until the disk answers, the card keeps the link it had.
            let found = known
                .filter(|known| known.arg == arg)
                .and_then(|known| known.found.clone());
            let arg = arg.to_string();
            self.tool_paths.insert(
                ix,
                ToolPath {
                    arg: arg.clone(),
                    status,
                    found,
                },
            );
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move { probe_path(span) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(known) = this.tool_paths.get_mut(&ix)
                        && known.arg == arg
                        && known.status == status
                        && known.found.as_deref() != found.as_ref()
                    {
                        known.found = found.map(Rc::new);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

/// The plugin a tab's Markdown views take (see `SessionView::markdown_view`).
pub(super) struct AnswerPaths {
    pub lookup: Arc<PathLookup>,
    pub view: WeakEntity<SessionView>,
}

impl MarkdownPlugin for AnswerPaths {
    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineCode(code) = node else {
            return None;
        };
        let found = self.lookup.find(&code.value)?;
        // Plain copy takes the path; the Markdown source (with its
        // backticks) is filled in by the view.
        Some(MarkdownNode::new(NAME, found).text(code.value.clone()))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let found = node.data::<Found>()?.clone();
        let (folder, name) = paths::split(node.as_text());
        let id = node.source_range().map_or(0, |range| range.start);
        let view = self.view.clone();
        // The code span's box (`TextView` draws a code run at 7/8 of the
        // text size, its box hugging the glyphs): 4 px aside, the theme's
        // small radius, its text on the line's baseline.
        let size = context.font_size() * 0.875;
        let line_height = size * 1.25;
        let family = ui::mono();
        let font_id = window.text_system().resolve_font(&font(family.clone()));
        // Where a line of text puts its baseline (half the leading above
        // the ascent); the font tables give the descent negative.
        let ascent = window.text_system().ascent(font_id, size);
        let descent = window.text_system().descent(font_id, size).abs();
        let baseline = (line_height - ascent - descent) / 2. + ascent;
        // Its own id: a plain div's hover doesn't take inside the flow.
        let chip = div()
            .id("chip")
            .flex()
            .min_w_0()
            .max_w(rems(24.))
            .px(px(4.))
            .rounded(gpui_kit::base::Theme::global(cx).tokens.radius.sm)
            .bg(ui::code_backing())
            .font_family(family)
            .text_size(size)
            .line_height(line_height)
            .hover(|chip| chip.text_decoration_1())
            .when(!folder.is_empty(), |chip| {
                chip.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(ui::muted())
                        .child(SharedString::from(folder.to_string())),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_color(ui::fg())
                    .child(SharedString::from(name.to_string())),
            );
        // A link: the pointer, a thin underline on hover (each part in its
        // color), a click opens it; dragging across still selects. The
        // menu sits outside the chip (its mono and underline stay there),
        // in the interface font, as the app's other menus.
        let (open, menu_view) = (found.clone(), view.clone());
        let span = div()
            .id((NAME, id))
            .debug_selector(move || format!("{NAME}-{id}"))
            .role(Role::Link)
            .aria_label(match found.line {
                Some(line) => format!("{}:{line}", found.path.display()),
                None => found.path.display().to_string(),
            })
            .flex()
            .cursor_pointer()
            .font_family(cx.theme().font_family.clone())
            .child(chip)
            .on_click(move |event, _, cx| {
                open_path(&open, system_open_modifier(event.modifiers()), &view, cx);
            })
            .context_menu(move |menu, _, cx| menu_for(menu, &found, &menu_view, cx));
        Some(InlineElement::new(span).with_baseline(baseline))
    }
}

/// Platform-appropriate modifier for opening a path in the system's default app
/// (`Cmd` on macOS so `Ctrl+click` keeps its secondary-click convention; `Ctrl` elsewhere).
pub(super) fn system_open_modifier(modifiers: Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control
    }
}

/// A click on a path: a file opens in the file viewer (at its line) or,
/// `with_system` (⌘-click on macOS, Ctrl-click elsewhere), in its default
/// app; a folder in the file manager. A path its default app might run
/// ([`Found::system_open`]) never goes to the system: a file opens in the
/// viewer, a folder (maybe an app bundle) is revealed.
pub(super) fn open_path(
    found: &Found,
    with_system: bool,
    view: &WeakEntity<SessionView>,
    cx: &mut App,
) {
    match (found.dir, found.system_open) {
        (true, true) => cx.open_with_system(&found.path),
        (true, false) => cx.reveal_path(&found.path),
        (false, true) if with_system => cx.open_with_system(&found.path),
        (false, _) => {
            let open = SessionEvent::OpenFile {
                path: found.path.clone(),
                line: found.line,
            };
            let _ = view.update(cx, |_, cx| cx.emit(open));
        }
    }
}

/// Tern's menu for a path: open it (here for a file; a folder opens in the
/// file manager, which is also its default app), reveal it, copy it. A
/// path its default app might run has no item that hands it to the
/// system: a file still opens in the viewer, a folder is only revealed.
pub(super) fn menu_for(
    menu: gpui_kit::component::menu::PopupMenu,
    found: &Found,
    view: &WeakEntity<SessionView>,
    cx: &App,
) -> gpui_kit::component::menu::PopupMenu {
    let open = {
        let (found, view) = (found.clone(), view.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| open_path(&found, false, &view, cx)
    };
    let menu = match (found.dir, found.system_open) {
        (true, false) => menu,
        (true, true) => menu.item(
            PopupMenuItem::new(language::text(cx, "session.paths.open_folder"))
                .icon(Icon::new(IconName::FolderOpen))
                .on_click(open),
        ),
        (false, _) => menu.item(
            PopupMenuItem::new(language::text(cx, "session.paths.open_file"))
                .icon(Icon::new(IconName::File))
                .on_click(open),
        ),
    };
    let menu = if !found.dir && found.system_open {
        let path = found.path.clone();
        menu.item(
            PopupMenuItem::new(language::text(cx, "session.paths.open_default"))
                .icon(Icon::new(IconName::ArrowUpRight))
                .on_click(move |_, _, cx| cx.open_with_system(&path)),
        )
    } else {
        menu
    };
    let path = found.path.clone();
    let reveal = move |_: &ClickEvent, _: &mut Window, cx: &mut App| cx.reveal_path(&path);
    let path = found.path.display().to_string();
    let copy = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
    };
    menu.item(
        PopupMenuItem::new(REVEAL)
            .icon(Icon::new(IconName::FolderInput))
            .on_click(reveal),
    )
    .item(
        PopupMenuItem::new(language::text(cx, "session.paths.copy_path"))
            .icon(Icon::new(IconName::Copy))
            .on_click(copy),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::component::text::{TextView, TextViewState};
    use gpui_kit::{
        AppContext as _, Entity, FocusHandle, InteractiveElement as _, Modifiers, MouseButton,
        ParentElement as _, Render, Styled as _, WeakEntity, point, px,
    };

    use super::{AnswerPaths, PathLookup};

    struct Answer {
        state: Entity<TextViewState>,
        lookup: Arc<PathLookup>,
        focus: FocusHandle,
    }

    impl Render for Answer {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div()
                .id("focus")
                .track_focus(&self.focus)
                .w(px(600.))
                .child(
                    gpui_kit::div().debug_selector(|| "answer".into()).child(
                        TextView::new(&self.state)
                            .selectable(true)
                            .plugin(AnswerPaths {
                                lookup: self.lookup.clone(),
                                view: WeakEntity::new_invalid(),
                            }),
                    ),
                )
        }
    }

    #[gpui::test]
    fn a_path_that_exists_shows_as_one_and_copies_as_text(cx: &mut gpui_kit::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("answer-paths-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("build/ui.js"), "").unwrap();
        let source = "see `build/ui.js` and `origin/dev` now";
        cx.update(gpui_kit::init);
        let lookup = Arc::new(PathLookup::new(dir.clone()));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let view = cx.new(|cx| Answer {
                state: cx.new(|cx| TextViewState::markdown(source, cx)),
                lookup,
                focus,
            });
            gpui_kit::base::Root::new(view, window, cx)
        });
        cx.run_until_parked();
        // `debug_bounds` takes a `'static` selector.
        let path_at = |text: &str| {
            format!("{}-{}", super::NAME, source.find(text).unwrap()).leak() as &'static str
        };
        assert!(cx.debug_bounds(path_at("`build/ui.js`")).is_some());
        // A branch looks like a path but names nothing here: a code span.
        assert!(cx.debug_bounds(path_at("`origin/dev`")).is_none());

        let bounds = cx.debug_bounds("answer").unwrap();
        let (start, end) = (
            point(bounds.left() + px(1.), bounds.center().y),
            point(bounds.right() - px(1.), bounds.center().y),
        );
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        });
        cx.run_until_parked();
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(
            copied.as_deref(),
            Some("see build/ui.js and origin/dev now")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_lookup_cache_is_bounded() {
        let mut map = super::HashMap::new();
        let now = super::Instant::now();
        for i in 0..(super::MAX_SEEN + 10) {
            PathLookup::cache_insert(&mut map, format!("src/file_{i}.rs"), now, None);
        }
        assert!(map.len() <= super::MAX_SEEN);
    }

    /// Only what its name and its target's allow, and not a file with an
    /// execute bit, goes to the system's default app.
    #[test]
    fn only_safe_places_open_in_their_default_app() {
        let dir = std::env::temp_dir().join(format!("system-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Tool.app")).unwrap();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        for name in ["notes.md", "setup.py"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let opens = |name: &str| {
            let span = gentle_core::markdown::paths::SpanPath {
                path: dir.join(name),
                line: None,
            };
            super::probe_path(span).expect("exists").system_open
        };
        assert!(opens("notes.md"));
        assert!(opens("docs"));
        assert!(!opens("setup.py"));
        assert!(!opens("Tool.app"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // A script named like a document runs all the same.
            std::fs::write(dir.join("run.txt"), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(dir.join("run.txt"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            assert!(!opens("run.txt"));
            // A link named like a document opens what it points to.
            std::os::unix::fs::symlink(dir.join("setup.py"), dir.join("link.md")).unwrap();
            assert!(!opens("link.md"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
