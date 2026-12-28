//! The public overlay pattern from tests/modal_wheel.rs. The owner itself
//! deliberately contributes no accessibility node.
use super::*;
use crate::advanced_ui::Button;
use crate::core::action::ActionOutcome;
use crate::core::geometry::Size;
use crate::core::style::Style;
use crate::elements::element::{LayoutContext, PaintContext};
use crate::elements::{AnyElement, div};
use crate::renderer::Overlay;
use std::cell::Cell;
use std::rc::Rc;
use taffy::NodeId;

const SIZE: Size = Size::new(600.0, 400.0);

thread_local! {
    static OWNERSHIP_PROBES: Cell<usize> = const { Cell::new(0) };
}

struct Modal {
    owner: ElementId,
    pane: AnyElement,
}

impl Element for Modal {
    fn contains_id(&self, id: ElementId) -> bool {
        OWNERSHIP_PROBES.set(OWNERSHIP_PROBES.get() + 1);
        self.owner == id || self.pane.contains_id(id)
    }

    fn id(&self) -> Option<ElementId> {
        Some(self.owner)
    }

    fn style(&self) -> &Style {
        self.pane.style()
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        self.pane.layout(cx)
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        cx.paint_overlay(
            Overlay::dialog(self.owner, cx.window(), true),
            cx.bounds(),
            |cx| {
                self.pane.paint(cx);
            },
        );
    }

    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        self.pane.dispatch_action(cx, action)
    }

    fn children(&self) -> &[AnyElement] {
        std::slice::from_ref(&self.pane)
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        std::slice::from_mut(&mut self.pane)
    }
}

fn button(id: ElementId, clicked: &Rc<Cell<Option<ElementId>>>) -> Button {
    let clicked = Rc::clone(clicked);
    Button::new("Save")
        .id(id)
        .on_click(move || clicked.set(Some(id)))
}

fn request(
    ui: &mut Presenter<impl Element>,
    id: ElementId,
    tree: Option<&AccessibilityTree>,
) -> [bool; 2] {
    [
        AccessibilityRequest::Focus(true),
        AccessibilityRequest::Action {
            action: AccessibilityAction::Activate,
            value: None,
        },
    ]
    .map(|request| dispatch_accessibility_request(ui, id, &request, tree, "test").0)
}

fn check_modal(
    root: impl Element,
    owner: ElementId,
    target: ElementId,
    blocked: &[ElementId],
    clicked: Rc<Cell<Option<ElementId>>>,
) {
    let mut ui = Presenter::with_root(SIZE, root);
    ui.layout(SIZE).unwrap();
    let check = |ui: &mut Presenter<_>, tree: Option<&AccessibilityTree>| {
        clicked.set(None);
        ui.set_focused_element(None);
        for &id in blocked {
            assert_eq!(request(ui, id, tree), [false; 2]);
            assert_eq!((ui.focused_element(), clicked.get()), (None, None));
        }
        (
            request(ui, target, tree),
            ui.focused_element(),
            clicked.get(),
        )
    };
    let first = check(&mut ui, None);
    ui.paint();
    assert_eq!(ui.scene().overlays().last().unwrap().owner, owner);
    let published = ui.accessibility_tree().unwrap();
    assert!(published.find(owner).is_none());
    assert!(
        published
            .find(target)
            .unwrap()
            .a11y_actions()
            .contains(&AccessibilityAction::Activate)
    );

    let results = [first, check(&mut ui, Some(&published))];
    assert_eq!(results, [([true; 2], Some(target), Some(target)); 2]);
}

