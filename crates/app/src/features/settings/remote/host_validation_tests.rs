use super::{
    Field, RemoteHost, apply_valid_remote_draft, dispatch_host_switch, switch_host, validation_key,
    validation_text,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    TestAppContext, Window, div,
};

struct HostFixture {
    inputs: [Entity<InputState>; 3],
    refused: [Option<&'static str>; 3],
    saved: RemoteHost,
    sent: Vec<RemoteHost>,
}

impl Render for HostFixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl HostFixture {
    fn switch(&mut self, enabled: bool, cx: &mut App) {
        dispatch_host_switch(
            self.saved.clone(),
            enabled,
            &self.inputs,
            &mut self.refused,
            cx,
            |setting, _| {
                self.saved = setting.clone();
                self.sent.push(setting);
            },
        );
    }
}

struct BlurFixture {
    inputs: [Entity<InputState>; 3],
    refused: [Option<&'static str>; 3],
    saved: RemoteHost,
    sent: Vec<RemoteHost>,
    blurs: usize,
    _subscriptions: Vec<gpui_kit::Subscription>,
}

impl Render for BlurFixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::component::v_flex().children(self.inputs.iter().enumerate().map(|(i, input)| {
            div()
                .debug_selector(move || format!("blur-input-{i}"))
                .child(Input::new(input))
        }))
    }
}

impl BlurFixture {
    fn on_blur(&mut self, field: Field, cx: &mut Context<Self>) {
        self.blurs += 1;
        let drafts = self
            .inputs
            .each_ref()
            .map(|input| input.read(cx).value().to_string());
        let (applied, reason) = apply_valid_remote_draft(
            self.saved.clone(),
            field,
            drafts.each_ref().map(String::as_str),
        );
        self.refused[field.index()] = reason;
        if let Some(setting) = applied {
            self.saved = setting.clone();
            self.sent.push(setting);
        }
    }
    fn switch(&mut self, enabled: bool, cx: &mut App) {
        dispatch_host_switch(
            self.saved.clone(),
            enabled,
            &self.inputs,
            &mut self.refused,
            cx,
            |setting, _| {
                self.saved = setting.clone();
                self.sent.push(setting);
            },
        );
    }
}

#[gpui::test]
fn blur_before_rejected_switch_never_dispatches(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let inputs = ["0.0.0.0", "47470", "fixture.local"].map(|text| {
            cx.new(|cx| {
                let mut input = InputState::new(window, cx);
                input.set_value(text, window, cx);
                input
            })
        });
        let subscriptions = Field::ALL
            .into_iter()
            .zip(&inputs)
            .map(|(field, input)| {
                cx.subscribe(
                    input,
                    move |this: &mut BlurFixture, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Blur) {
                            this.on_blur(field, cx);
                        }
                    },
                )
            })
            .collect();
        BlurFixture {
            inputs,
            refused: [None; 3],
            saved: RemoteHost::off("fixture.local"),
            sent: Vec::new(),
            blurs: 0,
            _subscriptions: subscriptions,
        }
    });
    view.update_in(cx, |_, window, _| window.activate_window());
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| {
        this.inputs[1].update(cx, |input, cx| input.set_value("0", window, cx));
        this.inputs[0].update(cx, |input, cx| input.set_value("127.0.0.1", window, cx));
    });
    cx.run_until_parked();
    let first = cx
        .debug_bounds("blur-input-0")
        .expect("first input rendered");
    cx.simulate_click(first.center(), gpui_kit::Modifiers::none());
    cx.run_until_parked();
    let second = cx
        .debug_bounds("blur-input-2")
        .expect("second input rendered");
    cx.simulate_click(second.center(), gpui_kit::Modifiers::none());
    cx.run_until_parked();
    view.update(cx, |this, cx| {
        assert!(
            this.blurs > 0,
            "fixture must deliver a real InputEvent::Blur"
        );
        this.switch(true, cx);
        assert!(
            this.sent.is_empty(),
            "invalid drafts must not dispatch on blur or enable"
        );
        assert_eq!(this.saved, RemoteHost::off("fixture.local"));
    });
}

