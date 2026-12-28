use super::*;
use crate::elements::{Text, text};
use std::cell::Cell;
use std::rc::Rc;

struct CountingView {
    renders: Rc<Cell<u32>>,
    notify_during_render: bool,
}

impl View for CountingView {
    type Element = Text;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
        self.renders.set(self.renders.get() + 1);
        if self.notify_during_render {
            cx.notify();
        }
        text(format!("renders: {}", self.renders.get()))
    }
}

fn runtime_view(context: &mut AppContext, view: CountingView) -> RuntimeView<CountingView> {
    let marker = context.create(());
    let entity = Entity::<CountingView>::new(marker.id());
    let notifier = ViewNotifier::new();
    context.set_runtime_view_notifier(entity.id(), notifier.clone());
    RuntimeView::new(entity, notifier, view)
}

#[test]
fn runtime_view_render_invokes_view_once() {
    let renders = Rc::new(Cell::new(0));
    let mut context = AppContext::new();
    let view = CountingView {
        renders: Rc::clone(&renders),
        notify_during_render: false,
    };
    let mut runtime = runtime_view(&mut context, view);

    let _rendered = runtime.render(&mut context);

    assert_eq!(renders.get(), 1);
}

#[test]
fn view_context_notify_marks_current_view_pending() {
    let mut context = AppContext::new();
    let view = CountingView {
        renders: Rc::new(Cell::new(0)),
        notify_during_render: true,
    };
    let mut runtime = runtime_view(&mut context, view);
    let entity_id = runtime.entity.id();

    let _rendered = runtime.render(&mut context);

    assert!(context.frame.pending_updates.contains(&entity_id));
    assert!(context.frame.needs_rebuild);
    assert!(context.frame.dirty);
}

#[test]
fn runtime_view_notifier_schedules_rebuild() {
    let mut context = AppContext::new();
    let notifier = ViewNotifier::new();
    let marker = context.create(());

    context.set_runtime_view_notifier(marker.id(), notifier.clone());
    notifier.notify();

    assert!(context.consume_runtime_view_notification());
    assert!(context.frame.pending_updates.contains(&marker.id()));
    assert!(context.frame.needs_rebuild);
    assert!(context.frame.dirty);
}

#[test]
fn viewport_size_tracks_open_window_and_updates() {
    let mut context = AppContext::new();

    assert_eq!(context.viewport_size(), Size::ZERO);

    context.register_window(WindowOptions::new().size(320.0, 240.0));
    assert_eq!(context.viewport_size(), Size::new(320.0, 240.0));

    context.set_viewport_size(Size::new(640.0, 480.0));
    assert_eq!(context.viewport_size(), Size::new(640.0, 480.0));
}

#[test]
fn runtime_view_renders_again_after_notification() {
    let renders = Rc::new(Cell::new(0));
    let mut context = AppContext::new();
    let view = CountingView {
        renders: Rc::clone(&renders),
        notify_during_render: false,
    };
    let mut runtime = runtime_view(&mut context, view);
    let notifier = runtime.notifier.clone();

    let _first_render = runtime.render(&mut context);
    context.frame.pending_updates.clear();
    context.frame.needs_rebuild = false;
    context.frame.dirty = false;

    notifier.notify();
    assert!(context.consume_runtime_view_notification());
    let _second_render = runtime.render(&mut context);

    assert_eq!(renders.get(), 2);
}

#[test]
fn notify_during_render_survives_processed_pending_clear() {
    let mut context = AppContext::new();
    let view = CountingView {
        renders: Rc::new(Cell::new(0)),
        notify_during_render: true,
    };
    let mut runtime = runtime_view(&mut context, view);
    let entity_id = runtime.entity.id();

    context.notify(entity_id);
    context.frame.pending_updates.clear();
    context.frame.needs_rebuild = false;
    let _rendered = runtime.render(&mut context);
    if !context.frame.pending_updates.is_empty() {
        context.frame.needs_rebuild = true;
    }

    assert!(context.frame.pending_updates.contains(&entity_id));
    assert!(context.frame.needs_rebuild);
}

