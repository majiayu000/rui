use rui::advanced_ui::{TabList, button, checkbox, hoverable};
use rui::core::action::{
    ActionError, ActionHandler, ActionId, ActionOutcome, ActionRouter, KeyChord, Keymap,
    StandardAction,
};
use rui::core::event::{KeyCode, KeyEvent, Modifiers};
use rui::core::geometry::Bounds;
use rui::core::{AppContext, ElementId, Size};
use rui::elements::element::EventContext;
use rui::elements::{Element, input, list, scroll_view};
use rui::testing::{HeadlessSession, mount};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use taffy::TaffyTree;

fn action_result<T>(result: Result<T, ActionError>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("action operation failed: {err}"),
    }
}

fn mount_or_panic<F, E>(build_root: F) -> HeadlessSession<F, E>
where
    F: FnMut(&mut AppContext) -> E,
    E: Element,
{
    match mount(Size::new(180.0, 80.0), build_root) {
        Ok(session) => session,
        Err(err) => panic!("headless action session should mount: {err}"),
    }
}

#[derive(Debug)]
struct RecordingHandler {
    name: String,
    enabled: bool,
    handled: Vec<ActionId>,
    calls: Rc<RefCell<Vec<String>>>,
}

impl RecordingHandler {
    fn new(name: &str, handled: Vec<ActionId>, calls: Rc<RefCell<Vec<String>>>) -> Self {
        Self {
            name: name.to_string(),
            enabled: true,
            handled,
            calls,
        }
    }

    fn action_disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

impl ActionHandler for RecordingHandler {
    fn action_handler_name(&self) -> &str {
        &self.name
    }

    fn action_handler_enabled(&self) -> bool {
        self.enabled
    }

