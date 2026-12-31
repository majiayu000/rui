use super::*;
use crate::advanced_ui::dialog;
use crate::core::geometry::Size;
use crate::elements::{AnyElement, Div, div, input, text_area};
use std::cell::Cell;
use std::rc::Rc;

const SIZE: Size = Size::new(600.0, 400.0);
const EDITORS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

fn editor(modal: bool, multiline: bool) -> (Presenter<Div>, ElementId) {
    let id = ElementId::new();
    let field: AnyElement = if multiline {
        text_area()
            .id(id)
            .accessibility_label("Name")
            .value("base")
            .into()
    } else {
        input()
            .id(id)
            .accessibility_label("Name")
            .value("base")
            .into()
    };
    let root = if modal {
        div().child(dialog("Edit", field))
    } else {
        div().child(field)
    };
    let mut ui = Presenter::with_root(SIZE, root);
    ui.set_focused_element(Some(id));
    ui.layout(SIZE).unwrap();
    ui.paint();
    sync_accessibility_focus(&mut ui);
    (ui, id)
}

fn set_value(
    ui: &mut Presenter<impl Element>,
    id: ElementId,
    tree: &AccessibilityTree,
    value: &str,
) -> bool {
    let request = AccessibilityRequest::Action {
        action: AccessibilityAction::SetValue,
        value: Some(value.into()),
    };
    dispatch_accessibility_request(ui, id, &request, Some(tree), "test").0
}

fn send_text(ui: &mut Presenter<Div>, event: TextInputEvent) {
    assert!(
        ui.with_event_context(|root, cx| root.handle_text_input_event(cx, &event))
            .0
    );
}

fn begin_draft(ui: &mut Presenter<Div>) {
    send_text(ui, TextInputEvent::BeginComposition("draft".into()));
}

#[test]
fn repeated_set_value_cancels_the_same_composition_only_once() {
    let observed = EDITORS.map(|(modal, multiline)| {
        let (mut ui, id) = editor(modal, multiline);
        begin_draft(&mut ui);
        let published = ui.accessibility_tree().unwrap();
        assert!(
            published
                .find(id)
                .unwrap()
                .a11y_text_composition()
                .is_some()
        );
        assert!(set_value(&mut ui, id, &published, "one"));
        assert_eq!(ui.root().text_input_snapshot(id).unwrap().text(), "one");
        let handled = set_value(&mut ui, id, &published, "two");
        let snapshot = ui.root().text_input_snapshot(id).unwrap();
        (handled, snapshot.text().to_owned(), snapshot.composition())
    });
    assert_eq!(observed, EDITORS.map(|_| (true, "two".into(), None)));
}

#[test]
fn set_value_follows_an_ime_commit_in_the_same_batch() {
    let observed = EDITORS.map(|(modal, multiline)| {
        let (mut ui, id) = editor(modal, multiline);
        begin_draft(&mut ui);
        let published = ui.accessibility_tree().unwrap();
        send_text(&mut ui, TextInputEvent::CommitComposition("字".into()));
        let handled = set_value(&mut ui, id, &published, "new");
        let snapshot = ui.root().text_input_snapshot(id).unwrap();
        (handled, snapshot.text().to_owned())
    });
    assert_eq!(observed, EDITORS.map(|_| (true, "new".into())));
}

#[test]
fn set_value_cancels_an_unpublished_composition_over_a_backward_selection() {
    let restored = EDITORS.map(|(modal, multiline)| {
        let (mut ui, id) = editor(modal, multiline);
        let published = ui.accessibility_tree().unwrap();
        let selection = AccessibilityRequest::SetTextSelection {
            anchor: 4,
            focus: 1,
        };
        assert!(
            dispatch_accessibility_request(&mut ui, id, &selection, Some(&published), "test").0
        );
        assert_eq!(
            ui.root().text_input_snapshot(id).unwrap().selection(),
            TextSelection::new(4, 1)
        );
        begin_draft(&mut ui);
        assert!(set_value(&mut ui, id, &published, "new"));
        assert!(
            ui.with_event_context(
                |root, cx| root.handle_text_input_command(cx, &TextInputCommand::Undo)
            )
            .0
        );
        ui.root().text_input_snapshot(id).unwrap().text().to_owned()
    });
    assert_eq!(restored, EDITORS.map(|_| String::from("base")));
}

