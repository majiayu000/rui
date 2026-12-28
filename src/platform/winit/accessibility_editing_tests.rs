//! Text editing and range values from a screen reader in the winit runner:
//! selecting text, replacing the selection, setting a number, and where each
//! character of a field is. Each request goes the way an AccessKit platform
//! adapter sends it, built from the tree read back.

use super::accessibility::{WindowAccessibility, text_geometry};
use super::accessibility_diff_tests::{apply, describe};
use super::accessibility_tree::tree_update;
use crate::advanced_ui::Slider;
use crate::core::ElementId;
use crate::core::accessibility::AccessibilityTextRange;
use crate::core::geometry::Size;
use crate::core::presenter::Presenter;
use crate::elements::Element;
use crate::elements::{Div, div, input, text_area};
use crate::platform::accessibility_request::dispatch_accessibility_request;
use accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId, TreeUpdate};
use accesskit_winit::WindowEvent as AccessKitEvent;
use std::cell::Cell;
use std::rc::Rc;

const FIELD: ElementId = ElementId(92001);
const READ_ONLY: ElementId = ElementId(92002);
const NOTES: ElementId = ElementId(92003);
const VOLUME: ElementId = ElementId(92004);
const SIZE: Size = Size::new(600.0, 400.0);

fn editing_window(volume: &Rc<Cell<f32>>) -> Presenter<Div> {
    let volume = Rc::clone(volume);
    let root = div()
        .w(600.0)
        .h(400.0)
        .flex_col()
        .child(
            input()
                .id(FIELD)
                .accessibility_label("Filter")
                .value("notes"),
        )
        .child(
            input()
                .id(READ_ONLY)
                .accessibility_label("Path")
                .value("/tmp")
                .read_only(true),
        )
        .child(
            text_area()
                .id(NOTES)
                .accessibility_label("Notes")
                .value("ab\ncd"),
        )
        .child(
            Slider::new("Volume", 40.0)
                .id(VOLUME)
                .step(5.0)
                .on_change(move |value| volume.set(value)),
        );
    let mut presenter = Presenter::with_root(SIZE, root);
    frame(&mut presenter);
    presenter
}

fn frame(presenter: &mut Presenter<Div>) {
    presenter
        .layout(SIZE)
        .expect("editing window should lay out");
    presenter.paint();
}

struct Reader {
    accessibility: WindowAccessibility,
    held: Option<accesskit_consumer::Tree>,
}

impl Reader {
    fn new() -> Self {
        let mut accessibility = WindowAccessibility::new(None, Default::default());
        assert!(accessibility.handle_event(AccessKitEvent::InitialTreeRequested));
        Self {
            accessibility,
            held: None,
        }
    }

    /// Publish the presenter's tree, with its text layouts, and read back
    /// what the platform holds after it, checking the incremental update
    /// left it the same as the whole tree would.
    fn read(&mut self, presenter: &Presenter<Div>) -> accesskit_consumer::Tree {
        let tree = presenter
            .accessibility_tree()
            .expect("accessibility tree should build");
        let text = text_geometry(presenter, &tree);
        let whole = accesskit_consumer::Tree::new(tree_update(&tree, &text, "Editing", 1.0), true);
        let update: TreeUpdate = self
            .accessibility
            .next_update(tree, text, "Editing", 1.0)
            .expect("the tree changed");
        apply(&mut self.held, update);
        let held = self.held.as_ref().expect("the platform holds a tree");
        assert_eq!(describe(held), describe(&whole));
        whole
    }

    /// Send `request` as the platform would and dispatch it. Returns whether
    /// it was handled.
    fn perform(&mut self, presenter: &mut Presenter<Div>, request: ActionRequest) -> bool {
        if !self
            .accessibility
            .handle_event(AccessKitEvent::ActionRequested(request))
        {
            return false;
        }
        let requests = self.accessibility.take_requests();
        assert_eq!(requests.len(), 1);
        let (id, request) = &requests[0];
        let (handled, _) = dispatch_accessibility_request(
            presenter,
            *id,
            request,
            self.accessibility.published_tree(),
            "winit",
        );
        frame(presenter);
        handled
    }
}

