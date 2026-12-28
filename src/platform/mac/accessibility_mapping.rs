fn action_for_selector(selector: Sel) -> Option<AccessibilityAction> {
    if selector == sel!(accessibilityPerformPress) {
        Some(AccessibilityAction::Activate)
    } else if selector == sel!(setAccessibilityValue:) {
        Some(AccessibilityAction::SetValue)
    } else {
        None
    }
}

/// An `accessibilityPerform…` action rui has no handler for, such as AXCancel
/// or AXShowMenu. NSAccessibilityElement implements them as no-ops, so
/// allowing them would offer VoiceOver actions that do nothing. Press,
/// increment and decrement are answered before this is asked.
fn is_undeclared_perform_selector(selector: Sel) -> bool {
    selector.name().to_bytes().starts_with(b"accessibilityPerform")
        && selector != sel!(accessibilityPerformAction:)
}

/// The action AXIncrement (`forward`) or AXDecrement requests on a node with
/// `actions`: a range control steps its value, a scroll area scrolls.
fn step_action(actions: &[AccessibilityAction], forward: bool) -> AccessibilityAction {
    let (step, scroll) = if forward {
        (
            AccessibilityAction::Increment,
            AccessibilityAction::ScrollForward,
        )
    } else {
        (
            AccessibilityAction::Decrement,
            AccessibilityAction::ScrollBackward,
        )
    };
    if actions.contains(&step) {
        step
    } else {
        scroll
    }
}

/// The AXSwitch subrole for switches, AXDialog for dialogs, AXTabButton for
/// tabs, and AXSecureTextField for password fields.
fn native_node_subrole(node: &AccessibilityNode) -> Option<&'static NSAccessibilitySubrole> {
    if node.a11y_role() == AccessibilityRole::TextInput && node.a11y_password() {
        return unsafe { Some(NSAccessibilitySecureTextFieldSubrole) };
    }
    native_subrole(node.a11y_role())
}

fn native_subrole(role: AccessibilityRole) -> Option<&'static NSAccessibilitySubrole> {
    unsafe {
        match role {
            AccessibilityRole::Dialog => Some(NSAccessibilityDialogSubrole),
            AccessibilityRole::Switch => Some(NSAccessibilitySwitchSubrole),
            AccessibilityRole::Tab => Some(NSAccessibilityTabButtonSubrole),
            _ => None,
        }
    }
}

/// The topmost child whose screen frame contains `point`: the last one, as
/// later children paint over earlier ones.
fn hit_child(frames: &[NSRect], point: NSPoint) -> Option<usize> {
    frames.iter().rposition(|frame| {
        point.x >= frame.origin.x
            && point.x < frame.origin.x + frame.size.width
            && point.y >= frame.origin.y
            && point.y < frame.origin.y + frame.size.height
    })
}

fn native_frame_in_parent(bounds: Bounds, parent: Bounds) -> NSRect {
    let x = bounds.x() - parent.x();
    let y = parent.height() - (bounds.y() - parent.y()) - bounds.height();
    NSRect::new(
        NSPoint::new(x as f64, y as f64),
        NSSize::new(bounds.width() as f64, bounds.height() as f64),
    )
}

fn publish_text_semantics(
    element: &RuiAccessibilityElement,
    node: &AccessibilityNode,
) -> Result<(), AccessibilityError> {
    if node.a11y_role() != AccessibilityRole::TextInput {
        *element.ivars().line_starts.borrow_mut() = vec![0];
        element.setAccessibilityInsertionPointLineNumber(0);
        element.setAccessibilityNumberOfCharacters(0);
        element.setAccessibilitySelectedText(None);
        element.setAccessibilitySelectedTextRange(NSRange::new(0, 0));
        element.setAccessibilityVisibleCharacterRange(NSRange::new(0, 0));
        return Ok(());
    }

    let value = node.a11y_value().unwrap_or_default();
    let native_length = value.encode_utf16().count();
    element.setAccessibilityNumberOfCharacters(native_length as isize);
    element.setAccessibilityVisibleCharacterRange(NSRange::new(0, native_length));

    let range = node
        .a11y_text_selection()
        .map(|range| (range.start(), range.end()))
        .or_else(|| node.a11y_text_caret().map(|caret| (caret, caret)))
        .unwrap_or((0, 0));
    let (native_range, caret) = native_selection_and_caret(value, range, node.a11y_text_caret())?;
    element.setAccessibilitySelectedTextRange(native_range);
    let starts = utf16_line_starts(value);
    let caret_line = line_for_index(&starts, caret);
    element.setAccessibilityInsertionPointLineNumber(caret_line as isize);
    *element.ivars().line_starts.borrow_mut() = starts;
    let selected = value
        .get(range.0..range.1)
        .ok_or_else(|| invalid_text_range(range.0, range.1, value.len()))?;
    let selected = NSString::from_str(selected);
    element.setAccessibilitySelectedText(Some(&selected));
    Ok(())
}

