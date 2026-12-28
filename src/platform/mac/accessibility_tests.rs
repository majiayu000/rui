use super::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Default)]
struct RecordingState {
    published_roots: usize,
    announcements: Vec<(ElementId, AccessibilityAnnouncementKind, String)>,
    action_requests: Vec<MacAccessibilityActionRequest>,
}

struct RecordingHost {
    state: Rc<RefCell<RecordingState>>,
}

impl NativeAccessibilityHost for RecordingHost {
    fn publish_tree(&mut self, tree: &AccessibilityTree) -> Result<(), AccessibilityError> {
        self.state.borrow_mut().published_roots = tree.roots().len();
        Ok(())
    }

    fn announce(
        &mut self,
        announcement: &AccessibilityAnnouncement,
    ) -> Result<(), AccessibilityError> {
        self.state.borrow_mut().announcements.push((
            announcement.node_id(),
            announcement.kind(),
            announcement.message().to_string(),
        ));
        Ok(())
    }

    fn take_action_request(&mut self) -> Option<MacAccessibilityActionRequest> {
        let mut state = self.state.borrow_mut();
        if state.action_requests.is_empty() {
            None
        } else {
            Some(state.action_requests.remove(0))
        }
    }
}

fn attached_bridge() -> (MacAccessibilityBridge, Rc<RefCell<RecordingState>>) {
    let state = Rc::new(RefCell::new(RecordingState::default()));
    let bridge = MacAccessibilityBridge::with_host(RecordingHost {
        state: Rc::clone(&state),
    });
    (bridge, state)
}

#[test]
fn accessibility_bridge_unattached_operations_fail_explicitly() {
    let id = ElementId::new();
    let tree = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(id, AccessibilityRole::Button, "Save")
            .expect("button metadata should be valid"),
    ]);
    let announcement =
        AccessibilityAnnouncement::new(id, AccessibilityAnnouncementKind::FocusChanged, "Focused");
    let mut bridge = MacAccessibilityBridge::new();

    assert!(!bridge.native_attached());
    assert!(matches!(
        bridge.publish_tree(&tree),
        Err(AccessibilityError::BridgeFailure { .. })
    ));
    assert_eq!(bridge.snapshot_tree(&tree).nodes()[0].id(), id);
    assert!(matches!(
        bridge.announce(&announcement),
        Err(AccessibilityError::BridgeFailure { .. })
    ));
}

#[test]
fn accessibility_bridge_attached_host_receives_tree_focus_and_announcement() {
    let root_id = ElementId::new();
    let child_id = ElementId::new();
    let child = AccessibilityNode::label_required(child_id, AccessibilityRole::Text, "Status")
        .expect("text metadata should be valid")
        .with_value("Ready");
    let root = AccessibilityNode::label_required(root_id, AccessibilityRole::Checkbox, "Sync")
        .expect("checkbox metadata should be valid")
        .with_value("checked")
        .with_focused(true)
        .with_checked(true)
        .with_action(AccessibilityAction::Activate)
        .with_child(child);
    let tree = AccessibilityTree::new(vec![root]);
    let announcement = AccessibilityAnnouncement::new(
        root_id,
        AccessibilityAnnouncementKind::ActionFeedback,
        "Sync checked",
    );
    let (mut bridge, state) = attached_bridge();

    assert!(bridge.native_attached());
    bridge
        .publish_tree(&tree)
        .expect("attached publish should succeed");
    assert_eq!(
        bridge.last_published_tree().map(|published| published.roots().len()),
        Some(1)
    );
    bridge
        .announce(&announcement)
        .expect("attached announcement should succeed");

    let snapshot = bridge.snapshot_tree(&tree);
    let node = snapshot
        .nodes()
        .first()
        .expect("snapshot should have a root");
    assert_eq!(node.id(), root_id);
    assert_eq!(node.native_role(), "AXCheckBox");
    assert_eq!(node.label(), Some("Sync"));
    assert!(node.focused());
    assert_eq!(node.native_actions(), ["AXPress"]);
    assert_eq!(node.children()[0].id(), child_id);

    let state = state.borrow();
    assert_eq!(state.published_roots, 1);
    assert_eq!(
        state.announcements,
        vec![(
            root_id,
            AccessibilityAnnouncementKind::ActionFeedback,
            "Sync checked".to_string(),
        )]
    );
}

