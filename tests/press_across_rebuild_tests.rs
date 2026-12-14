//! Every control that keeps its own hover and press keeps a press across a
//! rebuild between mouse-down and mouse-up, so the release still activates it.

use rui::advanced_ui as ui;
use rui::core::geometry::Bounds;
use rui::core::{ElementId, Point, Size};
use rui::elements::{AnyElement, div};
use rui::renderer::{Primitive, Scene};
use rui::testing::mount;
use std::cell::Cell;
use std::rc::Rc;

const WINDOW: Size = Size::new(480.0, 360.0);
const CONTROL: ElementId = ElementId(42_001);

/// Where to press: the middle, or the last item of a row or a column.
#[derive(Clone, Copy)]
enum At {
    Middle,
    LastInRow,
    LastInColumn,
}

impl At {
    fn point(self, bounds: Bounds) -> Point {
        match self {
            At::Middle => Point::new(bounds.x() + 6.0, bounds.y() + bounds.height() / 2.0),
            At::LastInRow => Point::new(bounds.max_x() - 6.0, bounds.y() + bounds.height() / 2.0),
            At::LastInColumn => Point::new(
                bounds.x() + bounds.width() / 2.0,
                bounds.max_y() - bounds.height() / 4.0,
            ),
        }
    }
}

type Build = fn(Rc<Cell<u32>>) -> AnyElement;

fn count(hits: &Rc<Cell<u32>>) -> impl Fn() + 'static {
    let hits = Rc::clone(hits);
    move || hits.set(hits.get() + 1)
}

fn controls() -> Vec<(&'static str, At, Build)> {
    vec![
        ("button", At::Middle, |hits| {
            ui::button("Press")
                .id(CONTROL)
                .on_click(count(&hits))
                .into()
        }),
        ("checkbox", At::Middle, |hits| {
            let hit = count(&hits);
            ui::checkbox("Check")
                .id(CONTROL)
                .on_change(move |_| hit())
                .into()
        }),
        ("switch", At::Middle, |hits| {
            let hit = count(&hits);
            ui::switch("Toggle")
                .id(CONTROL)
                .on_change(move |_| hit())
                .into()
        }),
        ("radio group", At::LastInColumn, |hits| {
            let hit = count(&hits);
            ui::radio_group("Size", [("s", "Small"), ("l", "Large")], "s")
                .id(CONTROL)
                .on_change(move |_| hit())
                .into()
        }),
        ("segmented control", At::LastInRow, |hits| {
            let hit = count(&hits);
            ui::segmented_control([("a", "Alpha"), ("b", "Beta")], "a")
                .id(CONTROL)
                .on_change(move |_| hit())
                .into()
        }),
        ("tab list", At::LastInRow, |hits| {
            let hit = count(&hits);
            ui::tab_list([("a", "Alpha"), ("b", "Beta")], "a")
                .id(CONTROL)
                .on_change(move |_| hit())
                .into()
        }),
        ("menu", At::LastInColumn, |hits| {
            let hit = count(&hits);
            ui::menu("Actions", [("copy", "Copy"), ("paste", "Paste")])
                .id(CONTROL)
                .on_select(move |_| hit())
                .into()
        }),
        ("data list", At::LastInColumn, |hits| {
            let hit = count(&hits);
            ui::data_list([("one", "One"), ("two", "Two")])
                .id(CONTROL)
                .on_select(move |_| hit())
                .into()
        }),
        ("data tree", At::LastInColumn, |hits| {
            let hit = count(&hits);
            ui::data_tree([
                ui::DataTreeItem::new("one", "One"),
                ui::DataTreeItem::new("two", "Two"),
            ])
            .id(CONTROL)
            .on_select(move |_| hit())
            .into()
        }),
        ("data table row", At::Middle, |hits| {
            ui::data_table_row(["Name", "Value"])
                .id(CONTROL)
                .on_select(count(&hits))
                .into()
        }),
    ]
}

fn bounds_of(scene: &Scene, id: ElementId) -> Option<Bounds> {
    scene
        .layers()
        .iter()
        .flat_map(|layer| layer.hit_regions())
        .find(|region| region.id == id)
        .map(|region| region.bounds)
}

#[test]
fn every_pressable_control_keeps_its_press_across_a_rebuild() {
    let mut lost = Vec::new();
    for (name, at, build) in controls() {
        let hits = Rc::new(Cell::new(0));
        let for_build = Rc::clone(&hits);
        let mut builds = 0;
        let mut session = mount(WINDOW, move |_| {
            builds += 1;
            div()
                .flex_col()
                .p(8.0)
                .child(ui::text(format!("build {builds}")))
                .child(build(Rc::clone(&for_build)))
        })
        .expect("mount");
        session.frame().expect("first frame");
        let bounds =
            bounds_of(session.scene(), CONTROL).unwrap_or_else(|| panic!("{name}: no hit region"));
        let point = at.point(bounds);

        session.pointer_down(point);
        // The tree is built again between the press and the release.
        session.app_context_mut().request_rebuild();
        session.frame().expect("frame that rebuilds the tree");
        assert!(
            session
                .primitives()
                .iter()
                .any(|p| matches!(p, Primitive::Text { content, .. } if &**content == "build 2")),
            "{name}: the tree was rebuilt between press and release"
        );
        session.pointer_up(point);
        session.frame().expect("frame after release");
        if hits.get() != 1 {
            lost.push(name);
        }
    }
    assert!(lost.is_empty(), "the release did not activate: {lost:?}");
}

