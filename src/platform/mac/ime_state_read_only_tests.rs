use super::*;
use crate::core::Size;
use crate::core::app::AppContext;
use crate::core::text_editing::{MemoryClipboard, TextSelection};
use crate::elements::{input, text_area};

#[test]
fn in_place_read_only_ends_preedit_but_preserves_focus_and_copy() {
    check_in_place_read_only(None);
    check_in_place_read_only(Some(TextInputCommand::CommitComposition("拼".into())));
    check_in_place_read_only(Some(TextInputCommand::CommitCompositionReplacing {
        text: "拼".into(),
        replacement_range: Utf16TextRange::new(0, 3).unwrap(),
    }));
    check_in_place_read_only(Some(TextInputCommand::CancelComposition));
}

fn check_in_place_read_only(queued: Option<TextInputCommand>) {
    let owner = ElementId::new();
    let mut p = Presenter::with_root(Size::new(240., 80.), input().id(owner).value("原"));
    p.set_focused_element(Some(owner));
    let mut state = NativeImeState::default();
    let select = TextInputCommand::SetAccessibilitySelection(TextSelection::new(0, "原".len()));
    assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, &select).0);
    let begin = TextInputCommand::BeginComposition("pin".into());
    assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, &begin).0);
    assert_eq!(p.root().text_input_snapshot(owner).unwrap().text(), "pin");

    let slot = p.root_mut();
    *slot = std::mem::take(slot).read_only(true);
    let restored = p.root().text_input_snapshot(owner).unwrap();
    assert_eq!(restored.text(), "原");
    assert!(restored.composition().is_none());
    if let Some(event) = &queued {
        assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, event).0);
        assert_eq!(state.composition_owner, None);
    }
    let mut discarded = false;
    let (snapshot, redraw) = snapshot_for_sync(&mut p, &mut state, || discarded = true);
    assert!(snapshot.is_none());
    assert_eq!((discarded, redraw), (queued.is_none(), false));
    assert_eq!(state.composition_owner, None);
    assert_eq!(p.focused_element(), Some(owner));
    let mut clipboard = MemoryClipboard::new();
    assert!(p.root_mut().copy_selection_to(&mut clipboard).unwrap());
    assert_eq!(clipboard.text(), Some("原"));

    let slot = p.root_mut();
    *slot = std::mem::take(slot).read_only(false);
    let (snapshot, _) = snapshot_for_sync(&mut p, &mut state, || panic!("duplicate discard"));
    let restored = snapshot.unwrap();
    assert_eq!(restored.text(), "原");
    assert!(restored.composition().is_none());
    let stale = TextInputCommand::CommitComposition("拼".into());
    assert!(!dispatch_text_input_event_for_owner(&mut p, &mut state, &stale).0);
    let next = TextInputCommand::BeginComposition("new".into());
    assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, &next).0);
    assert_eq!(p.root().text_input_snapshot(owner).unwrap().text(), "new");
}

#[test]
fn rebuilding_read_only_discards_native_state_without_a_second_cancel() {
    let owner = ElementId::new();
    let size = Size::new(240., 80.);
    let mut p = Presenter::with_root(size, text_area().id(owner).value("原"));
    p.set_focused_element(Some(owner));
    let mut state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("pin".into());
    assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, &begin).0);
    let mut app = AppContext::new();
    app.request_window_rebuild();
    p.rebuild_if_needed(&mut app, &mut |_| {
        text_area().id(owner).value("原pin").read_only(true)
    });
    let restored = p.root().text_input_snapshot(owner).unwrap();
    assert_eq!(restored.text(), "原");
    assert!(restored.composition().is_none());
    assert_eq!(p.focused_element(), Some(owner));

    let mut discarded = false;
    let (snapshot, redraw) = snapshot_for_sync(&mut p, &mut state, || discarded = true);
    assert!(snapshot.is_none() && discarded && !redraw);
    assert_eq!(state.composition_owner, None);
    assert_eq!(
        snapshot_for_sync(&mut p, &mut state, || panic!("duplicate discard")),
        (None, false)
    );
}