#[test]
fn accessibility_bridge_fails_closed_for_required_metadata() {
    let (mut bridge, state) = attached_bridge();
    let missing_label = AccessibilityTree::new(vec![AccessibilityNode::new(
        ElementId::new(),
        AccessibilityRole::Button,
    )]);
    assert_eq!(
        bridge.publish_tree(&missing_label),
        Err(AccessibilityError::MissingLabel {
            role: AccessibilityRole::Button,
        })
    );

    let missing_value = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::Checkbox, "Sync")
            .expect("checkbox label should be valid"),
    ]);
    assert_eq!(
        bridge.publish_tree(&missing_value),
        Err(AccessibilityError::MissingValue {
            role: AccessibilityRole::Checkbox,
        })
    );
    assert_eq!(state.borrow().published_roots, 0);
}

#[test]
fn accessibility_bridge_accepts_an_unselected_data_list_without_a_value() {
    let (mut bridge, state) = attached_bridge();
    let tree = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(
            ElementId::new(),
            AccessibilityRole::DataList,
            "Projects",
        )
        .expect("data list label should be valid"),
    ]);

    bridge
        .publish_tree(&tree)
        .expect("an unselected data list does not require a value");
    assert_eq!(state.borrow().published_roots, 1);
}

#[test]
fn accessibility_bridge_drains_native_action_requests_once() {
    let (mut bridge, state) = attached_bridge();
    let first = MacAccessibilityActionRequest {
        id: ElementId::new(),
        request: MacAccessibilityRequest::Action {
            action: AccessibilityAction::Activate,
            value: None,
        },
        bounds: Bounds::from_xywh(10.0, 20.0, 30.0, 40.0),
    };
    let second = MacAccessibilityActionRequest {
        id: ElementId::new(),
        request: MacAccessibilityRequest::Focus(true),
        bounds: Bounds::from_xywh(50.0, 60.0, 70.0, 80.0),
    };
    state
        .borrow_mut()
        .action_requests
        .extend([first.clone(), second.clone()]);

    assert_eq!(bridge.take_action_request(), Some(first));
    assert_eq!(bridge.take_action_request(), Some(second));
    assert_eq!(bridge.take_action_request(), None);
}

#[test]
fn accessibility_layout_notifications_only_cover_structure_and_geometry() {
    let id = ElementId::new();
    let previous = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(id, AccessibilityRole::Text, "Status")
            .expect("text metadata should be valid")
            .with_value("Ready")
            .with_bounds(Bounds::from_xywh(1.0, 2.0, 30.0, 40.0)),
    ]);
    let value_changed = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(id, AccessibilityRole::Text, "Status")
            .expect("text metadata should be valid")
            .with_value("Done")
            .with_bounds(Bounds::from_xywh(1.0, 2.0, 30.0, 40.0)),
    ]);
    let bounds_changed = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(id, AccessibilityRole::Text, "Status")
            .expect("text metadata should be valid")
            .with_value("Done")
            .with_bounds(Bounds::from_xywh(2.0, 2.0, 30.0, 40.0)),
    ]);

    assert!(!accessibility_layout_changed(&previous, &value_changed));
    assert!(accessibility_layout_changed(
        &value_changed,
        &bounds_changed
    ));
}

#[test]
fn native_frame_is_relative_and_flips_the_rui_y_axis() {
    let frame = native_frame_in_parent(
        Bounds::from_xywh(10.0, 20.0, 30.0, 40.0),
        Bounds::from_xywh(0.0, 0.0, 200.0, 100.0),
    );

    assert_eq!(frame.origin.x, 10.0);
    assert_eq!(frame.origin.y, 40.0);
    assert_eq!(frame.size.width, 30.0);
    assert_eq!(frame.size.height, 40.0);
}

#[test]
fn native_text_ranges_convert_utf8_offsets_to_utf16_units() {
    let value = "Hi 你😀";
    assert_eq!(
        native_text_range(value, 3, 6).expect("Chinese character range should convert"),
        NSRange::new(3, 1)
    );
    assert_eq!(
        native_text_range(value, 6, 10).expect("emoji range should convert"),
        NSRange::new(4, 2)
    );
}

#[test]
fn accessibility_bridge_rejects_invalid_text_ranges() {
    let (mut bridge, state) = attached_bridge();
    let node =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::TextInput, "Name")
            .expect("text input label should be valid")
            .with_value("你")
            .with_text_selection(crate::core::accessibility::AccessibilityTextRange::new(
                1, 2,
            ));

    assert!(matches!(
        bridge.publish_tree(&AccessibilityTree::new(vec![node])),
        Err(AccessibilityError::BridgeFailure { .. })
    ));
    assert_eq!(state.borrow().published_roots, 0);
}