#[test]
fn a_select_keeps_its_press_across_a_rebuild() {
    let mut builds = 0;
    let mut session = mount(WINDOW, move |_| {
        builds += 1;
        div()
            .p(8.0)
            .child(ui::text(format!("build {builds}")))
            .child(ui::select("Fruit", [("a", "Apple"), ("b", "Banana")], "a").id(CONTROL))
    })
    .expect("mount");
    session.frame().expect("first frame");
    let point = At::Middle.point(bounds_of(session.scene(), CONTROL).expect("select"));
    session.pointer_down(point);
    session.app_context_mut().request_rebuild();
    session.frame().expect("frame that rebuilds the tree");
    session.pointer_up(point);
    session.frame().expect("frame after release");
    assert_eq!(
        session.scene().overlays().len(),
        1,
        "the release still opens the list"
    );
}

#[test]
fn select_rebuild_does_not_commit_a_removed_highlight() {
    use rui::core::event::{KeyCode, KeyEvent, Modifiers};

    let key = |code| KeyEvent::new(code, Modifiers::none());
    let picked = Rc::new(Cell::new(None));
    let sink = picked.clone();
    let replace = Rc::new(Cell::new(false));
    let updated = replace.clone();
    let mut session = mount(WINDOW, move |_| {
        let second = if updated.get() {
            ("c", "Cherry")
        } else {
            ("b", "Banana")
        };
        let sink = sink.clone();
        ui::select("Fruit", [("a", "Apple"), second], "a")
            .id(CONTROL)
            .on_change(move |value| sink.set(Some(value.to_owned())))
    })
    .expect("mount");
    session.request_focus(Some(CONTROL));
    assert!(session.dispatch_key_event(&key(KeyCode::End)));
    session.frame().expect("highlight Banana");
    replace.set(true);
    session.app_context_mut().request_rebuild();
    session.frame().expect("replace Banana");

    assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
    assert_eq!(
        picked.take(),
        None,
        "neither the old nor the replacement row"
    );
    assert!(session.dispatch_key_event(&key(KeyCode::End)));
    assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
    assert_eq!(picked.take().as_deref(), Some("c"));
}

#[test]
fn select_rebuild_refreshes_disabled_rows_but_keeps_an_unchanged_press() {
    for disable in [false, true] {
        let hits = Rc::new(Cell::new(0));
        let sink = hits.clone();
        let disabled = Rc::new(Cell::new(false));
        let updated = disabled.clone();
        let mut session = mount(WINDOW, move |_| {
            let banana = ui::MenuItem::new("b", "Banana").disabled(updated.get());
            let sink = sink.clone();
            ui::select("Fruit", [ui::MenuItem::new("a", "Apple"), banana], "a")
                .id(CONTROL)
                .on_change(move |_| sink.set(sink.get() + 1))
        })
        .expect("mount");
        let trigger = Point::new(20.0, 18.0);
        assert!(session.pointer_down(trigger));
        assert!(session.pointer_up(trigger));
        session.frame().expect("open list");
        let second = Point::new(20.0, 100.0);
        assert!(session.pointer_down(second));
        disabled.set(disable);
        session.app_context_mut().request_rebuild();
        session.frame().expect("rebuild while pressed");
        let tree = session.accessibility_tree().expect("tree");
        let menu = &tree.find(CONTROL).expect("select").a11y_children()[0];
        let row = &menu.a11y_children()[1];
        assert_eq!(row.a11y_label(), Some("Banana"));
        assert_eq!(row.a11y_enabled(), !disable);
        assert_eq!(row.a11y_actions().is_empty(), disable);
        session.pointer_up(second);
        assert_eq!(hits.get(), u32::from(!disable));
    }
}