/// UTF-16 offsets where each line starts: 0, then just after every newline.
fn utf16_line_starts(value: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut offset = 0;
    for ch in value.chars() {
        offset += ch.len_utf16();
        if ch == '\n' {
            starts.push(offset);
        }
    }
    starts
}

/// The line holding UTF-16 `index`; an index past the end is on the last line.
fn line_for_index(starts: &[usize], index: usize) -> usize {
    starts.partition_point(|&start| start <= index).saturating_sub(1)
}

/// The UTF-16 range of `line`, its newline included, or None past the last line.
fn range_for_line(starts: &[usize], length: usize, line: usize) -> Option<(usize, usize)> {
    let start = *starts.get(line)?;
    let end = starts.get(line + 1).copied().unwrap_or(length);
    Some((start, end.max(start)))
}

fn parse_progress_accessibility_value(source: &str) -> Result<f64, AccessibilityError> {
    source
        .strip_suffix('%')
        .and_then(|value| value.parse::<f64>().ok())
        .map(|value| value / 100.0)
        .ok_or_else(|| AccessibilityError::BridgeFailure {
            message: format!("invalid macOS progress accessibility value: {source}"),
        })
}

fn publish_native_value(
    element: &RuiAccessibilityElement,
    node: &AccessibilityNode,
) -> Result<(), AccessibilityError> {
    match node.a11y_role() {
        AccessibilityRole::Checkbox | AccessibilityRole::Switch => {
            let value = NSNumber::new_bool(node.a11y_checked().unwrap_or(false));
            element.set_native_value(Some(&value));
        }
        AccessibilityRole::Slider | AccessibilityRole::Splitter => {
            let numeric = node.a11y_numeric_value();
            let now = numeric.map(|numeric| numeric.now()).unwrap_or_default();
            element.set_native_value(Some(&NSNumber::new_f64(now)));
            if let Some(numeric) = numeric {
                element.set_native_range(numeric.min(), numeric.max());
            }
        }
        AccessibilityRole::SegmentedOption
        | AccessibilityRole::Tab
        | AccessibilityRole::RadioButton => {
            let value = NSNumber::new_bool(node.a11y_selected().unwrap_or(false));
            element.set_native_value(Some(&value));
        }
        AccessibilityRole::ProgressIndicator => {
            let value = parse_progress_accessibility_value(node.a11y_value().unwrap_or_default())?;
            let value = NSNumber::new_f64(value);
            element.set_native_value(Some(&value));
        }
        AccessibilityRole::Text => {
            let value = node.a11y_value().or(node.a11y_label()).map(NSString::from_str);
            element.set_native_value(value.as_deref().map(|value| value as &AnyObject));
        }
        _ => {
            let value = node.a11y_value().map(NSString::from_str);
            element.set_native_value(value.as_deref().map(|value| value as &AnyObject));
        }
    }
    Ok(())
}

fn publish_value_description(element: &RuiAccessibilityElement, node: &AccessibilityNode) {
    let description = if let Some(position) = node.a11y_scroll_position() {
        Some(format!(
            "horizontal {} of {}, vertical {} of {}",
            position.offset_x(),
            position.max_x(),
            position.offset_y(),
            position.max_y()
        ))
    } else if matches!(
        node.a11y_role(),
        AccessibilityRole::ProgressIndicator
            | AccessibilityRole::SegmentedOption
            | AccessibilityRole::Tab
            | AccessibilityRole::RadioButton
            | AccessibilityRole::Slider
            | AccessibilityRole::Splitter
    ) {
        node.a11y_value()
            .or(node.a11y_label())
            .map(str::to_string)
    } else {
        None
    };
    let description = description.as_deref().map(NSString::from_str);
    element.setAccessibilityValueDescription(description.as_deref());
}