#[test]
fn redraw_scheduler_counts_sources_and_coalesces_platform_requests() {
    let mut context = AppContext::new();
    context.frame.pending_updates.clear();
    context.frame.needs_rebuild = false;
    context.frame.dirty = false;

    assert!(context.request_platform_redraw_from(RedrawSource::Element));
    assert!(!context.request_platform_redraw_from(RedrawSource::Element));
    assert!(!context.request_platform_redraw_from(RedrawSource::ViewNotification));

    let counts = context.redraw_source_counts();
    assert_eq!(counts.element, 2);
    assert_eq!(counts.view_notification, 1);
    assert!(context.frame.dirty);
    assert!(context.platform_redraw_pending());

    context.complete_redraw_frame();
    assert!(!context.frame.dirty);
    assert!(!context.platform_redraw_pending());
    assert!(context.request_platform_redraw_from(RedrawSource::PlatformLifecycle));
}

#[test]
fn a_listener_can_release_its_own_child_view() {
    struct Child(Rc<RefCell<Vec<bool>>>);

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let release = cx.listener(|this, cx| {
                let view = cx.entity();
                this.0.borrow_mut().push(cx.app_mut().release(view));
            });
            crate::div().w_full().h_full().on_click(move || {
                release();
                release(); // Already queued when the first listener releases the view.
            })
        }
    }

    let calls = Rc::new(RefCell::new(Vec::new()));
    let child = Cell::new(None);
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let id = child
            .get()
            .unwrap_or_else(|| app.new_view(Child(Rc::clone(&calls))));
        child.set(Some(id));
        crate::div()
            .w_full()
            .h_full()
            .child(crate::elements::view(id))
    })
    .expect("mount child");

    let mut counts = Vec::new();
    for _ in 0..2 {
        // Keep the same tree and click it again after the release.
        session.pointer_down(crate::Point::new(5.0, 5.0));
        assert!(session.pointer_up(crate::Point::new(5.0, 5.0)));
        session.frame().expect("apply listeners");
        counts.push((
            calls.borrow().len(),
            session.app_context().child_view_count(),
        ));
    }
    let again = session
        .app_context_mut()
        .release(child.get().expect("child"));
    assert_eq!(
        (calls.take(), counts, again),
        (vec![true], vec![(1, 0), (1, 0)], false)
    );
}

// Record the state each placement renders. The observer queues its listener
// after the frame has drained the click and just before the view renders.
fn observed_child_renders(
    placements: usize,
    release: bool,
    moved_count: Option<usize>,
) -> Vec<u32> {
    struct Child {
        subscription: Option<crate::Subscription>,
        renders: Rc<RefCell<Vec<u32>>>,
        clicks: Rc<Cell<u32>>,
        updates: u32,
        release: bool,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            self.renders.borrow_mut().push(self.updates);
            let update = cx.listener(|this, cx| {
                this.updates += 1;
                if this.release {
                    let view = cx.entity();
                    assert!(cx.app_mut().release(view));
                }
            });
            let id = cx.entity();
            self.subscription = Some(cx.app_mut().observe(id, move |_, _| update()));
            crate::div()
                .w_full()
                .h(20.0)
                .bg(crate::Color::hex(
                    0x123456 + self.renders.borrow().len() as u32,
                ))
                .on_click(cx.listener(|this, _| this.clicks.set(this.clicks.get() + 1)))
        }
    }

    let renders = Rc::new(RefCell::new(Vec::new()));
    let clicks = Rc::new(Cell::new(0));
    let moved = Cell::new(None);
    let mut child = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let id = *child.get_or_insert_with(|| {
            app.new_view(Child {
                subscription: None,
                renders: Rc::clone(&renders),
                clicks: Rc::clone(&clicks),
                updates: 0,
                release,
            })
        });
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .when(moved.get().is_some(), |root| {
                root.child(crate::div().h(0.0))
            })
            .children((0..moved.get().unwrap_or(placements)).map(|_| crate::elements::view(id)))
            .when(moved_count.is_some() && moved.get().is_none(), |root| {
                root.child(crate::div().h(0.0))
            })
    })
    .expect("mount child");
    assert_eq!(renders.borrow().len(), placements);
    assert_eq!(session.primitives().len(), placements);
    let first = session.primitive_snapshot().expect("visible child");
    session.pointer_down(crate::Point::new(5.0, 5.0));
    assert!(session.pointer_up(crate::Point::new(5.0, 5.0)));
    if moved_count.is_some() {
        moved.set(moved_count);
        session.app_context_mut().request_rebuild();
    }
    session.frame().expect("apply listener from observer");
    assert_eq!(
        session.app_context().child_view_count(),
        usize::from(!release)
    );
    if release {
        for index in 0..placements {
            let point = crate::Point::new(5.0, 5.0 + 20.0 * index as f32);
            session.pointer_down(point);
            assert!(session.pointer_up(point));
            session.frame().expect("old placement");
        }
        session.app_context_mut().request_rebuild();
        session.frame().expect("reuse the old placements");
        assert_eq!(session.primitive_snapshot().expect("retained child"), first);
    }
    assert_eq!(clicks.get(), 1);
    renders.take()
}

