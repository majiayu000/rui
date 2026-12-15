use rui::advanced_ui::Theme;
use rui::core::event::{KeyCode, KeyEvent, Modifiers};
use rui::core::{Color, ElementId, Point, Size};
use rui::elements::Input;
use rui::renderer::Primitive;
use rui::testing::mount;

fn has_fill(primitives: &[Primitive], color: Color) -> bool {
    primitives
        .iter()
        .any(|p| matches!(p, Primitive::Quad {background, ..} if *background == color.to_rgba()))
}

fn check_selection(theme: Option<Theme>, focus: Color, selection: Color) {
    let id = ElementId::from(707_u64);
    let mut ui = mount(Size::new(220.0, 64.0), |_| {
        let input = Input::new()
            .id(id)
            .w(200.0)
            .value("Notes")
            .accessibility_label("Text");
        match theme {
            Some(t) => input.theme(t),
            None => input,
        }
    })
    .unwrap();
    assert!(!has_fill(ui.primitives(), selection));
    let point = Point::new(20.0, 16.0);
    assert!(ui.pointer_down(point));
    ui.pointer_up(point);
    ui.frame().unwrap();
    assert_eq!(ui.focused_element(), Some(id));
    assert!(ui.primitives().iter().any(|p| matches!(p,Primitive::Quad {border_color,..} if *border_color == focus.with_alpha(0.3).to_rgba())));
    assert!(!has_fill(ui.primitives(), selection));
    assert!(ui.dispatch_key_event(&KeyEvent::new(KeyCode::A, Modifiers::meta())));
    ui.frame().unwrap();
    let tree = ui.accessibility_tree().unwrap();
    let range = tree.find(id).unwrap().a11y_text_selection().unwrap();
    assert_eq!((range.start(), range.end()), (0, 5));
    let fills: Vec<_> = ui
        .primitives()
        .iter()
        .filter_map(|p| match p {
            Primitive::Quad { background, .. } if background.a > 0.0 => Some(background.to_array()),
            _ => None,
        })
        .collect();
    println!(
        "selected 0..5, expected {:?}, fills {fills:?}",
        selection.to_rgba().to_array()
    );
    assert!(has_fill(ui.primitives(), selection));
}

#[test]
fn light_selection_uses_the_theme_alpha() {
    let t = Theme::light();
    check_selection(Some(t), t.state.focus_ring, t.state.selection);
}

#[test]
fn dark_selection_uses_the_theme_rgb_and_alpha() {
    let t = Theme::dark();
    check_selection(Some(t), t.state.focus_ring, t.state.selection);
}

#[test]
fn customized_selection_is_independent_of_focus() {
    let mut t = Theme::dark();
    t.state.selection = Color::hex(0xfda500).with_alpha(0.55);
    check_selection(Some(t), t.state.focus_ring, t.state.selection);
}

#[test]
fn plain_inputs_keep_their_original_highlight() {
    let focus = Color::hex(0x6366f1);
    check_selection(None, focus, focus.with_alpha(0.22));
}

#[test]
fn disabled_inputs_do_not_show_an_active_selection_or_focus() {
    for t in [Theme::light(), Theme::dark()] {
        let mut ui = mount(Size::new(220.0, 64.0), |_| {
            Input::new()
                .w(200.0)
                .value("Notes")
                .accessibility_label("Text")
                .theme(t)
                .disabled(true)
        })
        .unwrap();
        let point = Point::new(20.0, 16.0);
        ui.pointer_down(point);
        ui.pointer_up(point);
        ui.frame().unwrap();
        assert_eq!(ui.focused_element(), None);
        assert!(has_fill(
            ui.primitives(),
            t.colors.surface_muted.with_alpha(t.state.disabled_opacity)
        ));
        assert!(!has_fill(ui.primitives(), t.state.selection));
    }
}