#[test]
fn an_old_page_blur_cannot_clear_a_dialog_input_with_the_same_id() {
    use crate::core::event::MouseButton;
    use crate::elements::element::{PointerEvent, PointerEventKind};

    let id = ElementId::new();
    let field = || input().id(id).accessibility_label("Name");
    let mut ui = Presenter::with_root(SIZE, div().child(field()));
    ui.layout(SIZE).unwrap();
    ui.paint();
    let published = ui.accessibility_tree().unwrap();

    let blurred = Rc::new(Cell::new(false));
    let flag = Rc::clone(&blurred);
    let current = field().w(180.0).on_blur(move || flag.set(true));
    *ui.root_mut() = div().child(input()).child(dialog("Edit", current));
    ui.layout(SIZE).unwrap();
    ui.paint();
    ui.sync_modal_focus(None);
    assert!(ui.accessibility_tree().is_err());

    // The click focuses this newly painted input even though a sibling failed publication.
    let position = ui.scene().accessibility_regions()[&id].center();
    ui.dispatch_pointer_event(&PointerEvent {
        kind: PointerEventKind::Down,
        position,
        button: Some(MouseButton::Left),
    });
    assert_eq!(ui.focused_element(), Some(id));
    assert!(!blurred.get());
    let blur = AccessibilityRequest::Focus(false);
    let handled = dispatch_accessibility_request(&mut ui, id, &blur, Some(&published), "test").0;
    assert_eq!(
        (handled, ui.focused_element(), blurred.get()),
        (false, Some(id), false)
    );
}

#[test]
fn a_rejected_cancellation_stops_before_select_all_or_insert() {
    use crate::core::action::ActionOutcome;
    use crate::core::style::Style;
    use crate::core::text_editing::TextInputSnapshot;
    use crate::elements::Input;
    use crate::elements::element::{LayoutContext, PaintContext};
    use taffy::prelude::NodeId;

    struct RejectCancel(Input, bool);

    impl Element for RejectCancel {
        fn style(&self) -> &Style {
            self.0.style()
        }
        fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
            self.0.layout(cx)
        }
        fn paint(&mut self, cx: &mut PaintContext) {
            self.0.paint(cx);
        }
        fn text_input_snapshot(&self, id: ElementId) -> Option<TextInputSnapshot> {
            self.0.text_input_snapshot(id)
        }
        fn handle_text_input_event(
            &mut self,
            _: &mut EventContext,
            event: &TextInputEvent,
        ) -> bool {
            assert_eq!(event, &TextInputEvent::CancelComposition);
            self.1 = true;
            false
        }
        fn handle_action(&mut self, _: &mut EventContext, action: &ActionId) -> ActionOutcome {
            assert_ne!(action, &ActionId::Standard(StandardAction::SelectAll));
            ActionOutcome::Ignored
        }
    }

    let (page, id) = editor(false, false);
    let published = page.accessibility_tree().unwrap();
    let mut field = input().id(id).accessibility_label("Name");
    field
        .apply_text_input_event(TextInputEvent::BeginComposition("draft".into()))
        .unwrap();
    let mut ui = Presenter::with_root(SIZE, RejectCancel(field, false));
    ui.layout(SIZE).unwrap();
    assert!(!set_value(&mut ui, id, &published, "new"));
    assert!(ui.root().1);
}