fn node(tree: &accesskit_consumer::Tree, id: ElementId) -> accesskit_consumer::NodeRef<'_> {
    fn find(
        node: accesskit_consumer::NodeRef<'_>,
        id: NodeId,
    ) -> Option<accesskit_consumer::NodeRef<'_>> {
        if node.locate().0 == id {
            return Some(node);
        }
        node.children().find_map(|child| find(child, id))
    }
    find(tree.state().root(), NodeId(id.0)).unwrap_or_else(|| panic!("node {id:?} is in the tree"))
}

fn request(target: ElementId, action: Action, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: NodeId(target.0),
        data,
    }
}

/// The SetTextSelection AccessKit sends for characters `start..end` of the
/// field, as AT-SPI's `set_selection` and UI Automation's `Select` build it.
fn select(
    tree: &accesskit_consumer::Tree,
    id: ElementId,
    start: usize,
    end: usize,
) -> ActionRequest {
    let field = node(tree, id);
    let mut range = field
        .text_position_from_global_usv_index(start)
        .expect("start is in the text")
        .to_degenerate_range();
    range.set_end(
        field
            .text_position_from_global_usv_index(end)
            .expect("end is in the text"),
    );
    request(
        id,
        Action::SetTextSelection,
        Some(ActionData::SetTextSelection(range.to_text_selection())),
    )
}

fn selection(presenter: &Presenter<Div>, id: ElementId) -> Option<AccessibilityTextRange> {
    presenter
        .accessibility_tree()
        .expect("accessibility tree should rebuild")
        .find(id)
        .and_then(|node| node.a11y_text_selection())
}

fn value(presenter: &Presenter<Div>, id: ElementId) -> String {
    presenter
        .accessibility_tree()
        .expect("accessibility tree should rebuild")
        .find(id)
        .and_then(|node| node.a11y_value().map(str::to_string))
        .unwrap_or_default()
}

#[test]
fn a_screen_reader_selects_text_and_reads_the_selection_back() {
    let mut presenter = editing_window(&Rc::new(Cell::new(0.0)));
    let mut reader = Reader::new();
    let tree = reader.read(&presenter);
    assert!(
        node(&tree, FIELD)
            .data()
            .supports_action(Action::SetTextSelection)
    );

    assert!(reader.perform(&mut presenter, select(&tree, FIELD, 1, 3)));
    assert_eq!(
        selection(&presenter, FIELD),
        Some(AccessibilityTextRange::new(1, 3))
    );
    assert_eq!(presenter.focused_element(), Some(FIELD));
    let tree = reader.read(&presenter);
    let selected = node(&tree, FIELD)
        .text_selection()
        .expect("the field has a selection")
        .text();
    assert_eq!(selected, "ot");

    // Across the line break of a text area.
    assert!(reader.perform(&mut presenter, select(&tree, NOTES, 1, 4)));
    assert_eq!(
        selection(&presenter, NOTES),
        Some(AccessibilityTextRange::new(1, 4))
    );
    let tree = reader.read(&presenter);
    assert_eq!(
        node(&tree, NOTES)
            .text_selection()
            .map(|range| range.text()),
        Some("b\nc".to_string())
    );

    // A read-only field can be selected in, for copying.
    assert!(reader.perform(&mut presenter, select(&tree, READ_ONLY, 0, 4)));
    assert_eq!(
        selection(&presenter, READ_ONLY),
        Some(AccessibilityTextRange::new(0, 4))
    );
}

#[test]
fn reversing_a_selection_moves_the_screen_reader_caret_to_its_start() {
    let mut presenter = editing_window(&Rc::new(Cell::new(0.0)));
    let mut reader = Reader::new();
    let mut tree = reader.read(&presenter);

    for id in [FIELD, NOTES, READ_ONLY] {
        // Keep the selected text unchanged. In Notes the endpoints are on different lines.
        assert!(reader.perform(&mut presenter, select(&tree, id, 1, 4)));
        tree = reader.read(&presenter);
        let field = node(&tree, id);
        let forward = *field.data().text_selection().expect("forward selection");
        assert_eq!(
            field.text_selection_focus().unwrap().to_global_usv_index(),
            4
        );
        let reverse = accesskit::TextSelection {
            anchor: forward.focus,
            focus: forward.anchor,
        };
        let action = request(
            id,
            Action::SetTextSelection,
            Some(ActionData::SetTextSelection(reverse)),
        );
        assert!(reader.perform(&mut presenter, action));
        assert_eq!(
            selection(&presenter, id),
            Some(AccessibilityTextRange::new(1, 4))
        );
        tree = reader.read(&presenter);
        let field = node(&tree, id);
        assert_eq!(
            field.text_selection_focus().unwrap().to_global_usv_index(),
            1
        );
        assert_eq!(field.data().text_selection(), Some(&reverse));
    }
}