#[test]
fn correcting_invalid_draft_applies_all_pending_valid_edits() {
    let saved = RemoteHost::off("fixture.local");
    let (rejected, _) = apply_valid_remote_draft(
        saved.clone(),
        Field::Address,
        ["127.0.0.1", "0", "fixture.local"],
    );
    assert!(rejected.is_none());
    let (applied, _) =
        apply_valid_remote_draft(saved, Field::Port, ["127.0.0.1", "1234", "fixture.local"]);
    let applied = applied.unwrap();
    assert_eq!(applied.listen.to_string(), "127.0.0.1");
    assert_eq!(applied.port, 1234);
}

#[test]
fn valid_field_is_applied_when_all_drafts_are_valid() {
    let saved = RemoteHost::off("fixture.local");
    let (applied, error) =
        apply_valid_remote_draft(saved, Field::Port, ["0.0.0.0", "1234", "fixture.local"]);
    assert!(error.is_none());
    assert_eq!(applied.unwrap().port, 1234);
}

#[gpui::test]
fn host_switch_dispatch_reads_unblurred_drafts_and_only_sends_valid_actions(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (fixture, cx) = cx.add_window_view(|window, cx| HostFixture {
        inputs: ["0.0.0.0", "47470", "fixture.local"].map(|text| {
            cx.new(|cx| {
                let mut input = InputState::new(window, cx);
                input.set_value(text, window, cx);
                input
            })
        }),
        refused: [None; 3],
        saved: RemoteHost::off("fixture.local"),
        sent: Vec::new(),
    });
    for (index, bad, good) in [
        (0, "bad", "0.0.0.0"),
        (1, "0", "47470"),
        (2, " ", "fixture.local"),
    ] {
        fixture.update_in(cx, |this, window, cx| {
            this.inputs[index].update(cx, |input, cx| input.set_value(bad, window, cx));
            this.switch(true, cx);
            assert!(this.refused[index].is_some());
            assert_eq!(this.saved, RemoteHost::off("fixture.local"));
            assert!(this.sent.is_empty());
            this.inputs[index].update(cx, |input, cx| input.set_value(good, window, cx));
        });
    }
    fixture.update_in(cx, |this, window, cx| {
        this.inputs[1].update(cx, |input, cx| input.set_value("1234", window, cx));
        this.switch(true, cx);
        assert_eq!(this.sent.len(), 1);
        assert!(this.saved.enabled);
        assert_eq!(this.saved.port, 1234);
        assert_eq!(this.refused, [None; 3]);
        this.inputs[1].update(cx, |input, cx| input.set_value("0", window, cx));
        this.switch(false, cx);
        assert_eq!(this.sent.len(), 2);
        assert!(!this.saved.enabled);
        assert_eq!(this.saved.port, 1234);
    });
}

#[test]
fn enabling_after_invalid_visible_drafts_does_not_enable_saved_host() {
    let saved = RemoteHost::off("fixture.local");
    for drafts in [
        ["bad", "47470", "fixture.local"],
        ["0.0.0.0", "0", "fixture.local"],
        ["0.0.0.0", "47470", " "],
    ] {
        let (result, errors) = switch_host(saved.clone(), true, drafts);
        assert!(result.is_none());
        assert_eq!(errors.iter().filter(|error| error.is_some()).count(), 1);
        assert!(!saved.enabled);
    }
    let (result, errors) = switch_host(saved.clone(), true, ["bad", "0", " "]);
    assert!(result.is_none());
    assert!(errors.iter().all(Option::is_some));
    assert_eq!(saved, RemoteHost::off("fixture.local"));
}

#[test]
fn valid_drafts_apply_together_and_disabling_ignores_invalid_drafts() {
    let saved = RemoteHost::off("fixture.local");
    let (on, errors) = switch_host(saved.clone(), true, ["127.0.0.1", "1234", " any value "]);
    assert_eq!(errors, [None; 3]);
    let on = on.unwrap();
    assert!(on.enabled);
    assert_eq!(on.listen.to_string(), "127.0.0.1");
    assert_eq!(on.port, 1234);
    assert_eq!(on.reach, "any value");
    let (off, _) = switch_host(on.clone(), false, ["bad", "0", " "]);
    assert_eq!(
        off.unwrap(),
        RemoteHost {
            enabled: false,
            ..on
        }
    );
    assert_eq!(Field::Port.apply(saved.clone(), "1234").unwrap().port, 1234);
    assert!(Field::Port.apply(saved, "0").is_err());
}