fn accessibility_layout_changed(
    previous: &AccessibilityTree,
    current: &AccessibilityTree,
) -> bool {
    previous.roots().len() != current.roots().len()
        || previous
            .roots()
            .iter()
            .zip(current.roots())
            .any(|(previous, current)| accessibility_node_layout_changed(previous, current))
}

fn accessibility_node_layout_changed(
    previous: &AccessibilityNode,
    current: &AccessibilityNode,
) -> bool {
    previous.a11y_id() != current.a11y_id()
        || previous.a11y_role() != current.a11y_role()
        || previous.a11y_bounds() != current.a11y_bounds()
        || previous.a11y_children().len() != current.a11y_children().len()
        || previous
            .a11y_children()
            .iter()
            .zip(current.a11y_children())
            .any(|(previous, current)| accessibility_node_layout_changed(previous, current))
}

fn post_property_notifications(
    previous: &AccessibilityTree,
    current: &AccessibilityTree,
    elements: &HashMap<ElementId, Retained<RuiAccessibilityElement>>,
) {
    for node in current.roots() {
        post_node_property_notifications(previous, node, elements);
    }
}

fn post_node_property_notifications(
    previous: &AccessibilityTree,
    current: &AccessibilityNode,
    elements: &HashMap<ElementId, Retained<RuiAccessibilityElement>>,
) {
    if let (Some(previous), Some(element)) = (
        find_accessibility_node(previous.roots(), current.a11y_id()),
        elements.get(&current.a11y_id()),
    ) {
        let element: &AnyObject = element;
        unsafe {
            let static_text_changed = current.a11y_role() == AccessibilityRole::Text
                && previous.a11y_label() != current.a11y_label();
            if previous.a11y_value() != current.a11y_value()
                || static_text_changed
                || previous.a11y_checked() != current.a11y_checked()
                || previous.a11y_selected() != current.a11y_selected()
            {
                NSAccessibilityPostNotification(element, NSAccessibilityValueChangedNotification);
            }
            if previous.a11y_label() != current.a11y_label() {
                NSAccessibilityPostNotification(element, NSAccessibilityTitleChangedNotification);
            }
            if previous.a11y_text_caret() != current.a11y_text_caret()
                || previous.a11y_text_selection() != current.a11y_text_selection()
                || previous.a11y_text_composition() != current.a11y_text_composition()
            {
                NSAccessibilityPostNotification(
                    element,
                    NSAccessibilitySelectedTextChangedNotification,
                );
            }
        }
    }
    for child in current.a11y_children() {
        post_node_property_notifications(previous, child, elements);
    }
}

fn find_accessibility_node(
    nodes: &[AccessibilityNode],
    id: ElementId,
) -> Option<&AccessibilityNode> {
    nodes.iter().find_map(|node| {
        (node.a11y_id() == id)
            .then_some(node)
            .or_else(|| find_accessibility_node(node.a11y_children(), id))
    })
}

fn native_selection_and_caret(
    value: &str,
    (start, end): (usize, usize),
    caret: Option<usize>,
) -> Result<(NSRange, usize), AccessibilityError> {
    let selection = native_text_range(value, start, end)?;
    // The selection is ordered, but its active end can be on either side.
    let offset = match caret.unwrap_or(end) {
        i if i == start => selection.location,
        i if i == end => selection.location + selection.length,
        i => native_text_range(value, i, i)?.location,
    };
    Ok((selection, offset))
}

fn native_text_range(
    value: &str,
    start: usize,
    end: usize,
) -> Result<NSRange, AccessibilityError> {
    let prefix = value
        .get(..start)
        .ok_or_else(|| invalid_text_range(start, end, value.len()))?;
    let selected = value
        .get(start..end)
        .ok_or_else(|| invalid_text_range(start, end, value.len()))?;
    Ok(NSRange::new(
        prefix.encode_utf16().count(),
        selected.encode_utf16().count(),
    ))
}

fn invalid_text_range(start: usize, end: usize, value_len: usize) -> AccessibilityError {
    AccessibilityError::BridgeFailure {
        message: format!(
            "invalid accessibility text range {start}..{end} for UTF-8 value length {value_len}"
        ),
    }
}

fn validate_tree(tree: &AccessibilityTree) -> Result<(), AccessibilityError> {
    for node in tree.roots() {
        validate_node(node)?;
    }
    Ok(())
}