#[test]
fn replace_selected_text_replaces_only_the_selection() {
    let mut presenter = editing_window(&Rc::new(Cell::new(0.0)));
    let mut reader = Reader::new();
    let tree = reader.read(&presenter);
    assert!(
        node(&tree, FIELD)
            .data()
            .supports_action(Action::ReplaceSelectedText)
    );
    assert!(
        !node(&tree, READ_ONLY)
            .data()
            .supports_action(Action::ReplaceSelectedText)
    );

    assert!(reader.perform(&mut presenter, select(&tree, FIELD, 1, 3)));
    let tree = reader.read(&presenter);
    let replace = request(
        FIELD,
        Action::ReplaceSelectedText,
        Some(ActionData::Value("XY".into())),
    );
    assert!(reader.perform(&mut presenter, replace));
    assert_eq!(value(&presenter, FIELD), "nXYes");

    assert!(reader.perform(&mut presenter, select(&tree, READ_ONLY, 0, 4)));
    let replace = request(
        READ_ONLY,
        Action::ReplaceSelectedText,
        Some(ActionData::Value("/etc".into())),
    );
    assert!(
        !reader.perform(&mut presenter, replace),
        "the field is read-only"
    );
    assert_eq!(value(&presenter, READ_ONLY), "/tmp");
}

#[test]
fn replace_selected_text_respects_the_selection_inside_preedit() {
    use super::ime::ImeSession;
    use winit::event::Ime;

    let field = input().id(FIELD).accessibility_label("Name");
    let mut presenter = Presenter::with_root(SIZE, div().child(field));
    presenter.set_focused_element(Some(FIELD));
    let mut session = ImeSession::Waiting(FIELD);
    session.dispatch(&mut presenter, &Ime::Enabled);
    let preedit = Ime::Preedit("abc".into(), None);
    assert!(session.dispatch(&mut presenter, &preedit).0);
    frame(&mut presenter);

    let mut reader = Reader::new();
    let tree = reader.read(&presenter);
    assert!(reader.perform(&mut presenter, select(&tree, FIELD, 1, 2)));
    let tree = reader.read(&presenter);
    assert_eq!(node(&tree, FIELD).text_selection().unwrap().text(), "b");
    let replace = request(
        FIELD,
        Action::ReplaceSelectedText,
        Some(ActionData::Value("x".into())),
    );
    assert!(reader.perform(&mut presenter, replace));
    assert_eq!(value(&presenter, FIELD), "axc");
    let snapshot = presenter.root().text_input_snapshot(FIELD).unwrap();
    assert!(snapshot.composition().is_none());
    assert_eq!(snapshot.selection().head(), 2);
    assert!(
        !session
            .dispatch(&mut presenter, &Ime::Commit("abc".into()))
            .0
    );
    assert_eq!(value(&presenter, FIELD), "axc");
}