#[test]
fn a_listener_queued_by_an_observer_can_release_its_child_view() {
    assert_eq!(observed_child_renders(1, true, None), [0]);
}

#[test]
fn a_listener_can_release_a_view_with_two_placements() {
    assert_eq!(observed_child_renders(2, true, None), [0, 0]);
}

#[test]
fn reordering_two_placements_keeps_both_when_the_listener_releases_them() {
    assert_eq!(observed_child_renders(2, true, Some(2)), [0, 0]);
}

#[test]
#[should_panic(expected = "is placed in a tree but was released, or never created with new_view")]
fn a_third_placement_cannot_reuse_either_of_two_released_placements() {
    observed_child_renders(2, true, Some(3));
}

#[test]
fn an_observer_listener_updates_both_placements_in_the_same_frame() {
    assert_eq!(observed_child_renders(2, false, None), [0, 0, 1, 1]);
}

#[test]
#[should_panic(expected = "is placed in a tree but was released, or never created with new_view")]
fn a_new_placement_rejects_a_released_view() {
    let _ = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let child = app.new_view(CountingView {
            renders: Rc::new(Cell::new(0)),
            notify_during_render: false,
        });
        assert!(app.release(child));
        crate::elements::view(child)
    });
}

#[test]
fn a_first_render_can_release_its_view_and_finish_its_element() {
    struct Once(Rc<Cell<bool>>);

    impl View for Once {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let id = cx.entity();
            assert!(cx.app_mut().release(id));
            crate::div()
                .w_full()
                .h(20.0)
                .bg(crate::Color::hex(0xabcdef))
                .on_click(cx.listener(|this, _| this.0.set(true)))
        }
    }

    let clicked = Rc::new(Cell::new(false));
    let mut child = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let id = *child.get_or_insert_with(|| app.new_view(Once(Rc::clone(&clicked))));
        crate::elements::view(id)
    })
    .expect("first render");
    assert_eq!(session.app_context().child_view_count(), 0);
    assert_eq!(session.primitives().len(), 1);
    let first = session.primitive_snapshot().expect("first element");
    session.pointer_down(crate::Point::new(5.0, 5.0));
    assert!(session.pointer_up(crate::Point::new(5.0, 5.0)));
    session.app_context_mut().request_rebuild();
    session.frame().expect("reuse the completed element");
    assert_eq!(
        session.primitive_snapshot().expect("retained element"),
        first
    );
    assert!(!clicked.get());
}