#[test]
fn styled_link_keeps_only_the_matching_press_across_rebuilds() {
    use rui::core::event::{Event, FocusEvent};
    use rui::elements::{span, styled_text};

    for change in [
        "same", "target", "removed", "label", "handler", "outside", "blur",
    ] {
        let hits = Rc::new(Cell::new((0, 0)));
        let sink = hits.clone();
        let mut build = 0;
        let mut session = mount(WINDOW, move |_| {
            build += 1;
            let version = build;
            let link = match (version, change) {
                (2, "target") => span("Docs").link("other"),
                (2, "removed") => span("Docs"),
                (2, "label") => span("News").link("docs"),
                _ => span("Docs").link("docs"),
            };
            // A second occurrence must not keep the first link pressed.
            let text = styled_text([
                link,
                span(format!(" build {version} ")),
                span("Copy").link("docs"),
            ]);
            let hits = sink.clone();
            div().child(if version == 2 && change == "handler" {
                text
            } else {
                text.on_link(move |target| {
                    assert_eq!(target, "docs");
                    hits.set((hits.get().0 + 1, version));
                })
            })
        })
        .expect("mount");
        let point = session
            .primitives()
            .iter()
            .find_map(|p| match p {
                Primitive::Text {
                    content, bounds, ..
                } if &**content == "Docs" => Some(At::Middle.point(*bounds)),
                _ => None,
            })
            .expect("link was painted");
        assert!(session.pointer_down(point));
        // Restore the original link after an intervening change, so the
        // release check alone cannot conceal stale press state.
        for _ in 0..2 {
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuilt");
        }
        assert_eq!(hits.get(), (0, 0), "no activation on rebuild");
        if change == "blur" {
            session.dispatch_window_event(&Event::Blur(FocusEvent { focused: false }));
        }
        let release = if change == "outside" {
            Point::new(450.0, 300.0)
        } else {
            point
        };
        session.pointer_up(release);
        let expected = if change == "same" { (1, 3) } else { (0, 0) };
        assert_eq!(hits.get(), expected, "{change}");
        session.pointer_up(point);
        assert_eq!(hits.get(), expected, "second release: {change}");
    }
}

#[test]
fn menu_rebuild_keeps_a_press_only_for_the_same_enabled_command() {
    for change in ["other", "value", "label", "disabled", "reorder"] {
        let phase = Rc::new(Cell::new(0));
        let current = phase.clone();
        let picked = Rc::new(Cell::new(None));
        let sink = picked.clone();
        let mut session = mount(WINDOW, move |_| {
            let mut rows = [
                ui::MenuItem::new("copy", "Copy"),
                ui::MenuItem::new("paste", "Paste"),
            ];
            if current.get() == 1 {
                match change {
                    "other" => rows[0] = ui::MenuItem::new("cut", "Cut"),
                    "value" => rows[1] = ui::MenuItem::new("other", "Paste"),
                    "label" => rows[1] = ui::MenuItem::new("paste", "Paste plain text"),
                    "disabled" => rows[1] = ui::MenuItem::new("paste", "Paste").disabled(true),
                    "reorder" => rows.swap(0, 1),
                    _ => unreachable!(),
                }
            }
            let sink = sink.clone();
            div().child(
                ui::menu("Actions", rows)
                    .id(CONTROL)
                    .on_select(move |value| sink.set(Some(value.to_owned()))),
            )
        })
        .expect("mount");
        let point = At::LastInColumn.point(bounds_of(session.scene(), CONTROL).expect("menu"));
        assert!(session.pointer_down(point));
        // A transient replacement must cancel the press even when the
        // original command is restored before the release.
        for step in 1..=2 {
            phase.set(step);
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuilt");
        }
        session.pointer_up(point);
        assert_eq!(
            picked.take().as_deref(),
            (change == "other").then_some("paste"),
            "{change}"
        );
        assert!(session.pointer_down(point));
        session.pointer_up(point);
        assert_eq!(picked.take().as_deref(), Some("paste"));
    }
}

#[test]
fn menu_rebuild_does_not_activate_a_replacement_at_the_highlighted_index() {
    use rui::core::event::{KeyCode, KeyEvent, Modifiers};

    let key = |code| KeyEvent::new(code, Modifiers::none());
    for activate in [KeyCode::Enter, KeyCode::Space] {
        let picked = Rc::new(Cell::new(None));
        let sink = picked.clone();
        let replaced = Rc::new(Cell::new(false));
        let changed = replaced.clone();
        let mut session = mount(WINDOW, move |_| {
            let last = if changed.get() {
                ("cut", "Cut")
            } else {
                ("paste", "Paste")
            };
            let sink = sink.clone();
            ui::menu("Actions", [("copy", "Copy"), last])
                .id(CONTROL)
                .on_select(move |value| sink.set(Some(value.to_owned())))
        })
        .expect("mount");
        session.request_focus(Some(CONTROL));
        assert!(session.dispatch_key_event(&key(KeyCode::End)));
        session.frame().expect("highlight Paste");
        replaced.set(true);
        session.app_context_mut().request_rebuild();
        session.frame().expect("replace Paste");
        session.dispatch_key_event(&key(activate));
        assert_eq!(picked.take(), None);
        assert!(session.dispatch_key_event(&key(KeyCode::End)));
        assert!(session.dispatch_key_event(&key(activate)));
        assert_eq!(picked.take().as_deref(), Some("cut"));
    }
}