    fn run_action(&mut self, action: &ActionId) -> ActionOutcome {
        self.calls.borrow_mut().push(self.name.clone());
        if self.handled.iter().any(|candidate| candidate == action) {
            ActionOutcome::handled(self.name.clone())
        } else {
            ActionOutcome::Ignored
        }
    }
}

#[test]
fn keymap_detects_conflicting_action_bindings() {
    let mut keymap = Keymap::new();
    action_result(keymap.bind(KeyCode::A, Modifiers::meta(), StandardAction::SelectAll));

    let error = match keymap.bind(
        KeyCode::A,
        Modifiers::meta(),
        ActionId::custom("app.select_everything"),
    ) {
        Ok(_) => panic!("conflicting key chord should fail"),
        Err(err) => err,
    };

    assert!(matches!(
        error,
        ActionError::KeyChordConflict {
            key: KeyCode::A,
            ..
        }
    ));
}

#[test]
fn keymap_rejects_empty_custom_action_names() {
    let mut keymap = Keymap::new();
    let error = match keymap.bind(KeyCode::P, Modifiers::meta(), ActionId::custom("  ")) {
        Ok(_) => panic!("empty custom action name should fail"),
        Err(err) => err,
    };

    assert_eq!(error, ActionError::EmptyActionName);
}

#[test]
fn keymap_maps_standard_actions_from_key_events() {
    let keymap = action_result(Keymap::with_standard_bindings());
    let cases = [
        (
            KeyCode::ArrowLeft,
            Modifiers::none(),
            StandardAction::MoveLeft,
        ),
        (
            KeyCode::ArrowRight,
            Modifiers::none(),
            StandardAction::MoveRight,
        ),
        (KeyCode::ArrowUp, Modifiers::none(), StandardAction::MoveUp),
        (
            KeyCode::ArrowDown,
            Modifiers::none(),
            StandardAction::MoveDown,
        ),
        (
            KeyCode::ArrowLeft,
            Modifiers::shift(),
            StandardAction::SelectLeft,
        ),
        (
            KeyCode::ArrowRight,
            Modifiers::shift(),
            StandardAction::SelectRight,
        ),
        (
            KeyCode::ArrowLeft,
            Modifiers::alt(),
            StandardAction::MoveWordLeft,
        ),
        (
            KeyCode::ArrowRight,
            Modifiers::alt(),
            StandardAction::MoveWordRight,
        ),
        (KeyCode::Tab, Modifiers::none(), StandardAction::FocusNext),
        (
            KeyCode::Tab,
            Modifiers::shift(),
            StandardAction::FocusPrevious,
        ),
        (
            KeyCode::Backspace,
            Modifiers::none(),
            StandardAction::DeleteBackward,
        ),
        (
            KeyCode::Delete,
            Modifiers::none(),
            StandardAction::DeleteForward,
        ),
        (
            KeyCode::Backspace,
            Modifiers::alt(),
            StandardAction::DeleteWordBackward,
        ),
        (
            KeyCode::Delete,
            Modifiers::alt(),
            StandardAction::DeleteWordForward,
        ),
        (
            KeyCode::Backspace,
            Modifiers::ctrl(),
            StandardAction::DeleteWordBackward,
        ),
        (
            KeyCode::Delete,
            Modifiers::ctrl(),
            StandardAction::DeleteWordForward,
        ),
        (
            KeyCode::Backspace,
            Modifiers::meta(),
            StandardAction::DeleteWordBackward,
        ),
        (
            KeyCode::Delete,
            Modifiers::meta(),
            StandardAction::DeleteWordForward,
        ),
        (KeyCode::Enter, Modifiers::none(), StandardAction::Activate),
        (
            KeyCode::Enter,
            Modifiers::shift(),
            StandardAction::InsertNewline,
        ),
        (KeyCode::Enter, Modifiers::meta(), StandardAction::Submit),
        (KeyCode::Escape, Modifiers::none(), StandardAction::Cancel),
        (KeyCode::A, Modifiers::meta(), StandardAction::SelectAll),
        (KeyCode::C, Modifiers::meta(), StandardAction::Copy),
        (KeyCode::X, Modifiers::meta(), StandardAction::Cut),
        (KeyCode::V, Modifiers::meta(), StandardAction::Paste),
        (
            KeyCode::P,
            Modifiers::meta(),
            StandardAction::CommandPalette,
        ),
    ];
    #[cfg(not(target_os = "macos"))]
    let cases = {
        let mut cases = cases.to_vec();
        cases.extend([
            (KeyCode::A, Modifiers::ctrl(), StandardAction::SelectAll),
            (KeyCode::C, Modifiers::ctrl(), StandardAction::Copy),
            (KeyCode::X, Modifiers::ctrl(), StandardAction::Cut),
            (KeyCode::V, Modifiers::ctrl(), StandardAction::Paste),
            (
                KeyCode::P,
                Modifiers::ctrl(),
                StandardAction::CommandPalette,
            ),
        ]);
        cases
    };

    assert_eq!(keymap.len(), cases.len());
    for (key, modifiers, action) in cases {
        let event = KeyEvent::new(key, modifiers);
        assert_eq!(
            keymap.action_for_event(&event),
            Some(&ActionId::from(action))
        );
    }

    let unbound = KeyChord::new(KeyCode::F12, Modifiers::none());
    assert!(keymap.action_for_chord(unbound).is_none());
}

#[test]
fn action_keymap_tab_list_preserves_global_tab_focus_binding() {
    let keymap = action_result(Keymap::with_standard_bindings());
    let tab_event = KeyEvent::new(KeyCode::Tab, Modifiers::none());
    assert_eq!(
        keymap.action_for_event(&tab_event),
        Some(&ActionId::from(StandardAction::FocusNext))
    );

    let id = ElementId::new();
    let mut list = TabList::new([("overview", "Overview"), ("logs", "Logs")], "overview")
        .id(id)
        .accessibility_label("Project sections");
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );

    assert!(!list.handle_key_event(&mut cx, &tab_event));
    assert_eq!(list.selected_value(), "overview");
}

#[test]
fn action_router_sends_focused_handler_before_component_and_app() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let action = ActionId::from(StandardAction::Activate);
    let mut focused = RecordingHandler::new("focused", vec![action.clone()], calls.clone());
    let mut component = RecordingHandler::new("component", vec![action.clone()], calls.clone());
    let mut app = RecordingHandler::new("app", vec![action.clone()], calls.clone());

    let outcome = {
        let mut router = ActionRouter::new()
            .focused(&mut focused)
            .component(&mut component)
            .app(&mut app);
        router.route_action(&action)
    };

    assert_eq!(outcome, ActionOutcome::handled("focused"));
    assert_eq!(calls.borrow().as_slice(), ["focused"]);
}

