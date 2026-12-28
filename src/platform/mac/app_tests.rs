use super::*;
use crate::core::accessibility::{
    AccessibilityAnnouncement, AccessibilityAnnouncementKind, AccessibilityNode,
    AccessibilityRole, AccessibilityTree,
};
use crate::core::event::ScrollEvent;
use crate::core::text_editing::TextInputCommand;
use crate::platform::window::PlatformImeEvent;

/// Redraw source each `PlatformWindowEvent` variant is classified as, or
/// `None` when the event must not mark a redraw at all.
fn classified_source(event: &PlatformWindowEvent) -> Option<RedrawSource> {
    let mut context = AppContext::new();
    let before = context.redraw_source_counts();
    mark_platform_event_redraw(event, &mut context);
    let after = context.redraw_source_counts();

    let changed = [
        (RedrawSource::Explicit, before.explicit, after.explicit),
        (
            RedrawSource::ViewNotification,
            before.view_notification,
            after.view_notification,
        ),
        (RedrawSource::Element, before.element, after.element),
        (
            RedrawSource::PlatformLifecycle,
            before.platform_lifecycle,
            after.platform_lifecycle,
        ),
        (
            RedrawSource::PlatformResize,
            before.platform_resize,
            after.platform_resize,
        ),
        (
            RedrawSource::PlatformScaleFactor,
            before.platform_scale_factor,
            after.platform_scale_factor,
        ),
        (
            RedrawSource::PlatformFocus,
            before.platform_focus,
            after.platform_focus,
        ),
        (
            RedrawSource::PlatformInput,
            before.platform_input,
            after.platform_input,
        ),
        (
            RedrawSource::PlatformRedraw,
            before.platform_redraw,
            after.platform_redraw,
        ),
    ]
    .into_iter()
    .filter(|(_, before, after)| after > before)
    .map(|(source, _, _)| source)
    .collect::<Vec<_>>();

    match changed.as_slice() {
        [] => None,
        [source] => Some(*source),
        many => panic!("one event marked {} redraw sources: {many:?}", many.len()),
    }
}

#[test]
fn every_platform_event_maps_to_its_redraw_source() {
    let cases = [
        (
            PlatformWindowEvent::Created,
            Some(RedrawSource::PlatformLifecycle),
        ),
        (
            PlatformWindowEvent::CloseRequested,
            Some(RedrawSource::PlatformLifecycle),
        ),
        (
            PlatformWindowEvent::QuitRequested,
            Some(RedrawSource::PlatformLifecycle),
        ),
        (
            PlatformWindowEvent::ReopenRequested,
            Some(RedrawSource::PlatformLifecycle),
        ),
        (
            PlatformWindowEvent::Minimized(false),
            Some(RedrawSource::PlatformLifecycle),
        ),
        (PlatformWindowEvent::Minimized(true), None),
        (
            PlatformWindowEvent::Resized(Size::new(320.0, 240.0)),
            Some(RedrawSource::PlatformResize),
        ),
        (
            PlatformWindowEvent::ScaleFactorChanged(2.0),
            Some(RedrawSource::PlatformScaleFactor),
        ),
        (
            PlatformWindowEvent::FocusChanged(true),
            Some(RedrawSource::PlatformFocus),
        ),
        (
            PlatformWindowEvent::FocusChanged(false),
            Some(RedrawSource::PlatformFocus),
        ),
        (
            PlatformWindowEvent::ApplicationActivated(true),
            Some(RedrawSource::PlatformFocus),
        ),
        (
            PlatformWindowEvent::ApplicationActivated(false),
            Some(RedrawSource::PlatformFocus),
        ),
        (
            PlatformWindowEvent::RedrawRequested,
            Some(RedrawSource::PlatformRedraw),
        ),
        (
            PlatformWindowEvent::Input(PlatformInputEvent::KeyDown(KeyEvent::new(
                KeyCode::Enter,
                Modifiers::none(),
            ))),
            Some(RedrawSource::PlatformInput),
        ),
    ];

    for (event, expected) in cases {
        assert_eq!(
            classified_source(&event),
            expected,
            "unexpected redraw source for {event:?}"
        );
    }
}