#[test]
fn accessibility_bridge_rejects_invalid_progress_values_before_publish() {
    let (mut bridge, state) = attached_bridge();
    let valid = AccessibilityNode::label_required(
        ElementId::new(),
        AccessibilityRole::Button,
        "Save",
    )
    .expect("button metadata should be valid");
    let invalid_progress = AccessibilityNode::label_required(
        ElementId::new(),
        AccessibilityRole::ProgressIndicator,
        "Load",
    )
    .expect("progress label should be valid")
    .with_value("not-a-percent");

    assert!(matches!(
        bridge.publish_tree(&AccessibilityTree::new(vec![valid, invalid_progress])),
        Err(AccessibilityError::BridgeFailure { .. })
    ));
    assert_eq!(
        state.borrow().published_roots,
        0,
        "invalid progress must fail closed before mutating/publishing any native nodes"
    );
}

#[test]
fn native_selector_mapping_is_limited_to_declared_action_selectors() {
    assert_eq!(
        action_for_selector(sel!(accessibilityPerformPress)),
        Some(AccessibilityAction::Activate)
    );
    assert_eq!(
        action_for_selector(sel!(setAccessibilityValue:)),
        Some(AccessibilityAction::SetValue)
    );
    assert_eq!(action_for_selector(sel!(accessibilityLabel)), None);
}

#[test]
fn native_elements_do_not_offer_actions_rui_cannot_perform() {
    assert!(is_undeclared_perform_selector(sel!(
        accessibilityPerformShowMenu
    )));
    assert!(is_undeclared_perform_selector(sel!(
        accessibilityPerformCancel
    )));
    assert!(!is_undeclared_perform_selector(
        sel!(accessibilityPerformAction:)
    ));
    assert!(!is_undeclared_perform_selector(sel!(accessibilityLabel)));
}

#[test]
fn native_increment_steps_range_controls_and_scrolls_scroll_areas() {
    let scroll = [
        AccessibilityAction::ScrollForward,
        AccessibilityAction::ScrollBackward,
    ];
    assert_eq!(
        step_action(&scroll, true),
        AccessibilityAction::ScrollForward
    );
    assert_eq!(
        step_action(&scroll, false),
        AccessibilityAction::ScrollBackward
    );
    let range = [
        AccessibilityAction::Increment,
        AccessibilityAction::Decrement,
    ];
    assert_eq!(step_action(&range, true), AccessibilityAction::Increment);
    assert_eq!(step_action(&range, false), AccessibilityAction::Decrement);
}

#[test]
fn range_setters_accept_native_numbers_without_turning_them_into_typed_text() {
    let number = NSNumber::new_f64(37.125);
    let text = NSString::from_str("037.125");
    for role in [AccessibilityRole::Slider, AccessibilityRole::Splitter] {
        let role = Some(native_role(role));
        assert_eq!(
            native_set_value(Some(&number), role).as_deref(),
            Some("37.125")
        );
        assert_eq!(
            native_set_value(Some(&text), role).as_deref(),
            Some("037.125")
        );
        assert_eq!(native_set_value(None, role), None);
    }
    let input = Some(native_role(AccessibilityRole::TextInput));
    assert_eq!(native_set_value(Some(&number), input), None);
    assert_eq!(
        native_set_value(Some(&text), input).as_deref(),
        Some("037.125")
    );
}

#[test]
fn range_controls_and_switches_publish_native_roles() {
    let slider =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::Slider, "Volume")
            .and_then(|node| node.value_required("40"))
            .expect("slider node")
            .with_numeric_value(crate::core::accessibility::AccessibilityNumericValue::new(
                40.0, 0.0, 100.0,
            ))
            .with_actions([
                AccessibilityAction::Increment,
                AccessibilityAction::Decrement,
            ]);
    let switch =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::Switch, "Wi-Fi")
            .and_then(|node| node.value_required("on"))
            .expect("switch node")
            .with_checked(true);
    let tree = AccessibilityTree::new(vec![slider, switch]);
    validate_tree(&tree).expect("range controls carry the values they need");
    let snapshot = MacAccessibilityBridge::new().snapshot_tree(&tree);

    let roles: Vec<_> = snapshot
        .nodes()
        .iter()
        .map(|node| node.native_role())
        .collect();
    assert_eq!(roles, ["AXSlider", "AXCheckBox"]);
    assert_eq!(
        snapshot.nodes()[0].native_actions(),
        ["AXIncrement", "AXDecrement"]
    );
    assert!(native_subrole(AccessibilityRole::Switch).is_some());
}