#[test]
fn action_router_falls_through_ignored_handlers_in_order() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let action = ActionId::from(StandardAction::Cancel);
    let mut focused = RecordingHandler::new("focused", Vec::new(), calls.clone());
    let mut component = RecordingHandler::new("component", vec![action.clone()], calls.clone());
    let mut app = RecordingHandler::new("app", vec![action.clone()], calls.clone());

    let outcome = {
        let mut router = ActionRouter::new()
            .focused(&mut focused)
            .component(&mut component)
            .app(&mut app);
        router.route_action(&action)
    };

    assert_eq!(outcome, ActionOutcome::handled("component"));
    assert_eq!(calls.borrow().as_slice(), ["focused", "component"]);
}

#[test]
fn action_router_skips_disabled_activation_handlers() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let action = ActionId::from(StandardAction::Activate);
    let mut focused =
        RecordingHandler::new("focused", vec![action.clone()], calls.clone()).action_disabled();
    let mut app = RecordingHandler::new("app", vec![action.clone()], calls.clone());

    let outcome = {
        let mut router = ActionRouter::new().focused(&mut focused).app(&mut app);
        router.route_action(&action)
    };

    assert_eq!(outcome, ActionOutcome::handled("app"));
    assert_eq!(calls.borrow().as_slice(), ["app"]);
}

#[test]
fn action_router_reports_ignored_when_no_handler_accepts_action() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let action = ActionId::custom("app.refresh");
    let mut focused = RecordingHandler::new("focused", Vec::new(), calls.clone());
    let mut app = RecordingHandler::new("app", Vec::new(), calls.clone());

    let outcome = {
        let mut router = ActionRouter::new().focused(&mut focused).app(&mut app);
        router.route_action(&action)
    };

    assert_eq!(outcome, ActionOutcome::Ignored);
    assert_eq!(calls.borrow().as_slice(), ["focused", "app"]);
}

#[test]
fn action_keymap_runtime_routes_focused_component_before_app_fallback() {
    let button_id = ElementId::from(9201);
    let clicked = Rc::new(Cell::new(0));
    let clicked_ref = Rc::clone(&clicked);
    let mut session = mount_or_panic(move |_cx| {
        let clicked_ref = Rc::clone(&clicked_ref);
        button("Run").id(button_id).on_click(move || {
            clicked_ref.set(clicked_ref.get() + 1);
        })
    });
    let app_calls = Rc::new(RefCell::new(Vec::new()));
    session
        .app_context_mut()
        .add_action_handler(RecordingHandler::new(
            "app",
            vec![ActionId::from(StandardAction::Activate)],
            Rc::clone(&app_calls),
        ));

    session.request_focus(Some(button_id));
    assert_eq!(session.focused_element(), Some(button_id));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));

    assert_eq!(clicked.get(), 1);
    assert!(app_calls.borrow().is_empty());
}

