use super::{PhoneChecks, phone_check_step, phone_outcome};
use gpui_kit::component::button::Button;
use gpui_kit::{
    ClipboardItem, Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext,
    Window,
};

#[test]
fn remote_machine_display_name_preserves_custom_names() {
    use super::{remote, remote_machine_display_name};
    let mut local = remote::SavedMachine::this_machine();
    assert_eq!(
        remote_machine_display_name(&local, || "This machine".into()),
        "This machine"
    );
    assert_eq!(
        remote_machine_display_name(&local, || "Esta máquina".into()),
        "Esta máquina"
    );
    local.name = "Custom local".into();
    assert_eq!(
        remote_machine_display_name(&local, || "Esta máquina".into()),
        "Custom local"
    );
    local.fingerprint = "remote".into();
    assert_eq!(
        remote_machine_display_name(&local, || "Esta máquina".into()),
        "Custom local"
    );
}

#[gpui::test]
fn local_phone_status_describes_readiness_without_a_phone_address(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for (language, expected) in [
            ("en", "Local Phone access server is ready. To connect your phone, configure Tailscale Serve and check the link."),
            ("es", "El servidor local de acceso desde el teléfono está listo. Para conectar el teléfono, configura Tailscale Serve y comprueba el enlace."),
        ] {
            crate::shared::language::use_for_test(language, cx);
            assert_eq!(crate::shared::language::text(cx, "settings.remote.web.serving"), expected);
        }
    });
}

#[test]
fn phone_access_failure_messages_are_distinct_and_conservative() {
    use gentle_core::phone_serve::ServeError;
    use pi_rpc::remote::phone_serve::ProbeError;
    assert_eq!(
        super::phone_error_key(&ProbeError::Verification(ServeError::NoRoute)),
        "settings.remote.web.no_route"
    );
    assert_eq!(
        super::phone_error_key(&ProbeError::Unavailable),
        "settings.remote.web.probe_failed"
    );
    assert_eq!(
        super::phone_error_key(&ProbeError::Verification(ServeError::Unavailable)),
        "settings.remote.web.tailscale_unavailable"
    );
    assert_eq!(
        super::phone_error_key(&ProbeError::Verification(ServeError::Unsafe)),
        "settings.remote.web.unsafe_config"
    );
    assert_eq!(
        super::phone_error_key(&ProbeError::Changed),
        "settings.remote.web.unsafe_config"
    );
}

const FIRST: &str = "http://127.0.0.1:47472/fixture-first";
const SECOND: &str = "http://127.0.0.1:47472/fixture-second";
const URL: &str = "https://fixture.example.ts.net/";

struct Card {
    target: &'static str,
    checks: PhoneChecks,
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let copy = cx.listener(|this, token: &u64, _, cx| {
            if let Some(url) = this.checks.copy_url(this.target, *token) {
                cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned()));
            }
        });
        phone_check_step(
            Button::new("test-check-serve"),
            phone_outcome(&self.checks, self.target, copy, cx),
            cx,
        )
    }
}

fn open(cx: &mut TestAppContext) -> (gpui_kit::Entity<Card>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    cx.add_window_view(|_, _| Card {
        target: FIRST,
        checks: PhoneChecks::default(),
    })
}

#[gpui::test]
fn phone_access_success_renders_qr_and_copies_the_verified_url(cx: &mut TestAppContext) {
    let (card, cx) = open(cx);
    card.update(cx, |this, cx| {
        let token = this.checks.start(FIRST.to_owned());
        this.checks.complete(FIRST, token, Ok(URL.to_owned()));
        cx.notify();
    });
    cx.run_until_parked();
    let check = cx.debug_bounds("remote-phone-check-action").unwrap();
    let qr = cx.debug_bounds("remote-phone-qr").unwrap();
    let link = cx.debug_bounds("remote-copy-phone-link").unwrap();
    assert!(qr.origin.y >= check.origin.y + check.size.height);
    assert!(link.origin.y >= check.origin.y + check.size.height);
    let copy = cx.debug_bounds("remote-copy-phone-link").unwrap().center();
    cx.simulate_click(copy, Modifiers::none());
    cx.run_until_parked();
    cx.update(|_, app| {
        assert_eq!(
            app.read_from_clipboard().and_then(|item| item.text()),
            Some(URL.to_owned())
        );
    });
}

