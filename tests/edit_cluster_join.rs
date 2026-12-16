use rui::core::text_editing::TextEditBuffer;

#[test]
fn joining_two_emoji_leaves_the_caret_after_the_new_grapheme() {
    let mut b = TextEditBuffer::with_text("A👩💻B");
    b.set_cursor("A👩".len()).unwrap();
    b.insert_text("\u{200d}").unwrap();
    assert_eq!(b.text(), "A👩‍💻B");
    assert_eq!(b.cursor(), "A👩‍💻".len());
    b.move_left(false).unwrap();
    assert_eq!(b.cursor(), 1);
    b.move_right(true).unwrap();
    assert_eq!(b.selected_text(), "👩‍💻");
    b.delete_backward().unwrap();
    assert_eq!((b.text(), b.cursor()), ("AB", 1));
    b.undo().unwrap();
    assert_eq!(b.selected_text(), "👩‍💻");
    b.undo().unwrap();
    assert_eq!((b.text(), b.cursor()), ("A👩💻B", "A👩".len()));
    b.redo().unwrap();
    assert_eq!(b.cursor(), "A👩‍💻".len());
    b.delete_backward().unwrap();
    assert_eq!(b.text(), "AB");
}

#[test]
fn typing_a_base_before_a_combining_mark_preserves_one_character() {
    let mut b = TextEditBuffer::with_text("\u{301}x");
    b.set_cursor(0).unwrap();
    b.insert_text("e").unwrap();
    assert_eq!(b.text(), "e\u{301}x");
    assert_eq!(b.cursor(), "e\u{301}".len());
    b.move_left(false).unwrap();
    assert_eq!(b.cursor(), 0);
    b.delete_forward().unwrap();
    assert_eq!((b.text(), b.cursor()), ("x", 0));
}

#[test]
fn deleting_a_separator_between_indicators_leaves_a_valid_caret() {
    let mut b = TextEditBuffer::with_text("🇨 🇳!");
    b.set_cursor("🇨".len()).unwrap();
    b.delete_forward().unwrap();
    assert_eq!(b.text(), "🇨🇳!");
    assert_eq!(b.cursor(), "🇨🇳".len());
    b.delete_backward().unwrap();
    assert_eq!(b.text(), "!");
}