#[test]
fn custom_modal_at_the_root_can_focus_and_activate_its_content() {
    let (owner, target) = (ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let modal = Modal {
        owner,
        pane: button(target, &clicked).into(),
    };
    check_modal(modal, owner, target, &[], clicked);
}

#[test]
fn nested_custom_modal_excludes_the_page_and_the_lower_modal() {
    let (outer, owner) = (ElementId::new(), ElementId::new());
    let (page, lower, target) = (ElementId::new(), ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let inner = Modal {
        owner,
        pane: button(target, &clicked).into(),
    };
    let pane = div().child(button(lower, &clicked)).child(inner);
    let root = div().child(button(page, &clicked)).child(Modal {
        owner: outer,
        pane: pane.into(),
    });
    check_modal(root, owner, target, &[page, lower], clicked);
}

#[test]
fn a_custom_modal_in_a_named_dialog_can_expose_multiple_roots() {
    let (owner, lower, target) = (ElementId::new(), ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let pane = div()
        .child(Button::new("Cancel"))
        .child(button(target, &clicked));
    let inner = Modal {
        owner,
        pane: pane.into(),
    };
    let root =
        crate::advanced_ui::dialog("Edit", div().child(button(lower, &clicked)).child(inner));
    check_modal(root, owner, target, &[lower], clicked);
}

#[test]
fn a_custom_modal_cannot_gain_an_unpublished_or_disabled_target() {
    let (owner, target, other) = (ElementId::new(), ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let view = |inside, disabled| {
        let (page, content) = if inside {
            (other, target)
        } else {
            (target, other)
        };
        div().child(button(page, &clicked)).child(Modal {
            owner,
            pane: button(content, &clicked).disabled(disabled).into(),
        })
    };
    for (before, after) in [
        ((true, false), (false, false)),
        ((false, false), (true, false)),
        ((true, false), (true, true)),
        ((true, true), (true, false)),
    ] {
        let mut ui = Presenter::with_root(SIZE, view(before.0, before.1));
        ui.layout(SIZE).unwrap();
        ui.paint();
        let published = ui.accessibility_tree().unwrap();
        *ui.root_mut() = view(after.0, after.1);
        ui.layout(SIZE).unwrap();
        assert_eq!(request(&mut ui, target, Some(&published)), [false; 2]);
        assert_eq!((ui.focused_element(), clicked.get()), (None, None));
    }
}

use crate::core::accessibility::{AccessibilityContext, AccessibilityError};
struct Wrapped<E, F>(E, F);
impl<E, F> Element for Wrapped<E, F>
where
    E: Element,
    F: Fn(&E, &AccessibilityContext) -> Vec<AccessibilityNode> + 'static,
{
    fn id(&self) -> Option<ElementId> {
        self.0.id()
    }
    fn style(&self) -> &Style {
        self.0.style()
    }
    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        self.0.layout(cx)
    }
    fn paint(&mut self, cx: &mut PaintContext) {
        self.0.paint(cx)
    }
    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        self.0.dispatch_action(cx, action)
    }
    fn children(&self) -> &[AnyElement] {
        self.0.children()
    }
    fn children_mut(&mut self) -> &mut [AnyElement] {
        self.0.children_mut()
    }
    fn accessibility_nodes(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Vec<AccessibilityNode>, AccessibilityError> {
        Ok((self.1)(&self.0, cx))
    }
}

fn fixed<E: Element>(element: E, nodes: Vec<AccessibilityNode>) -> impl Element {
    Wrapped(element, move |_: &E, _: &AccessibilityContext| {
        nodes.clone()
    })
}

#[test]
fn a_custom_semantic_wrapper_keeps_its_explicit_modal_boundary() {
    let (owner, sibling, target) = (ElementId::new(), ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let pane = || {
        div()
            .child(button(sibling, &clicked))
            .child(button(target, &clicked))
    };
    let modal = |pane| Modal { owner, pane };
    let action = |id| {
        AccessibilityNode::new(id, AccessibilityRole::Button)
            .with_action(AccessibilityAction::Activate)
    };
    let explicit = AccessibilityNode::new(owner, AccessibilityRole::Dialog)
        .with_modal(true)
        .with_child(action(target));
    let group = AccessibilityNode::new(ElementId::new(), AccessibilityRole::Toolbar)
        .with_child(action(sibling))
        .with_child(explicit.clone());
    // Either the overlay or its anonymous pane may supply the explicit
    // dialog, including after a sibling in a different semantic root.
    let roots: [AnyElement; 3] = [
        fixed(modal(pane().into()), vec![group.clone()]).into(),
        modal(fixed(pane(), vec![group]).into()).into(),
        modal(fixed(pane(), vec![action(sibling), explicit]).into()).into(),
    ];
    let observed = roots.map(|root| {
        let mut ui = Presenter::with_root(SIZE, div().child(root));
        ui.layout(SIZE).unwrap();
        ui.paint();
        let published = ui.accessibility_tree().unwrap();
        assert!(published.find(owner).is_some());
        [None, Some(&published)].map(|tree| {
            clicked.set(None);
            ui.set_focused_element(None);
            let outside = (
                request(&mut ui, sibling, tree),
                ui.focused_element(),
                clicked.get(),
            );
            assert_eq!(request(&mut ui, target, tree), [true; 2]);
            assert_eq!(
                (ui.focused_element(), clicked.get()),
                (Some(target), Some(target))
            );
            outside
        })
    });
    assert_eq!(observed, [[([false; 2], None, None); 2]; 3]);
}

#[test]
fn reparenting_real_nodes_under_an_explicit_dialog_restricts_its_scope() {
    let (owner, sibling, target) = (ElementId::new(), ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let pane = div()
        .child(button(sibling, &clicked))
        .child(button(target, &clicked));
    let root = Modal {
        owner,
        pane: pane.into(),
    };
    let root = Wrapped(root, move |modal: &Modal, cx: &AccessibilityContext| {
        let mut content = modal.accessibility_nodes(cx).unwrap();
        let explicit = AccessibilityNode::new(owner, AccessibilityRole::Dialog)
            .with_modal(true)
            .with_child(content.pop().unwrap());
        vec![
            AccessibilityNode::new(ElementId::new(), AccessibilityRole::Toolbar)
                .with_children(content)
                .with_child(explicit),
        ]
    });
    let mut ui = Presenter::with_root(SIZE, root);
    ui.layout(SIZE).unwrap();
    ui.paint();
    let published = ui.accessibility_tree().unwrap();
    let outside = [None, Some(&published)].map(|tree| {
        clicked.set(None);
        ui.set_focused_element(None);
        let outside = (
            request(&mut ui, sibling, tree),
            ui.focused_element(),
            clicked.get(),
        );
        assert_eq!(request(&mut ui, target, tree), [true; 2]);
        assert_eq!(clicked.get(), Some(target));
        outside
    });
    assert_eq!(outside, [([false; 2], None, None); 2]);
}

#[test]
fn a_cached_modal_button_on_the_page_cannot_carry_its_old_permission() {
    let (owner, page, target) = (ElementId::new(), ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let modal = |id| Modal {
        owner,
        pane: button(id, &clicked).into(),
    };
    let mut ui = Presenter::with_root(SIZE, div().child(modal(page)));
    ui.layout(SIZE).unwrap();
    ui.paint();
    let old = ui.accessibility_tree().unwrap();
    let cached = old.find(page).cloned().unwrap();
    *ui.root_mut() = div()
        .child(fixed(button(page, &clicked), vec![cached]))
        .child(modal(target));
    ui.layout(SIZE).unwrap();
    ui.paint();
    let current = ui.accessibility_tree().unwrap();
    let outside = [None, Some(&old), Some(&current)].map(|tree| {
        clicked.set(None);
        ui.set_focused_element(None);
        (
            request(&mut ui, page, tree),
            ui.focused_element(),
            clicked.get(),
        )
    });
    assert_eq!(outside, [([false; 2], None, None); 3]);
    assert_eq!(request(&mut ui, target, Some(&current)), [true; 2]);
    assert_eq!(clicked.get(), Some(target));
}

#[test]
fn a_custom_modal_can_supply_its_own_button_without_a_group() {
    let (owner, target) = (ElementId::new(), ElementId::new());
    let clicked = Rc::new(Cell::new(None));
    let modal = Modal {
        owner,
        pane: button(target, &clicked).into(),
    };
    let node = AccessibilityNode::new(target, AccessibilityRole::Button)
        .with_action(AccessibilityAction::Activate);
    check_modal(fixed(modal, vec![node]), owner, target, &[], clicked);
}

#[test]
fn a_menu_in_a_transparent_dialog_owns_its_accessibility_items() {
    for regroup in [false, true] {
        let selected = Rc::new(Cell::new(false));
        let record = Rc::clone(&selected);
        let menu = crate::advanced_ui::Menu::new("Actions", [("save", "Save")])
            .on_select(move |value| record.set(value == "save"));
        let modal = Modal {
            owner: ElementId::new(),
            pane: menu.into(),
        };
        let group = ElementId::new();
        let root = Wrapped(modal, move |modal: &Modal, cx: &AccessibilityContext| {
            let nodes = modal.accessibility_nodes(cx).unwrap();
            if regroup {
                vec![
                    AccessibilityNode::new(group, AccessibilityRole::Toolbar)
                        .with_children(nodes[0].a11y_children().to_vec()),
                ]
            } else {
                nodes
            }
        });
        let root = crate::advanced_ui::toolbar("Page").child(root);
        let mut ui = Presenter::with_root(SIZE, root);
        ui.layout(SIZE).unwrap();
        ui.paint();
        let tree = ui.accessibility_tree().unwrap();
        let item = tree.roots()[0].a11y_children()[0].a11y_children()[0].a11y_id();
        for published in [None, Some(&tree)] {
            selected.set(false);
            ui.set_focused_element(None);
            assert_eq!(request(&mut ui, item, published), [true; 2]);
            assert!(selected.get());
        }
    }
}

#[test]
fn implicit_dialog_indexes_visible_tree_rows_once() {
    use crate::advanced_ui::{DataTree, DataTreeItem};
    let hidden = ElementId::new();
    let rows = (0..512).map(|n| DataTreeItem::new(n.to_string(), "Row"));
    let collapsed = DataTreeItem::new("folder", "Folder")
        .child(DataTreeItem::new("nested", "Hidden").id(hidden))
        .expanded(false);
    let tree = DataTree::new(rows.chain([collapsed])).accessibility_label("Files");
    let mut ui = Presenter::with_root(
        SIZE,
        Modal {
            owner: ElementId::new(),
            pane: tree.into(),
        },
    );
    ui.layout(SIZE).unwrap();
    ui.paint();
    OWNERSHIP_PROBES.set(0);
    let snapshot = ui.accessibility_tree().unwrap();
    assert_eq!(snapshot.implicit_members.len(), 514);
    assert!(!snapshot.implicit_members.contains(&hidden));
    assert_eq!(OWNERSHIP_PROBES.get(), 0);
}

#[test]
fn implicit_dialog_indexes_options_of_an_open_select_once() {
    use crate::advanced_ui::{MenuItem, Select};
    let id = ElementId::new();
    let rows = (0..512).map(|n| MenuItem::new(n.to_string(), "City"));
    let select = Select::new("Cities", rows, "0").id(id);
    let mut ui = Presenter::with_root(
        SIZE,
        Modal {
            owner: ElementId::new(),
            pane: select.into(),
        },
    );
    ui.layout(SIZE).unwrap();
    ui.paint();
    assert_eq!(request(&mut ui, id, None), [true; 2]);
    ui.layout(SIZE).unwrap();
    ui.paint();
    OWNERSHIP_PROBES.set(0);
    let snapshot = ui.accessibility_tree().unwrap();
    assert_eq!(snapshot.implicit_members.len(), 514);
    assert_eq!(OWNERSHIP_PROBES.get(), 0);
}

#[test]
fn implicit_dialog_recognizes_anonymous_text_without_per_item_lookups() {
    use crate::elements::{span, styled_text, text};
    let mut content = div().child(text("Skip").accessibility_hidden());
    for _ in 0..256 {
        content = content
            .child(text("Name"))
            .child(styled_text([span("Value")]));
    }
    let owner = ElementId::new();
    let mut ui = Presenter::with_root(
        SIZE,
        Modal {
            owner,
            pane: content.into(),
        },
    );
    ui.layout(SIZE).unwrap();
    ui.paint();
    OWNERSHIP_PROBES.set(0);
    let snapshot = ui.accessibility_tree().unwrap();
    assert_eq!(snapshot.roots().len(), 512);
    assert_eq!(OWNERSHIP_PROBES.get(), 0);
    for node in &snapshot.roots()[..2] {
        let id = node.a11y_id();
        assert!(snapshot.implicit_members.contains(&id));
        assert!(
            dispatch_accessibility_request(
                &mut ui,
                id,
                &AccessibilityRequest::Focus(true),
                Some(&snapshot),
                "test"
            )
            .0
        );
        assert_eq!(ui.focused_element(), Some(id));
    }
}

#[test]
fn implicit_dialog_indexes_an_open_calendar_and_its_days_once() {
    use crate::advanced_ui::{CalendarDate, DatePicker};
    let id = ElementId::new();
    let picker = DatePicker::new("Due date", CalendarDate::new(2026, 6, 12)).id(id);
    let mut ui = Presenter::with_root(
        SIZE,
        Modal {
            owner: ElementId::new(),
            pane: picker.into(),
        },
    );
    ui.layout(SIZE).unwrap();
    ui.paint();
    assert_eq!(request(&mut ui, id, None), [true; 2]);
    ui.layout(SIZE).unwrap();
    ui.paint();
    OWNERSHIP_PROBES.set(0);
    let snapshot = ui.accessibility_tree().unwrap();
    assert_eq!(snapshot.implicit_members.len(), 44);
    assert_eq!(OWNERSHIP_PROBES.get(), 0);
}