fn validate_node(node: &AccessibilityNode) -> Result<(), AccessibilityError> {
    let role = node.a11y_role();
    if role_requires_label(role)
        && node
            .a11y_label()
            .is_none_or(|label| label.trim().is_empty())
    {
        return Err(AccessibilityError::MissingLabel { role });
    }
    if role_requires_value(role)
        && node
            .a11y_value()
            .is_none_or(|value| role != AccessibilityRole::TextInput && value.trim().is_empty())
    {
        return Err(AccessibilityError::MissingValue { role });
    }
    // Validate every fallible native publish value before AppKit elements are mutated.
    // Restoring the element index alone cannot roll back partially written native properties.
    if role == AccessibilityRole::ProgressIndicator {
        parse_progress_accessibility_value(node.a11y_value().unwrap_or_default())?;
    }
    if role == AccessibilityRole::TextInput {
        let value = node.a11y_value().unwrap_or_default();
        if let Some(caret) = node.a11y_text_caret() {
            native_text_range(value, caret, caret)?;
        }
        for range in [node.a11y_text_selection(), node.a11y_text_composition()]
            .into_iter()
            .flatten()
        {
            native_text_range(value, range.start(), range.end())?;
        }
    }
    for child in node.a11y_children() {
        validate_node(child)?;
    }
    Ok(())
}

fn role_requires_label(role: AccessibilityRole) -> bool {
    role != AccessibilityRole::ScrollArea
}

fn role_requires_value(role: AccessibilityRole) -> bool {
    matches!(
        role,
        AccessibilityRole::Checkbox
            | AccessibilityRole::ComboBox
            | AccessibilityRole::RadioButton
            | AccessibilityRole::RadioGroup
            | AccessibilityRole::Slider
            | AccessibilityRole::Splitter
            | AccessibilityRole::Switch
            | AccessibilityRole::DataListItem
            | AccessibilityRole::DataTreeItem
            | AccessibilityRole::MenuItem
            | AccessibilityRole::ProgressIndicator
            | AccessibilityRole::SegmentedControl
            | AccessibilityRole::SegmentedOption
            | AccessibilityRole::Tab
            | AccessibilityRole::TabList
            | AccessibilityRole::TabPanel
            | AccessibilityRole::TextInput
    )
}

/// A text input's role: AXTextArea when it takes several lines.
fn native_node_role(node: &AccessibilityNode) -> &'static NSAccessibilityRole {
    if node.a11y_role() == AccessibilityRole::TextInput && node.a11y_multiline() {
        return unsafe { NSAccessibilityTextAreaRole };
    }
    native_role(node.a11y_role())
}

fn native_role(role: AccessibilityRole) -> &'static NSAccessibilityRole {
    unsafe {
        match role {
            AccessibilityRole::Button => NSAccessibilityButtonRole,
            AccessibilityRole::Checkbox | AccessibilityRole::Switch => NSAccessibilityCheckBoxRole,
            AccessibilityRole::ComboBox => NSAccessibilityPopUpButtonRole,
            AccessibilityRole::RadioButton => NSAccessibilityRadioButtonRole,
            AccessibilityRole::RadioGroup => NSAccessibilityRadioGroupRole,
            AccessibilityRole::Slider => NSAccessibilitySliderRole,
            AccessibilityRole::Splitter => NSAccessibilitySplitterRole,
            AccessibilityRole::DataList => NSAccessibilityListRole,
            AccessibilityRole::DataListItem
            | AccessibilityRole::DataTableRow
            | AccessibilityRole::DataTreeItem => NSAccessibilityRowRole,
            AccessibilityRole::DataTableCell => NSAccessibilityCellRole,
            AccessibilityRole::DataTree => NSAccessibilityOutlineRole,
            AccessibilityRole::Dialog | AccessibilityRole::Status => NSAccessibilityGroupRole,
            AccessibilityRole::Grid => NSAccessibilityGridRole,
            AccessibilityRole::GridCell => NSAccessibilityCellRole,
            AccessibilityRole::Menu => NSAccessibilityMenuRole,
            AccessibilityRole::MenuItem => NSAccessibilityMenuItemRole,
            AccessibilityRole::Popover
            | AccessibilityRole::SegmentedControl
            | AccessibilityRole::TabPanel => NSAccessibilityGroupRole,
            AccessibilityRole::ProgressIndicator => NSAccessibilityProgressIndicatorRole,
            AccessibilityRole::SegmentedOption | AccessibilityRole::Tab => {
                NSAccessibilityRadioButtonRole
            }
            AccessibilityRole::TabList => NSAccessibilityTabGroupRole,
            AccessibilityRole::Text => NSAccessibilityStaticTextRole,
            AccessibilityRole::TextInput => NSAccessibilityTextFieldRole,
            AccessibilityRole::ScrollArea => NSAccessibilityScrollAreaRole,
            AccessibilityRole::Toolbar => NSAccessibilityToolbarRole,
        }
    }
}