#[test]
fn action_keymap_runtime_ignored_activation_falls_through_to_app() {
    let action = ActionId::from(StandardAction::Activate);
    let app_calls = Rc::new(RefCell::new(Vec::new()));
    let disabled_button_id = ElementId::from(9202);
    let clicked = Rc::new(Cell::new(false));
    let clicked_ref = Rc::clone(&clicked);
    let mut disabled = mount_or_panic(move |_cx| {
        let clicked_ref = Rc::clone(&clicked_ref);
        button("Disabled")
            .id(disabled_button_id)
            .disabled(true)
            .on_click(move || {
                clicked_ref.set(true);
            })
    });
    disabled
        .app_context_mut()
        .add_action_handler(RecordingHandler::new(
            "app",
            vec![action.clone()],
            Rc::clone(&app_calls),
        ));

    disabled.request_focus(Some(disabled_button_id));
    assert!(disabled.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
    assert!(!clicked.get());

    let read_only_checkbox_id = ElementId::from(9203);
    let changed = Rc::new(Cell::new(false));
    let changed_ref = Rc::clone(&changed);
    let mut read_only = mount_or_panic(move |_cx| {
        let changed_ref = Rc::clone(&changed_ref);
        checkbox("Read only")
            .id(read_only_checkbox_id)
            .read_only(true)
            .on_change(move |_| changed_ref.set(true))
    });
    read_only
        .app_context_mut()
        .add_action_handler(RecordingHandler::new(
            "app",
            vec![action],
            Rc::clone(&app_calls),
        ));

    read_only.request_focus(Some(read_only_checkbox_id));
    assert!(read_only.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
    assert!(!changed.get());
    assert_eq!(app_calls.borrow().as_slice(), ["app", "app"]);
}

#[test]
fn action_keymap_runtime_preserves_raw_text_editing_details() {
    let input_id = ElementId::from(9204);
    let latest = Rc::new(RefCell::new(String::new()));
    let latest_ref = Rc::clone(&latest);
    let mut session = mount_or_panic(move |_cx| {
        let latest_ref = Rc::clone(&latest_ref);
        input()
            .id(input_id)
            .on_change(move |value| *latest_ref.borrow_mut() = value.to_string())
    });

    session.request_focus(Some(input_id));
    let event = KeyEvent::new(KeyCode::Unknown(0), Modifiers::none()).with_char('r');
    assert!(session.dispatch_key_event(&event));

    assert_eq!(latest.borrow().as_str(), "r");
}

#[test]
fn action_keymap_runtime_forwards_unbound_modified_arrows_to_inputs() {
    let input_id = ElementId::new();
    let mut session = mount_or_panic(move |_cx| {
        input()
            .id(input_id)
            .accessibility_label("Search")
            .value("hello world")
    });
    session.request_focus(Some(input_id));

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowLeft, Modifiers::ctrl())));

    let tree = match session.accessibility_tree() {
        Ok(tree) => tree,
        Err(err) => panic!("input accessibility tree should build: {err}"),
    };
    let node = match tree.find(input_id) {
        Some(node) => node,
        None => panic!("input node should be present"),
    };
    assert!(
        node.a11y_text_caret().unwrap_or(usize::MAX) < "hello world".len(),
        "ctrl-left should move the caret through the raw input fallback"
    );
}

#[test]
fn action_keymap_runtime_preserves_mixed_bidi_caret_affinity() {
    fn input_node<F, E>(
        session: &HeadlessSession<F, E>,
        id: ElementId,
    ) -> rui::core::accessibility::AccessibilityNode
    where
        F: FnMut(&mut AppContext) -> E,
        E: Element,
    {
        session
            .accessibility_tree()
            .unwrap_or_else(|err| panic!("input accessibility tree should build: {err}"))
            .find(id)
            .cloned()
            .unwrap_or_else(|| panic!("input node should be present"))
    }

    let input_id = ElementId::new();
    let text = "abc שלום";
    let mut session = mount_or_panic(move |_cx| {
        input()
            .id(input_id)
            .accessibility_label("Mixed direction")
            .value(text)
            .w(240.0)
    });
    session.request_focus(Some(input_id));

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Home, Modifiers::none())));
    let mut carets = vec![
        input_node(&session, input_id)
            .a11y_text_caret()
            .unwrap_or(usize::MAX),
    ];
    for _ in 0..text.chars().count() {
        assert!(
            session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowRight, Modifiers::none(),))
        );
        carets.push(
            input_node(&session, input_id)
                .a11y_text_caret()
                .unwrap_or(usize::MAX),
        );
    }
    let mut unique = std::collections::HashSet::new();
    assert!(
        carets.iter().any(|caret| !unique.insert(*caret)),
        "carets={carets:?}"
    );

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Home, Modifiers::none())));
    let mut selection_ends = Vec::new();
    for _ in 0..text.chars().count() {
        assert!(
            session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowRight, Modifiers::shift(),))
        );
        let selection = input_node(&session, input_id)
            .a11y_text_selection()
            .unwrap_or_else(|| panic!("shift-right should expose a selection"));
        selection_ends.push(selection.end());
    }
    let mut unique = std::collections::HashSet::new();
    assert!(
        selection_ends.iter().any(|end| !unique.insert(*end)),
        "selection_ends={selection_ends:?}"
    );
}