#[test]
fn dialogs_publish_as_group_containers_instead_of_nested_windows() {
    let (bridge, _) = attached_bridge();
    let node =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::Dialog, "Confirm")
            .expect("dialog label should be valid");
    let snapshot = bridge.snapshot_tree(&AccessibilityTree::new(vec![node]));

    assert_eq!(snapshot.nodes()[0].native_role(), "AXGroup");
}

#[test]
fn snapshot_action_names_remain_compatible_with_the_public_api() {
    let node = AccessibilityNode::label_required(
        ElementId::new(),
        AccessibilityRole::ScrollArea,
        "Results",
    )
    .expect("scroll area label should be valid")
    .with_actions([
        AccessibilityAction::ScrollForward,
        AccessibilityAction::ScrollBackward,
    ]);
    let snapshot = MacAccessibilityBridge::new().snapshot_tree(&AccessibilityTree::new(vec![node]));

    assert_eq!(
        snapshot.nodes()[0].native_actions(),
        ["AXScrollDown", "AXScrollUp"]
    );
}

#[test]
fn hit_test_descends_to_the_topmost_child_under_the_point() {
    let rect = |x: f64, y: f64| NSRect::new(NSPoint::new(x, y), NSSize::new(90.0, 36.0));
    // A radio group's options stacked vertically, then an overlapping one.
    let frames = [
        rect(0.0, 72.0),
        rect(0.0, 36.0),
        rect(0.0, 0.0),
        rect(40.0, 20.0),
    ];

    assert_eq!(hit_child(&frames, NSPoint::new(10.0, 80.0)), Some(0));
    assert_eq!(hit_child(&frames, NSPoint::new(10.0, 40.0)), Some(1));
    assert_eq!(hit_child(&frames, NSPoint::new(50.0, 30.0)), Some(3));
    assert_eq!(hit_child(&frames, NSPoint::new(10.0, 108.0)), None);
    assert_eq!(hit_child(&[], NSPoint::new(0.0, 0.0)), None);
}

#[test]
fn tabs_and_text_areas_publish_their_native_roles() {
    let tab =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::Tab, "General")
            .and_then(|node| node.value_required("general"))
            .expect("tab node");
    let field =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::TextInput, "Name")
            .and_then(|node| node.value_required("Ada"))
            .expect("text field node");
    let area =
        AccessibilityNode::label_required(ElementId::new(), AccessibilityRole::TextInput, "Notes")
            .and_then(|node| node.value_required("a\nb"))
            .expect("text area node")
            .with_multiline(true);
    let tree = AccessibilityTree::new(vec![tab, field, area]);
    let snapshot = MacAccessibilityBridge::new().snapshot_tree(&tree);

    let roles: Vec<_> = snapshot
        .nodes()
        .iter()
        .map(|node| node.native_role())
        .collect();
    assert_eq!(roles, ["AXRadioButton", "AXTextField", "AXTextArea"]);
    let subrole = native_subrole(AccessibilityRole::Tab).map(|subrole| subrole.to_string());
    assert_eq!(subrole.as_deref(), Some("AXTabButton"));
    assert_eq!(native_node_role(&tree.roots()[2]).to_string(), "AXTextArea");
}

#[test]
fn text_area_lines_are_counted_in_utf16_units() {
    // "你好\n" is three UTF-16 units and "😀 ok\n" six (the emoji is a
    // surrogate pair): line 1 starts at 3, line 2 at 9.
    let value = "你好\n😀 ok\nend";
    let starts = utf16_line_starts(value);
    assert_eq!(starts, [0, 3, 9]);
    let length = value.encode_utf16().count();

    assert_eq!(line_for_index(&starts, 0), 0);
    assert_eq!(line_for_index(&starts, 2), 0, "the newline belongs to its line");
    assert_eq!(line_for_index(&starts, 3), 1);
    assert_eq!(line_for_index(&starts, length), 2, "the end is on the last line");

    assert_eq!(range_for_line(&starts, length, 0), Some((0, 3)));
    assert_eq!(range_for_line(&starts, length, 1), Some((3, 9)));
    assert_eq!(range_for_line(&starts, length, 2), Some((9, 12)));
    assert_eq!(range_for_line(&starts, length, 3), None);
}

#[test]
fn single_line_text_is_line_zero() {
    let starts = utf16_line_starts("Ada");
    assert_eq!(starts, [0]);
    assert_eq!(line_for_index(&starts, 3), 0);
    assert_eq!(range_for_line(&starts, 3, 0), Some((0, 3)));
}