fn snapshot_node(node: &AccessibilityNode) -> MacAccessibilityNodeSnapshot {
    MacAccessibilityNodeSnapshot {
        id: node.a11y_id(),
        native_role: if node.a11y_role() == AccessibilityRole::TextInput && node.a11y_multiline() {
            "AXTextArea"
        } else {
            native_role_name(node.a11y_role())
        },
        label: node.a11y_label().map(str::to_string),
        value: node.a11y_value().map(str::to_string),
        enabled: node.a11y_enabled(),
        read_only: node.a11y_read_only(),
        invalid: node.a11y_invalid(),
        focused: node.a11y_focused(),
        selected: node.a11y_selected(),
        checked: node.a11y_checked(),
        native_actions: node
            .a11y_actions()
            .iter()
            .copied()
            .map(native_action_name)
            .collect(),
        children: node.a11y_children().iter().map(snapshot_node).collect(),
    }
}

fn native_role_name(role: AccessibilityRole) -> &'static str {
    match role {
        AccessibilityRole::Button => "AXButton",
        AccessibilityRole::Checkbox | AccessibilityRole::Switch => "AXCheckBox",
        AccessibilityRole::ComboBox => "AXPopUpButton",
        AccessibilityRole::RadioButton => "AXRadioButton",
        AccessibilityRole::RadioGroup => "AXRadioGroup",
        AccessibilityRole::Slider => "AXSlider",
        AccessibilityRole::Splitter => "AXSplitter",
        AccessibilityRole::DataList => "AXList",
        AccessibilityRole::DataListItem => "AXRow",
        AccessibilityRole::DataTableCell => "AXCell",
        AccessibilityRole::DataTableRow => "AXRow",
        AccessibilityRole::DataTree => "AXOutline",
        AccessibilityRole::DataTreeItem => "AXRow",
        AccessibilityRole::Dialog => "AXGroup",
        AccessibilityRole::Grid => "AXGrid",
        AccessibilityRole::GridCell => "AXCell",
        AccessibilityRole::Status => "AXGroup",
        AccessibilityRole::Menu => "AXMenu",
        AccessibilityRole::MenuItem => "AXMenuItem",
        AccessibilityRole::Popover => "AXGroup",
        AccessibilityRole::ProgressIndicator => "AXProgressIndicator",
        AccessibilityRole::SegmentedControl => "AXGroup",
        AccessibilityRole::SegmentedOption => "AXRadioButton",
        AccessibilityRole::Tab => "AXRadioButton",
        AccessibilityRole::TabList => "AXTabGroup",
        AccessibilityRole::TabPanel => "AXGroup",
        AccessibilityRole::Text => "AXStaticText",
        AccessibilityRole::TextInput => "AXTextField",
        AccessibilityRole::ScrollArea => "AXScrollArea",
        AccessibilityRole::Toolbar => "AXToolbar",
    }
}

fn native_action_name(action: AccessibilityAction) -> &'static str {
    match action {
        AccessibilityAction::Activate => "AXPress",
        AccessibilityAction::SetValue => "AXSetValue",
        AccessibilityAction::ScrollForward => "AXScrollDown",
        AccessibilityAction::ScrollBackward => "AXScrollUp",
        AccessibilityAction::Increment => "AXIncrement",
        AccessibilityAction::Decrement => "AXDecrement",
    }
}

fn native_notification_name(kind: AccessibilityAnnouncementKind) -> &'static str {
    match kind {
        AccessibilityAnnouncementKind::FocusChanged => "AXFocusedUIElementChanged",
        AccessibilityAnnouncementKind::ActionFeedback => "AXAnnouncementRequested",
    }
}
