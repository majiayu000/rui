use rui::advanced_ui::Tooltip;
use rui::core::{Point, Size};
use rui::elements::{div, selection_scope, text};
use rui::renderer::Primitive;
use rui::testing::mount;

#[test]
fn a_selection_scope_preserves_tooltip_hover() {
    let bubbles = |scene: &[Primitive]| {
        scene
            .iter()
            .filter(|p| matches!(p, Primitive::Text { content, .. } if content.as_str() == "Help"))
            .count()
    };
    for scoped in [false, true] {
        let mut app = mount(Size::new(240., 120.), |_| {
            let root = div().flex_col().child(div().h(60.));
            let tip = Tooltip::new(text("Hover"), "Help");
            if scoped {
                root.child(selection_scope(tip))
            } else {
                root.child(tip)
            }
        })
        .unwrap();
        assert_eq!(bubbles(app.primitives()), 0);
        app.pointer_move(Point::new(5., 65.));
        app.frame().unwrap();
        assert_eq!(bubbles(app.primitives()), 1, "scoped={scoped}");
        app.pointer_move(Point::new(5., 5.));
        app.frame().unwrap();
        assert_eq!(bubbles(app.primitives()), 0);
    }
}

#[test]
fn an_overlapping_tooltip_does_not_block_text_selection() {
    use rui::core::event::{KeyCode, KeyEvent, Modifiers};

    let mut app = mount(Size::new(240., 20.), |_| {
        selection_scope(Tooltip::new(text("hello world").size(20.), "Help"))
    })
    .unwrap();
    let start = Point::new(1., 5.);
    let end = Point::new(180., 5.);
    app.pointer_move(start);
    app.frame().unwrap();
    let overlays = app.scene().overlays();
    assert_eq!(overlays.len(), 1);
    assert!(overlays[0].bounds.contains(start));
    app.pointer_down(start);
    app.pointer_move(end);
    app.pointer_up(end);
    app.dispatch_key_event(&KeyEvent::new(KeyCode::C, Modifiers::meta()));
    let copied = app
        .app_context()
        .read_from_clipboard()
        .unwrap()
        .map(|item| item.text().to_owned());
    assert_eq!(copied.as_deref(), Some("hello world"));
}
