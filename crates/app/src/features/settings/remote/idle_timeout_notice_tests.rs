use super::{idle_timeout_row, remote};
use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window};

const DETAIL: &str = "Fixture machine refused the timeout: complete reason";
const ERROR: &str =
    "idle-timeout:fixture:error:Fixture machine refused the timeout: complete reason";
const TEXT: &str = "remote-error-detail:Fixture machine refused the timeout: complete reason";

struct TimeoutRow(remote::IdleTimeout);

impl Render for TimeoutRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        idle_timeout_row("fixture", &self.0, cx)
    }
}

#[gpui::test]
fn remote_machine_timeout_error_renders_complete_detail_and_clears_on_recovery(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (row, cx) = cx.add_window_view(|_, _| {
        let mut timeout = remote::IdleTimeout::default();
        timeout.error = Some(DETAIL.into());
        TimeoutRow(timeout)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(ERROR).is_some(), "machine error notice");
    assert!(cx.debug_bounds(TEXT).is_some(), "complete error detail");

    row.update(cx, |row, cx| {
        row.0.seconds = Some(300);
        row.0.error = None;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(ERROR).is_none(), "stale notice removed");
    assert!(cx.debug_bounds(TEXT).is_none(), "stale detail removed");
    assert!(cx.debug_bounds("idle-timeout:fixture").is_some());
}