#[test]
fn minimizing_leaves_the_context_clean_while_restoring_dirties_it() {
    let mut context = AppContext::new();
    context.frame.dirty = false;
    mark_platform_event_redraw(&PlatformWindowEvent::Minimized(true), &mut context);
    assert!(!context.frame.dirty, "minimizing must not request a frame");

    mark_platform_event_redraw(&PlatformWindowEvent::Minimized(false), &mut context);
    assert!(context.frame.dirty, "restoring must request a frame");
}

#[test]
fn native_viewport_resize_sync_requests_one_rebuild() {
    let initial_size = Size::new(320.0, 240.0);
    let resized = Size::new(640.0, 480.0);
    let mut context = AppContext::new();
    context.set_viewport_size(initial_size);
    context.frame.needs_rebuild = false;

    assert!(synchronize_viewport_after_platform_events(
        &mut context,
        resized,
        initial_size,
    ));
    assert_eq!(context.viewport_size(), resized);
    assert!(context.frame.needs_rebuild);

    context.frame.needs_rebuild = false;
    assert!(!synchronize_viewport_after_platform_events(
        &mut context,
        resized,
        resized,
    ));
    assert!(!context.frame.needs_rebuild);
}

#[test]
fn presented_frame_reports_the_viewport_owned_by_app_context() {
    let initial_size = Size::new(320.0, 240.0);
    let resized = Size::new(640.0, 480.0);
    let mut context = AppContext::new();
    context.set_viewport_size(initial_size);
    let mut presenter = Presenter::with_root(initial_size, crate::elements::div());

    synchronize_viewport_after_platform_events(&mut context, resized, initial_size);
    let viewport_size = context.viewport_size();
    if let Err(err) = presenter.layout(viewport_size) {
        panic!("layout failed: {err}");
    }
    presenter.paint();
    presenter.complete_presented_frame(None);

    match presenter.last_frame() {
        Some(frame) => assert_eq!(frame.viewport_size, resized),
        None => panic!("expected a recorded frame"),
    }
}

#[test]
fn deferred_frame_requeues_the_platform_redraw() {
    let mut context = AppContext::new();

    assert!(mark_deferred_frame_for_retry(&mut context, false));
    assert!(context.platform_redraw_pending());
    assert!(!mark_deferred_frame_for_retry(&mut context, true));
}

#[test]
fn ime_commit_events_are_forwarded_as_text_input_events() {
    let mut ordered_input_events = Vec::new();

    append_input_event(
        PlatformInputEvent::Ime(PlatformImeEvent::Commit("你好".to_string())),
        &mut ordered_input_events,
    );

    match ordered_input_events.as_slice() {
        [OrderedInputEvent::Text((TextInputCommand::CommitComposition(text), None))] => {
            assert_eq!(text, "你好");
        }
        other => panic!("expected one committed text input event, got {other:?}"),
    }
}

#[test]
fn key_and_text_input_events_preserve_platform_order() {
    let mut ordered_input_events = Vec::new();

    append_input_event(
        PlatformInputEvent::Ime(PlatformImeEvent::Commit("done".to_string())),
        &mut ordered_input_events,
    );
    append_input_event(
        PlatformInputEvent::Mouse(PlatformMouseEvent {
            kind: PlatformMouseEventKind::Down,
            position: Point::new(12.0, 18.0),
            button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        }),
        &mut ordered_input_events,
    );
    append_input_event(
        PlatformInputEvent::Scroll(ScrollEvent {
            position: Point::new(12.0, 18.0),
            delta_x: 0.0,
            delta_y: 4.0,
            modifiers: Modifiers::none(),
        }),
        &mut ordered_input_events,
    );
    append_input_event(
        PlatformInputEvent::KeyDown(KeyEvent::new(KeyCode::Enter, Modifiers::none())),
        &mut ordered_input_events,
    );

    assert!(matches!(
        ordered_input_events.as_slice(),
        [
            OrderedInputEvent::Text((TextInputCommand::CommitComposition(text), None)),
            OrderedInputEvent::Pointer(pointer, _),
            OrderedInputEvent::Scroll(scroll),
            OrderedInputEvent::Key {
                is_down: true,
                event
            }
        ] if text == "done"
            && pointer.position == Point::new(12.0, 18.0)
            && scroll.delta_y == 4.0
            && event.key == KeyCode::Enter
    ));
}

