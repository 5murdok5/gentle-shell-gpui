use super::{HostOffer, HostPart, language};
use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window, div};

const EXISTING: &str = "settings.remote.machines.windows_host_exists";
const UNVERIFIED: &str = "settings.remote.machines.windows_host_unverified";
const GENERIC: &str = "settings.remote.machines.host_windows";
const ACTIVE: &str = "settings.remote.machines.windows_host_active";
const PENDING: &str = "settings.remote.machines.windows_host_confirmation_pending";
const UPDATE: &str = "settings.remote.machines.windows_host_update_required";

struct HostRow(HostPart);

impl Render for HostRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (action, guidance) = self.0.row_elements(0, "fixture", true, cx);
        use gpui_kit::ParentElement as _;
        div().children(action).children(guidance)
    }
}

fn assert_host_row(
    cx: &mut TestAppContext,
    offer: HostOffer,
    blocked_reason: Option<&'static str>,
    is_host: bool,
    expected_guidance: Option<&str>,
    expected_action: bool,
) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| {
        HostRow(HostPart {
            offer,
            blocked_reason,
            is_host,
        })
    });
    cx.run_until_parked();
    for key in [EXISTING, UNVERIFIED, GENERIC, ACTIVE, PENDING, UPDATE] {
        let label = cx.update(|_, cx| language::text(cx, key));
        // GPUI's test selector API requires a static lifetime.
        let selector = format!("remote-host-guidance:{label}").leak();
        assert_eq!(
            cx.debug_bounds(selector).is_some(),
            expected_guidance == Some(key),
            "rendered guidance for {key}",
        );
    }
    assert_eq!(
        cx.debug_bounds("remote-make-host").is_some(),
        expected_action
    );
    assert_eq!(
        cx.debug_bounds("remote-retry-first-host").is_some(),
        expected_guidance == Some(PENDING)
    );
}

#[gpui::test]
fn host_offer_pending_retry_click_resolves_same_attempt(cx: &mut TestAppContext) {
    use crate::features::remote;
    use gentle_core::remote_machines::{Machine, THIS_MACHINE};
    use gpui_kit::Modifiers;
    use pi_rpc::remote::{Connection, Stream};
    use serde_json::json;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    // The remote and its files belong only to this test, never the real app.
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "gentle-host-offer-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    )));
    std::fs::create_dir(&scratch.0).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (app, _) = listener.accept().unwrap();
    let app = Connection::plain(Stream::Tcp(app), "here".into()).unwrap();
    let peer = Connection::plain(Stream::Tcp(peer), "server".into()).unwrap();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        remote::load(None, Some(scratch.0.clone()), false, cx);
        remote::serve_machine(
            Machine::this_machine(),
            app,
            &json!({"type":"hello", "version":1, "os":"windows", "firstHostRecovery":true}),
            Vec::new(),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|cx| remote::make_host(THIS_MACHINE, cx)).unwrap();
    let incoming = peer.incoming();
    let deadline = Instant::now() + Duration::from_secs(5);
    let apply = loop {
        if let Ok(message) = incoming.try_recv()
            && message["type"] == "first_host_apply"
        {
            break message;
        }
        assert!(Instant::now() < deadline, "no first host apply");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    };
    let (_, cx) = cx.add_window_view(|_, _| {
        HostRow(HostPart {
            offer: HostOffer::Windows,
            blocked_reason: Some(PENDING),
            is_host: false,
        })
    });
    cx.run_until_parked();
    let button = cx
        .debug_bounds("remote-retry-first-host")
        .expect("retry button");
    cx.simulate_click(button.center(), Modifiers::none());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut resolves = Vec::new();
    while Instant::now() < deadline {
        cx.run_until_parked();
        while let Ok(message) = incoming.try_recv() {
            assert_ne!(message["type"], "first_host_apply", "promotion resent");
            if message["type"] == "first_host_resolve" {
                resolves.push(message);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(resolves.len(), 1);
    assert_eq!(resolves[0]["key"], apply["key"]);
    assert_ne!(resolves[0]["id"], apply["id"]);
}

#[gpui::test]
fn host_offer_pending_retry_fits_narrow_and_wide_at_interface_sizes(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};

    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| {
        HostRow(HostPart {
            offer: HostOffer::Windows,
            blocked_reason: Some(PENDING),
            is_host: false,
        })
    });
    for width in [320., 960.] {
        for rem in [12.8, 16., 24.] {
            cx.simulate_resize(size(px(width), px(900.)));
            cx.update(|window, _| window.set_rem_size(px(rem)));
            cx.run_until_parked();
            let bounds = cx
                .debug_bounds("remote-retry-first-host")
                .expect("pending retry is rendered");
            assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
            assert!(bounds.origin.x >= px(0.) && bounds.origin.y >= px(0.));
            assert!(bounds.origin.x + bounds.size.width <= px(width));
            assert!(bounds.origin.y + bounds.size.height <= px(900.));
        }
    }
}

#[gpui::test]
fn host_offer_shows_existing_server_reason(cx: &mut TestAppContext) {
    assert_host_row(
        cx,
        HostOffer::Windows,
        Some(EXISTING),
        false,
        Some(EXISTING),
        false,
    );
}

#[gpui::test]
fn host_offer_shows_unverified_reason(cx: &mut TestAppContext) {
    assert_host_row(
        cx,
        HostOffer::Windows,
        Some(UNVERIFIED),
        false,
        Some(UNVERIFIED),
        false,
    );
}

#[gpui::test]
fn host_offer_keeps_active_windows_guidance(cx: &mut TestAppContext) {
    assert_host_row(
        cx,
        HostOffer::Windows,
        Some(EXISTING),
        true,
        Some(ACTIVE),
        false,
    );
}

#[gpui::test]
fn host_offer_keeps_generic_windows_guidance(cx: &mut TestAppContext) {
    assert_host_row(cx, HostOffer::Windows, None, false, Some(GENERIC), false);
}

#[gpui::test]
fn host_offer_shows_pending_even_when_host_is_known(cx: &mut TestAppContext) {
    assert_host_row(
        cx,
        HostOffer::Windows,
        Some(PENDING),
        true,
        Some(PENDING),
        false,
    );
}

#[gpui::test]
fn host_offer_shows_update_required(cx: &mut TestAppContext) {
    assert_host_row(
        cx,
        HostOffer::Windows,
        Some(UPDATE),
        false,
        Some(UPDATE),
        false,
    );
}

#[gpui::test]
fn host_offer_renders_the_make_host_action_when_offered(cx: &mut TestAppContext) {
    assert_host_row(cx, HostOffer::Offered, None, false, None, true);
}