#[test]
fn replace_selected_text_at_the_end_of_preedit_follows_a_joined_grapheme() {
    use super::ime::ImeSession;
    use crate::core::text_editing::{TextInputCommand, TextSelection};
    use winit::event::Ime;

    let observed = [("💻", "👩\u{200d}"), ("🇳", "🇨")].map(|(suffix, prefix)| {
        let field = input().id(FIELD).accessibility_label("Name").value(suffix);
        let mut presenter = Presenter::with_root(SIZE, div().child(field));
        frame(&mut presenter);
        let mut reader = Reader::new();
        let tree = reader.read(&presenter);
        assert!(reader.perform(&mut presenter, select(&tree, FIELD, 0, 0)));
        reader.read(&presenter);

        // No new publication or selection between preedit and replacement.
        let mut session = ImeSession::Waiting(FIELD);
        session.dispatch(&mut presenter, &Ime::Enabled);
        let preedit = Ime::Preedit(prefix.into(), None);
        assert!(session.dispatch(&mut presenter, &preedit).0);
        let marked = presenter.root().text_input_snapshot(FIELD).unwrap();
        assert_eq!(marked.selection(), TextSelection::collapsed(prefix.len()));
        assert_eq!(marked.composition().unwrap().end(), prefix.len());

        let replace = request(
            FIELD,
            Action::ReplaceSelectedText,
            Some(ActionData::Value("x".into())),
        );
        let handled = reader.perform(&mut presenter, replace);
        let edited = presenter.root().text_input_snapshot(FIELD).unwrap();
        let undo = TextInputCommand::Undo;
        assert!(
            presenter
                .with_event_context(|root, cx| root.handle_text_input_command(cx, &undo))
                .0
        );
        assert_eq!(value(&presenter, FIELD), suffix);
        (handled, edited.text().to_owned(), edited.composition())
    });
    assert_eq!(
        observed,
        [(true, "👩‍💻x".into(), None), (true, "🇨🇳x".into(), None)]
    );
}

#[test]
fn a_number_sets_a_slider() {
    let volume = Rc::new(Cell::new(0.0));
    let mut presenter = editing_window(&volume);
    let mut reader = Reader::new();
    let tree = reader.read(&presenter);
    let slider = node(&tree, VOLUME);
    assert!(slider.data().supports_action(Action::SetValue));
    assert_eq!(slider.numeric_value(), Some(40.0));

    let set = |value| {
        request(
            VOLUME,
            Action::SetValue,
            Some(ActionData::NumericValue(value)),
        )
    };
    assert!(reader.perform(&mut presenter, set(75.0)));
    assert_eq!(volume.get(), 75.0, "the slider's change handler ran");
    let tree = reader.read(&presenter);
    assert_eq!(node(&tree, VOLUME).numeric_value(), Some(75.0));

    assert!(!reader.perform(&mut presenter, set(f64::NAN)));
    assert_eq!(volume.get(), 75.0);
}

#[test]
fn the_focused_fields_characters_have_the_bounds_it_draws_them_at() {
    let mut presenter = editing_window(&Rc::new(Cell::new(0.0)));
    let mut reader = Reader::new();
    let tree = reader.read(&presenter);
    assert!(
        node(&tree, FIELD)
            .document_range()
            .bounding_boxes()
            .is_empty(),
        "an unfocused field has no layout to place characters with"
    );

    assert!(reader.perform(&mut presenter, request(FIELD, Action::Focus, None)));
    let geometry = presenter
        .root()
        .text_input_snapshot(FIELD)
        .and_then(|snapshot| snapshot.geometry().cloned())
        .expect("the focused field has a layout");
    let tree = reader.read(&presenter);
    let field = node(&tree, FIELD);
    let mut previous_right = f64::MIN;
    for index in 0.."notes".len() {
        let mut range = field
            .text_position_from_global_usv_index(index)
            .expect("in the text")
            .to_degenerate_range();
        range.set_end(
            field
                .text_position_from_global_usv_index(index + 1)
                .expect("in the text"),
        );
        let boxes = range.bounding_boxes();
        assert_eq!(boxes.len(), 1, "character {index} has one box");
        let (_, drawn) = geometry
            .first_bounds_for_range(crate::core::text_editing::TextRange::ordered(
                index,
                index + 1,
            ))
            .expect("valid range")
            .expect("the character is drawn");
        let close = |a: f64, b: f32| (a - f64::from(b)).abs() < 0.01;
        let rect = boxes[0];
        assert!(
            close(rect.x0, drawn.x()),
            "character {index} starts where it is drawn"
        );
        assert!(close(rect.x1, drawn.x() + drawn.width()));
        assert!(close(rect.y0, drawn.y()));
        assert!(close(rect.y1, drawn.y() + drawn.height()));
        assert!(
            rect.x0 >= previous_right - 0.01,
            "characters go left to right"
        );
        previous_right = rect.x1;
    }
}