#[test]
fn retained_focus_announcements_drop_stale_targets_before_replay() {
    let stale = ElementId::from(1);
    let current = ElementId::from(2);
    let published = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(current, AccessibilityRole::Button, "Current")
            .expect("label")
            .with_focused(true),
    ]);
    let announcements = vec![
        AccessibilityAnnouncement::new(
            stale,
            AccessibilityAnnouncementKind::FocusChanged,
            "stale",
        ),
        AccessibilityAnnouncement::new(
            current,
            AccessibilityAnnouncementKind::ActionFeedback,
            "activated",
        ),
        AccessibilityAnnouncement::new(
            current,
            AccessibilityAnnouncementKind::FocusChanged,
            "current",
        ),
    ];

    let filtered =
        filter_retained_accessibility_announcements(announcements, &published, Some(current));

    assert_eq!(
        filtered,
        [
            AccessibilityAnnouncement::new(
                current,
                AccessibilityAnnouncementKind::ActionFeedback,
                "activated",
            ),
            AccessibilityAnnouncement::new(
                current,
                AccessibilityAnnouncementKind::FocusChanged,
                "current",
            ),
        ]
    );
}

#[test]
fn retained_focus_announcements_preserve_order_before_action_feedback() {
    let id = ElementId::from(3);
    let published = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(id, AccessibilityRole::Button, "Button")
            .expect("label")
            .with_focused(true),
    ]);
    let announcements = vec![
        AccessibilityAnnouncement::new(id, AccessibilityAnnouncementKind::FocusChanged, "focused"),
        AccessibilityAnnouncement::new(
            id,
            AccessibilityAnnouncementKind::ActionFeedback,
            "activated",
        ),
    ];

    let filtered =
        filter_retained_accessibility_announcements(announcements, &published, Some(id));

    assert_eq!(
        filtered,
        [
            AccessibilityAnnouncement::new(
                id,
                AccessibilityAnnouncementKind::FocusChanged,
                "focused",
            ),
            AccessibilityAnnouncement::new(
                id,
                AccessibilityAnnouncementKind::ActionFeedback,
                "activated",
            ),
        ],
        "surviving FocusChanged must keep its original position ahead of ActionFeedback"
    );
}

#[test]
fn retained_focus_announcements_are_dropped_when_focus_clears() {
    let id = ElementId::from(7);
    let published = AccessibilityTree::new(vec![
        AccessibilityNode::label_required(id, AccessibilityRole::Button, "Button")
            .expect("label")
            .with_focused(false),
    ]);
    let announcements = vec![AccessibilityAnnouncement::new(
        id,
        AccessibilityAnnouncementKind::FocusChanged,
        "stale",
    )];

    assert!(
        filter_retained_accessibility_announcements(announcements, &published, None).is_empty()
    );
}

#[test]
fn held_events_come_back_before_new_ones_in_arrival_order() {
    let (first, second) = (WindowId::new(1), WindowId::new(2));
    let mut held = HeldEvents::default();
    held.hold(
        [first, second].into_iter(),
        vec![
            vec![MacWindowEvent::Platform(
                PlatformWindowEvent::RedrawRequested,
            )],
            Vec::new(),
        ],
    );
    held.hold(
        [first, second].into_iter(),
        vec![
            vec![MacWindowEvent::Platform(PlatformWindowEvent::Created)],
            Vec::new(),
        ],
    );

    let (events, held_since) = held.take(
        first,
        vec![MacWindowEvent::Platform(
            PlatformWindowEvent::CloseRequested,
        )],
    );
    let events: Vec<_> = events
        .into_iter()
        .map(|event| match event {
            MacWindowEvent::Platform(event) => format!("{event:?}"),
            _ => panic!("only platform events were held"),
        })
        .collect();
    assert_eq!(events, ["RedrawRequested", "Created", "CloseRequested",]);
    assert!(held_since.is_some());

    // A window with nothing held gets its new events and no hold time.
    let (events, held_since) = held.take(second, Vec::new());
    assert!(events.is_empty());
    assert!(held_since.is_none());
    // Taking empties the hold.
    assert!(held.take(first, Vec::new()).1.is_none());
}