#[test]
fn reopening_before_sync_retires_commands_for_the_old_mark() {
    use TextInputCommand::*;

    fn check<E: Element + Default>(
        field: E,
        reopen: impl FnOnce(E) -> E,
        stale: &TextInputCommand,
    ) {
        let owner = field.id().unwrap();
        let mut p = Presenter::with_root(Size::new(280., 80.), field);
        p.set_focused_element(Some(owner));
        let mut ime = NativeImeState::default();
        let select = SetAccessibilitySelection(TextSelection::new(1, 2));
        assert!(dispatch_text_input_event_for_owner(&mut p, &mut ime, &select).0);
        let begin = BeginComposition("pin".into());
        assert!(dispatch_text_input_event_for_owner(&mut p, &mut ime, &begin).0);
        assert_eq!(
            p.root().text_input_snapshot(owner).unwrap().text(),
            "ApinCDE"
        );

        let slot = p.root_mut();
        *slot = reopen(std::mem::take(slot));
        let (_, _, discard) = dispatch_text_input_event_for_owner(&mut p, &mut ime, stale);
        let restored = p.root().text_input_snapshot(owner).unwrap();
        assert_eq!(restored.text(), "ABCDE", "{stale:?}");
        assert_eq!(restored.selection(), TextSelection::new(1, 2));
        assert!(restored.composition().is_none());
        assert_eq!(ime.composition_owner, None);
        assert!(discard);

        let insert = InsertText("X".into());
        assert!(dispatch_text_input_event_for_owner(&mut p, &mut ime, &insert).0);
        let next = BeginComposition("next".into());
        assert!(dispatch_text_input_event_for_owner(&mut p, &mut ime, &next).0);
        assert_eq!(
            p.root().text_input_snapshot(owner).unwrap().text(),
            "AXnextCDE"
        );
    }

    let replacement_range = Utf16TextRange::new(1, 3).unwrap();
    for stale in [
        CommitCompositionReplacing {
            text: "拼".into(),
            replacement_range,
        },
        CommitComposition("拼".into()),
        UpdateCompositionReplacing {
            text: "pinyin".into(),
            replacement_range,
        },
        UpdateComposition("pinyin".into()),
        SetCompositionSelection(Utf16TextRange::new(0, 1).unwrap()),
        CancelComposition,
    ] {
        check(
            input().value("ABCDE"),
            |e| e.read_only(true).read_only(false),
            &stale,
        );
        check(
            text_area().value("ABCDE"),
            |e| e.disabled(true).disabled(false),
            &stale,
        );
    }
}

#[test]
fn custom_owner_with_no_snapshot_still_receives_its_composition() {
    use crate::core::style::Style;
    use crate::elements::element::{EventContext, LayoutContext, PaintContext};
    use taffy::prelude::NodeId;

    struct Custom {
        id: ElementId,
        style: Style,
        commands: Vec<TextInputCommand>,
    }
    impl Element for Custom {
        fn id(&self) -> Option<ElementId> {
            Some(self.id)
        }
        fn style(&self) -> &Style {
            &self.style
        }
        fn layout(&mut self, _: &mut LayoutContext) -> NodeId {
            unreachable!()
        }
        fn paint(&mut self, _: &mut PaintContext) {}
        fn handle_text_input_command(
            &mut self,
            _: &mut EventContext,
            command: &TextInputCommand,
        ) -> bool {
            self.commands.push(command.clone());
            true
        }
    }

    let id = ElementId::new();
    let mut p = Presenter::with_root(
        Size::new(280., 80.),
        Custom {
            id,
            style: Style::new(),
            commands: vec![],
        },
    );
    p.set_focused_element(Some(id));
    let mut ime = NativeImeState::default();
    let events = [
        TextInputCommand::BeginComposition("p".into()),
        TextInputCommand::UpdateComposition("pin".into()),
        TextInputCommand::CommitComposition("拼".into()),
    ];
    for event in &events {
        assert!(dispatch_text_input_event_for_owner(&mut p, &mut ime, event).0);
    }
    assert_eq!(p.root().commands, events);
}