#[gpui::test]
fn validation_text_follows_language_without_translating_external_detail(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let reason = "Enter a port from 1 to 65535.";
        crate::shared::language::use_for_test("en", cx);
        assert_eq!(validation_text(cx, reason), reason);
        crate::shared::language::use_for_test("es", cx);
        assert_eq!(
            validation_text(cx, reason),
            "Introduce un puerto entre 1 y 65535."
        );
        assert_eq!(validation_text(cx, "external detail"), "external detail");
    });
}

#[gpui::test]
fn machine_add_validation_retains_origin_and_follows_language(cx: &mut TestAppContext) {
    cx.update(|cx| {
        use crate::features::remote;
        remote::load(None, None, false, cx);
        for (input, key) in [
            ("", "settings.remote.validation.machine_address"),
            ("tailscale://", "settings.remote.validation.machine_tailnet"),
            (
                "gentle-shell://bad",
                "settings.remote.validation.machine_link",
            ),
        ] {
            remote::add_machine(input, "fixture", cx);
            let error = remote::get(cx)
                .unwrap()
                .add_machine_error_detail()
                .unwrap()
                .clone();
            assert_eq!(error.key(), Some(key));
            crate::shared::language::use_for_test("en", cx);
            let english = super::machine_add_error_text(cx, &error);
            assert_eq!(english, error.message());
            crate::shared::language::use_for_test("es", cx);
            assert_ne!(super::machine_add_error_text(cx, &error), english);
            let external = remote::AddMachineError::Other(english.clone());
            assert_eq!(super::machine_add_error_text(cx, &external), english);
        }
    });
}

struct MachineErrorCard;

impl Render for MachineErrorCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = crate::features::remote::get(cx)
            .unwrap()
            .add_machine_error_detail()
            .unwrap();
        super::error_notice(super::machine_add_error_text(cx, error))
    }
}

#[gpui::test]
fn invalid_device_name_is_typed_and_visible_in_the_current_language(cx: &mut TestAppContext) {
    use crate::features::remote;
    const EN: &str = "Enter a name for this computer.";
    const ES: &str = "Introduce un nombre para esta computadora.";
    cx.update(|cx| {
        gpui_kit::init(cx);
        remote::load(None, None, false, cx);
        let link = format!(
            "gentle-shell://pair?v=1&host=fixture&port=1&code=c&fp=SHA256:{}",
            "A".repeat(43)
        );
        assert!(pi_rpc::remote::PairingLink::parse(&link).is_ok());
        remote::add_machine(&link, "   ", cx);
        let state = remote::get(cx).unwrap();
        assert!(!state.adding_machine());
        assert_eq!(state.adds(), 0);
        assert_eq!(state.add_machine_error(), Some(EN));
        assert_eq!(
            state.add_machine_error_detail().unwrap().key(),
            Some("settings.remote.validation.machine_device")
        );
        crate::shared::language::use_for_test("en", cx);
        let external = remote::AddMachineError::Other(EN.to_string());
        assert_eq!(super::machine_add_error_text(cx, &external), EN);
        crate::shared::language::use_for_test("es", cx);
        assert_eq!(super::machine_add_error_text(cx, &external), EN);
        crate::shared::language::use_for_test("en", cx);
    });
    let (card, cx) = cx.add_window_view(|_, _| MachineErrorCard);
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("remote-error-detail:Enter a name for this computer.")
            .is_some()
    );
    cx.update(|_, app| crate::shared::language::use_for_test("es", app));
    card.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("remote-error-detail:Enter a name for this computer.")
            .is_none()
    );
    assert!(
        cx.debug_bounds("remote-error-detail:Introduce un nombre para esta computadora.")
            .is_some()
    );
    cx.update(|_, app| {
        let error = remote::get(app)
            .unwrap()
            .add_machine_error_detail()
            .unwrap();
        assert_eq!(super::machine_add_error_text(app, error), ES);
    });
}

#[test]
fn app_owned_validation_errors_have_catalog_keys() {
    for (field, text) in [
        (Field::Address, ""),
        (Field::Address, "bad"),
        (Field::Port, "0"),
        (Field::Reach, " "),
    ] {
        let reason = field.apply(RemoteHost::off("fixture"), text).unwrap_err();
        assert!(validation_key(reason).is_some());
    }
    assert!(validation_key("Enter a name.").is_some());
    assert_eq!(validation_key("external detail"), None);
}