#[test]
fn idle_requests_are_synchronized_before_sleeping() {
    let mut context = AppContext::new();
    context.running = true;
    context.frame.needs_rebuild = false;
    context.frame.dirty = false;
    context.set_frame_interval(std::time::Duration::from_secs(10));
    let mut ticks = Vec::new();
    let mut pass = |cx: &mut AppContext| {
        run_between_frames(
            cx,
            &HeldEvents::default(),
            Instant::now(),
            || false,
            |cx| ticks.push(cx.animation_frame_requested()),
        )
    };

    context.defer(crate::core::TaskPriority::Idle, |cx| {
        cx.set_menus(vec![crate::core::menu::Menu::new("File")]);
    });
    assert!(pass(&mut context));
    assert!(context.take_menu_bar_update());
    assert!(!context.has_pending_work());

    context.defer(crate::core::TaskPriority::Idle, |cx| {
        cx.request_animation_frame();
    });
    pass(&mut context);
    assert!(!context.has_pending_work());
    assert_eq!(ticks, [false, false, true]);
}

#[test]
fn idle_yields_to_held_input_native_events_and_the_frame_budget() {
    let mut context = AppContext::new();
    context.running = true;
    context.set_frame_interval(std::time::Duration::from_secs(10));
    context.defer(crate::core::TaskPriority::Idle, |cx| cx.quit());
    let window = WindowId::new(1);
    let key = PlatformInputEvent::KeyDown(KeyEvent::new(KeyCode::Enter, Modifiers::none()));
    let mut held = HeldEvents::default();
    held.hold(
        [window].into_iter(),
        vec![vec![MacWindowEvent::Platform(PlatformWindowEvent::Input(key))]],
    );
    let run = |cx: &mut AppContext, held: &HeldEvents, start, pending| {
        run_between_frames(cx, held, start, || pending, |_| {})
    };

    run(&mut context, &held, Instant::now(), false);
    held.hold([window].into_iter(), vec![Vec::new()]);
    run(&mut context, &held, Instant::now(), false);
    assert!(context.is_running() && context.has_idle_work());
    assert_eq!(held.take(window, Vec::new()).0.len(), 1);

    let now = Instant::now();
    let expired = now - context.idle_budget();
    run(&mut context, &held, expired, false);
    run(&mut context, &held, now, true);
    assert!(context.is_running() && context.has_idle_work());
    assert!(!run(&mut context, &held, now, false));
    assert!(!context.is_running() && !context.has_idle_work());
}

#[test]
fn idle_context_menu_waits_for_the_new_windows_frame() {
    let mut context = AppContext::new();
    context.running = true;
    let first = context.register_window(WindowOptions::default());
    context.frame.needs_rebuild = false;
    context.frame.dirty = false;
    context.set_frame_interval(std::time::Duration::from_secs(10));
    context.defer(crate::core::TaskPriority::Idle, move |cx| {
        let next = cx.open_window(WindowOptions::default(), |_| crate::elements::div());
        assert!(cx.close_window(first));
        assert_eq!(cx.active_window(), Some(next));
        cx.show_context_menu(crate::core::menu::Menu::new("Edit"), Point::new(4.0, 5.0));
        cx.request_redraw();
    });

    let sync_now = run_between_frames(
        &mut context,
        &HeldEvents::default(),
        Instant::now(),
        || false,
        |_| {},
    );
    assert!(context.has_pending_work());
    assert!(!sync_now, "only the old native window is available");
    let pending = context.take_pending_windows();
    assert_eq!(pending.len(), 1);
    let request = context
        .take_context_menu()
        .expect("menu for the next frame");
    assert_eq!(request.window, Some(pending[0].id));
}
