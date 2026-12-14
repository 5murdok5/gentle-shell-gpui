//! How agent tabs show the agent's task list (Configuration › Appearance),
//! saved in the app's `settings.json` (`gentle_core::todo_view`).

use gentle_core::todo_view::{
    CORNER_KEY, Corner, STYLE_KEY, TAB_PROGRESS_KEY, TOASTS_KEY, TodoStyle, flag_from_json,
};
use gpui_kit::{App, Context, Global, Subscription};

#[derive(Clone, Copy, Default)]
struct TodoChoice {
    style: TodoStyle,
    corner: Corner,
    tab_progress: bool,
    toasts: bool,
}

impl Global for TodoChoice {}

/// Read the saved choice.
pub fn init(cx: &mut App) {
    let read = |key| {
        crate::shared::themes::store_path()
            .and_then(|path| crate::shared::themes::read_key(&path, key))
    };
    cx.set_global(TodoChoice {
        style: TodoStyle::from_json(read(STYLE_KEY).as_ref()),
        corner: Corner::from_json(read(CORNER_KEY).as_ref()),
        tab_progress: flag_from_json(read(TAB_PROGRESS_KEY).as_ref()),
        toasts: flag_from_json(read(TOASTS_KEY).as_ref()),
    });
}

fn choice(cx: &App) -> TodoChoice {
    cx.try_global::<TodoChoice>().copied().unwrap_or_default()
}

pub fn style(cx: &App) -> TodoStyle {
    choice(cx).style
}

pub fn corner(cx: &App) -> Corner {
    choice(cx).corner
}

/// A ring on the agent's tab shows how far its list is.
pub fn tab_progress(cx: &App) -> bool {
    choice(cx).tab_progress
}

/// A notice when a task finishes.
pub fn toasts(cx: &App) -> bool {
    choice(cx).toasts
}

/// Redraw `T` when the choice changes: panes are cached views, so a window
/// refresh alone doesn't draw an open tab again.
pub fn follow<T: 'static>(cx: &mut Context<T>) -> Subscription {
    cx.observe_global::<TodoChoice>(|_, cx| cx.notify())
}

#[cfg(test)]
pub(super) fn set_test_style(style: TodoStyle, cx: &mut App) {
    update(cx, |c| c.style = style);
}

#[cfg(test)]
pub(crate) fn set_test_toasts(on: bool, cx: &mut App) {
    update(cx, |c| c.toasts = on);
}

pub fn set_style(style: TodoStyle, cx: &mut App) {
    update(cx, |c| c.style = style);
    save(STYLE_KEY, style.to_json());
}

pub fn set_corner(corner: Corner, cx: &mut App) {
    update(cx, |c| c.corner = corner);
    save(CORNER_KEY, corner.to_json());
}

pub fn set_tab_progress(on: bool, cx: &mut App) {
    update(cx, |c| c.tab_progress = on);
    cx.refresh_windows();
    save(TAB_PROGRESS_KEY, on.into());
}

pub fn set_toasts(on: bool, cx: &mut App) {
    update(cx, |c| c.toasts = on);
    save(TOASTS_KEY, on.into());
}

fn update(cx: &mut App, change: impl FnOnce(&mut TodoChoice)) {
    let mut next = choice(cx);
    change(&mut next);
    cx.set_global(next);
}

/// Written at once (a click, a small file), so writes can't land out of
/// order.
fn save(key: &str, value: serde_json::Value) {
    if let Some(path) = crate::shared::themes::store_path()
        && let Err(err) = crate::shared::themes::write_key(&path, key, value)
    {
        eprintln!("gentle-shell-gpui: could not save the task list setting: {err}");
    }
}