#[gpui::test]
fn phone_access_failed_recheck_removes_qr_and_copy(cx: &mut TestAppContext) {
    let (card, cx) = open(cx);
    let first = card.update(cx, |this, cx| {
        let token = this.checks.start(FIRST.to_owned());
        this.checks.complete(FIRST, token, Ok(URL.to_owned()));
        cx.notify();
        token
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("remote-phone-qr").is_some());
    assert!(cx.debug_bounds("remote-copy-phone-link").is_some());
    let next = card.update(cx, |this, cx| {
        let token = this.checks.start(FIRST.to_owned());
        assert_eq!(this.checks.copy_url(FIRST, first), None);
        cx.notify();
        token
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("remote-phone-qr").is_none());
    assert!(cx.debug_bounds("remote-copy-phone-link").is_none());
    card.update(cx, |this, cx| {
        this.checks.complete(
            FIRST,
            next,
            Err(pi_rpc::remote::phone_serve::ProbeError::Unavailable),
        );
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("remote-phone-unverified").is_some());
    assert!(cx.debug_bounds("remote-error-notice").is_some());
    assert!(cx.debug_bounds("remote-phone-qr").is_none());
    assert!(cx.debug_bounds("remote-copy-phone-link").is_none());
}

#[gpui::test]
fn phone_access_failure_notice_fits_at_interface_sizes(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let (card, cx) = open(cx);
    card.update(cx, |this, cx| {
        let token = this.checks.start(FIRST.to_owned());
        this.checks.complete(
            FIRST,
            token,
            Err(pi_rpc::remote::phone_serve::ProbeError::Unavailable),
        );
        cx.notify();
    });
    for width in [320., 960.] {
        for rem in [12.8, 16., 24.] {
            cx.simulate_resize(size(px(width), px(900.)));
            cx.update(|window, _| window.set_rem_size(px(rem)));
            cx.run_until_parked();
            let notice = cx.debug_bounds("remote-error-notice").unwrap();
            assert!(notice.size.width > px(0.) && notice.size.height > px(0.));
            assert!(notice.origin.x >= px(0.));
            assert!(notice.origin.x + notice.size.width <= px(width));
        }
    }
}

struct ErrorCard(&'static str);

impl Render for ErrorCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        super::error_notice(self.0)
    }
}

#[gpui::test]
fn remote_error_notice_keeps_full_detail_and_wraps(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    const DETAIL: &str = "Fixture error: the complete external detail contains several words and ends with a distinctive suffix";
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| ErrorCard(DETAIL));
    let selector = format!("remote-error-detail:{DETAIL}").leak();
    cx.simulate_resize(size(px(960.), px(900.)));
    cx.run_until_parked();
    let wide = cx.debug_bounds(selector).expect("complete detail visible");
    cx.simulate_resize(size(px(320.), px(900.)));
    cx.run_until_parked();
    let narrow = cx
        .debug_bounds(selector)
        .expect("complete detail visible at narrow width");
    assert!(
        narrow.size.height > wide.size.height,
        "long detail should wrap"
    );
    assert!(narrow.origin.x + narrow.size.width <= px(320.));
}

#[gpui::test]
fn phone_access_stale_completion_does_not_restore_a_qr_or_copy(cx: &mut TestAppContext) {
    let (card, cx) = open(cx);
    card.update(cx, |this, cx| {
        let old = this.checks.start(FIRST.to_owned());
        this.target = SECOND;
        this.checks.invalidate_unless(Some(SECOND));
        this.target = FIRST;
        this.checks.start(FIRST.to_owned());
        this.checks.complete(FIRST, old, Ok(URL.to_owned()));
        assert_eq!(this.checks.copy_url(FIRST, old), None);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("remote-phone-qr").is_none());
    assert!(cx.debug_bounds("remote-copy-phone-link").is_none());
    assert!(cx.debug_bounds("remote-phone-unverified").is_none());
}