#[test]
fn a_listener_can_release_a_dirty_sibling_before_its_turn() {
    struct First {
        sibling: Entity<CountingView>,
        subscription: Option<crate::Subscription>,
    }

    impl View for First {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let release = cx.listener(|this, cx| {
                assert!(cx.app_mut().release(this.sibling));
            });
            let id = cx.entity();
            self.subscription = Some(cx.app_mut().observe(id, move |_, _| release()));
            crate::div()
                .w_full()
                .h(20.0)
                .on_click(cx.listener(|this, cx| {
                    cx.app_mut().notify(this.sibling.id());
                }))
        }
    }

    let renders = Rc::new(Cell::new(0));
    let mut children = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let (first, sibling) = *children.get_or_insert_with(|| {
            let sibling = app.new_view(CountingView {
                renders: Rc::clone(&renders),
                notify_during_render: false,
            });
            let first = app.new_view(First {
                sibling,
                subscription: None,
            });
            (first, sibling)
        });
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .child(crate::elements::view(first))
            .child(crate::elements::view(sibling))
    })
    .expect("mount siblings");
    let before = session.primitive_snapshot().expect("sibling text");
    session.pointer_down(crate::Point::new(5.0, 5.0));
    assert!(session.pointer_up(crate::Point::new(5.0, 5.0)));
    session.frame().expect("refresh siblings");
    assert_eq!(session.app_context().child_view_count(), 1);
    assert_eq!(renders.get(), 1);
    assert_eq!(
        session.primitive_snapshot().expect("retained sibling"),
        before
    );
}

#[test]
fn releasing_a_child_drops_its_subscriptions_before_listener_effects() {
    struct Child {
        model: Entity<()>,
        _subscription: crate::Subscription,
        trigger: Option<crate::Subscription>,
        late: bool,
        calls: Rc<RefCell<Vec<&'static str>>>,
        release: bool,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let first = cx.listener(|this, cx| {
                this.calls.borrow_mut().push("first");
                if this.release {
                    let id = cx.entity();
                    assert!(cx.app_mut().release(id));
                }
                cx.app_mut().notify(this.model.id());
            });
            let second = cx.listener(|this, _| this.calls.borrow_mut().push("second"));
            let queue = move || {
                first();
                second();
            };
            let button = crate::div().w_full().h(20.0);
            if self.late {
                // Queue the same two listeners after the frame's initial update pass.
                let id = cx.entity();
                self.trigger = Some(cx.app_mut().observe(id, move |_, _| queue()));
                button.on_click(cx.listener(|_, _| {}))
            } else {
                button.on_click(queue)
            }
        }
    }

    enum Release {
        Never,
        External,
        Listener,
        Observer,
    }

    let run = |release, late| {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let ids = Rc::new(Cell::new(None::<(Entity<Child>, Entity<()>)>));
        let mut held = Vec::new();
        let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
            let (child, _) = ids.get().unwrap_or_else(|| {
                let model = app.create(());
                let watch = |app: &mut AppContext, label| {
                    let calls = Rc::clone(&calls);
                    app.observe(model, move |_, _| calls.borrow_mut().push(label))
                };
                held.push(watch(app, "before"));
                if matches!(release, Release::Observer) {
                    let ids = Rc::clone(&ids);
                    held.push(app.observe(model, move |_, app| {
                        let (child, _) = ids.get().unwrap();
                        assert!(app.release(child));
                    }));
                }
                let subscription = watch(app, "child");
                let child = app.new_view(Child {
                    model,
                    _subscription: subscription,
                    trigger: None,
                    late,
                    calls: Rc::clone(&calls),
                    release: matches!(release, Release::Listener),
                });
                held.push(watch(app, "after"));
                ids.set(Some((child, model)));
                (child, model)
            });
            crate::elements::view(child)
        })
        .expect("mount child");
        if matches!(release, Release::External) {
            let (child, model) = ids.get().expect("mounted");
            assert!(session.app_context_mut().release(child));
            session.app_context_mut().notify(model.id());
        } else {
            let point = crate::Point::new(5.0, 5.0);
            session.pointer_down(point);
            assert!(session.pointer_up(point));
        }
        session.frame().expect("dispatch model notifications");
        calls.take()
    };
    assert_eq!(run(Release::External, false), ["before", "after"]);
    for late in [false, true] {
        assert_eq!(
            run(Release::Never, late),
            ["first", "second", "before", "child", "after"]
        );
        assert_eq!(run(Release::Listener, late), ["first", "before", "after"]);
        assert_eq!(
            run(Release::Observer, late),
            ["first", "second", "before", "after"]
        );
    }
}