#[test]
fn replace_selected_text_uses_the_live_preedit_selection_and_keeps_one_undo() {
    for (modal, multiline) in EDITORS {
        let (mut ui, id) = editor(modal, multiline);
        let original = AccessibilityRequest::SetTextSelection {
            anchor: 4,
            focus: 1,
        };
        assert!(dispatch_accessibility_request(&mut ui, id, &original, None, "test").0);
        send_text(&mut ui, TextInputEvent::BeginComposition("中💻文".into()));
        let published = ui.accessibility_tree().unwrap();
        // Both requests arrive before the next publication. Select 💻 backward.
        let select = AccessibilityRequest::SetTextSelection {
            anchor: 8,
            focus: 4,
        };
        let replace = AccessibilityRequest::ReplaceSelectedText("拼".into());
        for request in [&select, &replace] {
            assert!(
                dispatch_accessibility_request(&mut ui, id, request, Some(&published), "test").0
            );
        }
        let edited = ui.root().text_input_snapshot(id).unwrap();
        assert_eq!(edited.text(), "b中拼文");
        assert_eq!(edited.selection(), TextSelection::collapsed(7));
        assert!(edited.composition().is_none());

        let undo = TextInputCommand::Undo;
        assert!(
            ui.with_event_context(|root, cx| root.handle_text_input_command(cx, &undo))
                .0
        );
        let restored = ui.root().text_input_snapshot(id).unwrap();
        assert_eq!(restored.text(), "base");
        assert_eq!(restored.selection(), TextSelection::new(4, 1));
    }
}

#[test]
fn replace_selected_text_uses_masked_display_offsets_during_preedit() {
    for (end, expected) in [(3, "💻a中c"), (2, "💻a中👩‍💻c")] {
        let id = ElementId::new();
        let field = input()
            .id(id)
            .accessibility_label("Password")
            .password()
            .value("💻");
        let mut ui = Presenter::with_root(SIZE, field);
        ui.set_focused_element(Some(id));
        ui.layout(SIZE).unwrap();
        ui.paint();
        ui.root_mut()
            .apply_text_input_event(TextInputEvent::BeginComposition("a👩‍💻c".into()))
            .unwrap();
        let published = ui.accessibility_tree().unwrap();
        let display = ui.root().text_input_snapshot(id).unwrap();
        assert_eq!(display.text().chars().count(), 4);
        let mask_bytes = display.text().len() / 4;
        let select = AccessibilityRequest::SetTextSelection {
            anchor: 2 * mask_bytes,
            focus: end * mask_bytes,
        };
        let replace = AccessibilityRequest::ReplaceSelectedText("中".into());
        for request in [&select, &replace] {
            assert!(
                dispatch_accessibility_request(&mut ui, id, request, Some(&published), "test").0
            );
        }
        assert_eq!(ui.root().get_value(), expected);
        let edited = ui.root().text_input_snapshot(id).unwrap();
        assert!(edited.composition().is_none());
        assert_eq!(edited.selection(), TextSelection::collapsed(3 * mask_bytes));
    }
}

#[test]
fn invalid_range_edits_leave_the_composing_editor_focused() {
    let field = ElementId::new();
    let volume = ElementId::new();
    let level = Rc::new(Cell::new(40.0));
    let changed = level.clone();
    let root = div()
        .child(input().id(field).accessibility_label("Name"))
        .child(
            crate::advanced_ui::Slider::new("Volume", 40.0)
                .id(volume)
                .on_change(move |value| changed.set(value)),
        );
    let mut ui = Presenter::with_root(SIZE, root);
    ui.set_focused_element(Some(field));
    ui.layout(SIZE).unwrap();
    ui.paint();
    sync_accessibility_focus(&mut ui);
    begin_draft(&mut ui);
    let tree = ui.accessibility_tree().unwrap();
    for value in ["NaN", "inf", "-inf", "not a number"] {
        assert!(!set_value(&mut ui, volume, &tree, value));
        assert_eq!(ui.focused_element(), Some(field), "rejected {value}");
        assert!(
            ui.root()
                .text_input_snapshot(field)
                .unwrap()
                .composition()
                .is_some()
        );
        assert_eq!(level.get(), 40.0);
    }
    assert!(set_value(&mut ui, volume, &tree, " 75 "));
    assert_eq!(ui.focused_element(), Some(volume));
    assert_eq!(level.get(), 75.0);
}