#[test]
fn action_keymap_runtime_routes_modified_deletes_as_word_deletes() {
    let input_id = ElementId::new();
    let latest = Rc::new(RefCell::new(String::from("alpha beta gamma")));
    let latest_ref = Rc::clone(&latest);
    let mut session = mount_or_panic(move |_cx| {
        let latest_ref = Rc::clone(&latest_ref);
        input()
            .id(input_id)
            .accessibility_label("Search")
            .value("alpha beta gamma")
            .on_change(move |value| *latest_ref.borrow_mut() = value.to_string())
    });
    session.request_focus(Some(input_id));

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Backspace, Modifiers::alt())));
    assert_eq!(latest.borrow().as_str(), "alpha beta ");

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Backspace, Modifiers::ctrl())));
    assert_eq!(latest.borrow().as_str(), "alpha ");

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Home, Modifiers::none())));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Delete, Modifiers::meta())));
    assert_eq!(latest.borrow().as_str(), " ");

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::A, Modifiers::meta())));
    assert!(session.dispatch_key_event(
        &KeyEvent::new(KeyCode::Unknown(0), Modifiers::none()).with_char('a')
    ));
    assert!(session.dispatch_key_event(
        &KeyEvent::new(KeyCode::Unknown(0), Modifiers::none()).with_char('b')
    ));
    assert!(session.dispatch_key_event(
        &KeyEvent::new(KeyCode::Unknown(0), Modifiers::none()).with_char('c')
    ));
    assert_eq!(latest.borrow().as_str(), "abc");

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Backspace, Modifiers::shift())));
    assert_eq!(latest.borrow().as_str(), "ab");

    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Backspace, Modifiers::none())));
    assert_eq!(latest.borrow().as_str(), "a");
}

#[test]
fn action_keymap_select_all_reaches_inputs_inside_wrappers() {
    fn assert_select_all_reaches<E, B>(build_root: B)
    where
        E: Element,
        B: Fn(ElementId, Rc<RefCell<String>>) -> E,
    {
        let input_id = ElementId::new();
        let latest = Rc::new(RefCell::new(String::from("abc")));
        let latest_ref = Rc::clone(&latest);
        let mut session = mount_or_panic(move |_cx| build_root(input_id, Rc::clone(&latest_ref)));
        session.request_focus(Some(input_id));

        assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::A, Modifiers::meta())));
        assert!(session.dispatch_key_event(
            &KeyEvent::new(KeyCode::Unknown(0), Modifiers::none()).with_char('x')
        ));
        assert_eq!(latest.borrow().as_str(), "x");
    }

    assert_select_all_reaches(|input_id, latest| {
        scroll_view().child(
            input()
                .id(input_id)
                .accessibility_label("Search")
                .value("abc")
                .on_change(move |value| *latest.borrow_mut() = value.to_string()),
        )
    });
    assert_select_all_reaches(|input_id, latest| {
        list().item(
            input()
                .id(input_id)
                .accessibility_label("Search")
                .value("abc")
                .on_change(move |value| *latest.borrow_mut() = value.to_string()),
        )
    });
    assert_select_all_reaches(|input_id, latest| {
        hoverable(
            input()
                .id(input_id)
                .accessibility_label("Search")
                .value("abc")
                .on_change(move |value| *latest.borrow_mut() = value.to_string()),
        )
    });
}

#[test]
fn button_space_activates_once_per_initial_press_with_or_without_character() {
    let id = ElementId::new();
    let clicks = Rc::new(Cell::new(0));
    let observed = clicks.clone();
    let mut session = mount_or_panic(move |_| {
        let observed = observed.clone();
        button("Run")
            .id(id)
            .on_click(move || observed.set(observed.get() + 1))
    });
    session.request_focus(Some(id));
    for (index, event) in [
        KeyEvent::new(KeyCode::Space, Modifiers::none()),
        KeyEvent::new(KeyCode::Space, Modifiers::none()).with_char(' '),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(session.dispatch_key_event(&event));
        assert_eq!(clicks.get(), index + 1);
        let mut repeat = event.clone();
        repeat.is_repeat = true;
        session.dispatch_key_event(&repeat);
        session.dispatch_key_event(&repeat);
        assert_eq!(
            clicks.get(),
            index + 1,
            "held Space must not activate again"
        );
    }
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
    assert_eq!(clicks.get(), 3, "existing Enter activation is preserved");
}