#[test]
fn releasing_a_row_lets_its_render_replace_it_immediately() {
    struct Item {
        me: Cell<Option<Entity<Item>>>,
        first: Cell<bool>,
        renders: RefCell<Vec<EntityId>>,
    }

    fn row(item: &Item, cx: &mut ViewContext<Row<Item, crate::Div>>) -> crate::Div {
        let id = cx.entity();
        item.renders.borrow_mut().push(id.id());
        if item.first.replace(false) {
            assert!(cx.app_mut().release(id));
            return crate::div().children(cx.rows(&[item.me.get().unwrap()], row));
        }
        crate::div().w_full().h(20.0)
    }

    let item = Cell::new(None);
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let id = item.get().unwrap_or_else(|| {
            let id = app.create(Item {
                me: Cell::new(None),
                first: Cell::new(true),
                renders: RefCell::new(Vec::new()),
            });
            app.get(id).unwrap().me.set(Some(id));
            item.set(Some(id));
            id
        });
        crate::div().children(app.rows(&[id], row))
    })
    .expect("mount the new row inside the old row");
    session.app_context_mut().request_rebuild();
    session.frame().expect("reuse the replacement");
    assert_eq!(session.app_context().child_view_count(), 1);
    let item = session.app_context().get(item.get().unwrap()).unwrap();
    let renders = item.renders.borrow();
    assert_eq!(renders.len(), 3);
    assert_ne!(renders[0], renders[1]);
    assert_eq!(renders[1], renders[2]);
}

#[test]
fn releasing_a_window_root_marker_keeps_the_roots_queued_listeners() {
    struct Root(Rc<RefCell<Vec<char>>>);

    impl View for Root {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let first = cx.listener(|this, cx| {
                if this.0.borrow().is_empty() {
                    let id = cx.entity();
                    assert!(cx.app_mut().release(id));
                }
                this.0.borrow_mut().push('A');
            });
            let second = cx.listener(|this, _| this.0.borrow_mut().push('B'));
            crate::div().w_full().h_full().on_click(move || {
                first();
                second();
            })
        }
    }

    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut session = crate::testing::mount_view(Size::new(100.0, 50.0), Root(Rc::clone(&calls)))
        .expect("mount window root");
    let point = crate::Point::new(5.0, 5.0);
    for _ in 0..2 {
        session.pointer_down(point);
        assert!(session.pointer_up(point));
        session.frame().expect("run both listeners");
    }
    assert_eq!(calls.take(), ['A', 'B', 'A', 'B']);

    let mut app = crate::testing::headless_app();
    let window = app
        .open_view_window(
            WindowOptions::new().size(100.0, 50.0),
            Root(Rc::clone(&calls)),
        )
        .expect("open a stateful window");
    for _ in 0..2 {
        app.click(window, point).expect("click the window root");
        app.frame().expect("run the window listeners");
    }
    assert_eq!(calls.take(), ['A', 'B', 'A', 'B']);
}

#[test]
fn a_root_listener_queued_while_rendering_keeps_its_window_pending() {
    struct Root {
        fire: Rc<Cell<bool>>,
        value: u32,
        renders: Rc<RefCell<Vec<u32>>>,
    }

    impl View for Root {
        type Element = crate::Div;
        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            if self.fire.replace(false) {
                cx.listener(|this, _| this.value += 1)();
            }
            self.renders.borrow_mut().push(self.value);
            crate::div()
        }
    }

    let fire = Rc::new(Cell::new(false));
    let renders = Rc::new(RefCell::new(Vec::new()));
    let root = Root {
        fire: fire.clone(),
        value: 0,
        renders: renders.clone(),
    };
    let mut session = crate::testing::mount_view(Size::new(100.0, 100.0), root).unwrap();
    fire.set(true);
    session.app_context_mut().request_rebuild();
    session.frame().unwrap();
    assert_eq!(*renders.borrow(), [0, 0]);
    assert!(session.app_context().has_frame_work());
    session.frame().unwrap();
    assert_eq!(*renders.borrow(), [0, 0, 1]);
    assert!(!session.app_context().has_frame_work());
    session.frame().unwrap();
    assert_eq!(*renders.borrow(), [0, 0, 1]);
    assert!(!session.app_context().has_frame_work());
}

#[test]
fn a_retained_root_listener_wakes_only_its_open_window() {
    type Action = Rc<RefCell<Option<Box<dyn Fn()>>>>;
    struct Root(Action, Rc<Cell<u32>>);

    impl View for Root {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let call = cx.listener(|this, cx| {
                if this.1.get() == 0 {
                    let id = cx.entity();
                    assert!(cx.app_mut().release(id));
                }
                this.1.set(this.1.get() + 1);
            });
            self.0.replace(Some(Box::new(call)));
            crate::div()
        }
    }

    let mut app = crate::testing::headless_app();
    let other = app
        .open_window(WindowOptions::new(), |_| crate::div())
        .unwrap();
    let action = Action::default();
    let runs = Rc::new(Cell::new(0));
    let main = app
        .open_view_window(WindowOptions::new(), Root(action.clone(), runs.clone()))
        .unwrap();
    let saved = action.take().unwrap();
    for expected in 1..=2 {
        saved();
        assert!(app.app_context_mut().activate_window(other));
        assert!(!app.app_context().has_frame_work());
        assert!(app.app_context().any_window_has_frame_work());
        assert_eq!(app.frame().unwrap(), [main]);
        assert_eq!(runs.get(), expected);
        assert!(!app.app_context().any_window_has_frame_work());
        assert!(app.frame().unwrap().is_empty());
    }
    assert!(app.close_window(main));
    saved();
    assert!(!app.app_context().any_window_has_frame_work());
    assert!(app.frame().unwrap().is_empty());
    assert_eq!(runs.get(), 2);
}

struct BurstReader(Entity<u32>, Rc<RefCell<Vec<u32>>>);

impl View for BurstReader {
    type Element = crate::Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
        let value = *cx.app().get(self.0).unwrap();
        self.1.borrow_mut().push(value);
        crate::div()
            .w_full()
            .h(20.0)
            .bg(crate::Color::hex(0x123456 + value))
            .on_click(cx.listener(|this, cx| cx.app_mut().notify(this.0.id())))
    }
}

fn observe_burst(app: &mut AppContext, model: Entity<u32>, end: u32) -> crate::Subscription {
    app.observe(model, move |m, app| {
        let value = {
            let mut value = app.get_mut(m).unwrap();
            *value += 1;
            *value
        };
        if value < end {
            app.notify(m.id());
        }
    })
}

#[test]
fn a_deferred_notification_reaches_the_window_that_rendered_before_it_finished() {
    let mut app = crate::testing::headless_app();
    let model = app.app_context_mut().create(0u32);
    let _watch = observe_burst(app.app_context_mut(), model, 65);
    let mut open = || {
        let renders = Rc::new(RefCell::new(Vec::new()));
        let id = app
            .app_context_mut()
            .new_view(BurstReader(model, renders.clone()));
        let window = app
            .open_window(WindowOptions::new(), move |_| {
                crate::div().child(crate::elements::view(id))
            })
            .unwrap();
        (window, renders)
    };
    let (first, a) = open();
    let (second, b) = open();
    app.app_context_mut().notify(model.id());
    assert_eq!(app.frame().unwrap(), [first, second]);
    assert_eq!(*a.borrow(), [0, 64]);
    assert_eq!(*b.borrow(), [0, 65]);
    assert!(!app.app_context().has_frame_work());
    assert!(app.app_context().any_window_has_frame_work());
    assert_eq!(app.frame().unwrap(), [first]);
    assert_eq!(*a.borrow(), [0, 64, 65]);
    assert_eq!(*b.borrow(), [0, 65]);
    assert!(!app.app_context().any_window_has_frame_work());
    assert!(app.frame().unwrap().is_empty());
}

mod opening;
mod placements;
mod reads;