#[test]
fn button_space_respects_focus_disabled_read_only_and_modifiers() {
    for (focused, disabled, read_only) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let id = ElementId::new();
        let clicks = Rc::new(Cell::new(0));
        let observed = clicks.clone();
        let mut session = mount_or_panic(move |_| {
            let observed = observed.clone();
            button("Run")
                .id(id)
                .disabled(disabled)
                .read_only(read_only)
                .on_click(move || observed.set(observed.get() + 1))
        });
        if focused {
            session.request_focus(Some(id));
        }
        for event in [
            KeyEvent::new(KeyCode::Space, Modifiers::none()),
            KeyEvent::new(KeyCode::Space, Modifiers::none()).with_char(' '),
        ] {
            assert!(!session.dispatch_key_event(&event));
        }
        assert_eq!(clicks.get(), 0);
    }
    let id = ElementId::new();
    let clicks = Rc::new(Cell::new(0));
    let observed = clicks.clone();
    let mut session = mount_or_panic(move |_| {
        let observed = observed.clone();
        button("Run")
            .id(id)
            .on_click(move || observed.set(observed.get() + 1))
    });
    session.request_focus(Some(id));
    for modifiers in [
        Modifiers::shift(),
        Modifiers::ctrl(),
        Modifiers::alt(),
        Modifiers::meta(),
    ] {
        assert!(
            !session.dispatch_key_event(&KeyEvent::new(KeyCode::Space, modifiers).with_char(' '))
        );
    }
    assert_eq!(clicks.get(), 0);
}

#[test]
fn button_space_does_not_steal_input_or_invoke_app_activation() {
    let input_id = ElementId::new();
    let button_id = ElementId::new();
    let latest = Rc::new(RefCell::new(String::new()));
    let edits = latest.clone();
    let clicks = Rc::new(Cell::new(0));
    let observed = clicks.clone();
    let submits = Rc::new(Cell::new(0));
    let submitted = submits.clone();
    let mut session = mount_or_panic(move |_| {
        let edits = edits.clone();
        let observed = observed.clone();
        let submitted = submitted.clone();
        rui::elements::div()
            .child(
                button("Run")
                    .id(button_id)
                    .on_click(move || observed.set(observed.get() + 1)),
            )
            .child(
                input()
                    .id(input_id)
                    .on_change(move |value| *edits.borrow_mut() = value.to_string())
                    .on_submit(move |_| submitted.set(submitted.get() + 1)),
            )
    });
    let app_calls = Rc::new(RefCell::new(Vec::new()));
    session
        .app_context_mut()
        .add_action_handler(RecordingHandler::new(
            "app",
            vec![StandardAction::Activate.into()],
            app_calls.clone(),
        ));
    session.request_focus(Some(input_id));
    let event = KeyEvent::new(KeyCode::Space, Modifiers::none()).with_char(' ');
    assert!(session.dispatch_key_event(&event));
    let mut repeat = event;
    repeat.is_repeat = true;
    assert!(session.dispatch_key_event(&repeat));
    assert_eq!(
        latest.borrow().as_str(),
        "  ",
        "input keeps normal and repeated spaces"
    );
    assert_eq!(submits.get(), 0);
    assert_eq!(clicks.get(), 0);
    assert!(app_calls.borrow().is_empty());
    session.request_focus(Some(button_id));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Space, Modifiers::none())));
    assert_eq!(clicks.get(), 1);
    assert_eq!(latest.borrow().as_str(), "  ");
    assert!(app_calls.borrow().is_empty());
}

#[test]
fn button_space_preserves_explicit_keymap_binding() {
    let id = ElementId::new();
    let clicks = Rc::new(Cell::new(0));
    let observed = clicks.clone();
    let mut session = mount_or_panic(move |_| {
        let observed = observed.clone();
        button("Run")
            .id(id)
            .on_click(move || observed.set(observed.get() + 1))
    });
    let action = ActionId::custom("app.space");
    session
        .app_context_mut()
        .keymap_mut()
        .bind(KeyCode::Space, Modifiers::none(), action.clone())
        .unwrap();
    let calls = Rc::new(RefCell::new(Vec::new()));
    session
        .app_context_mut()
        .add_action_handler(RecordingHandler::new("app", vec![action], calls.clone()));
    session.request_focus(Some(id));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Space, Modifiers::none())));
    assert_eq!(calls.borrow().as_slice(), ["app"]);
    assert_eq!(clicks.get(), 0);
}
