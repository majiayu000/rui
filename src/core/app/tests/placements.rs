//! Listener order across multiple placements of the same child view.

use super::*;

#[derive(Clone, Copy)]
enum FollowUp {
    Release,
    ReleaseWithBacklog,
    CountTo(u32),
}

// A click notifies the view. Its observer queues a listener which emits an
// event, then the subscriber queues another listener for the same view.
fn subscriber_renders(placements: usize, follow_up: FollowUp, frames: usize) -> Vec<u32> {
    struct Child {
        model: Entity<()>,
        subscriptions: Option<(crate::Subscription, crate::Subscription)>,
        updates: u32,
        renders: Rc<RefCell<Vec<u32>>>,
        follow_up: FollowUp,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            self.renders.borrow_mut().push(self.updates);
            if self.subscriptions.is_none() {
                let start = cx.listener(|this, cx| {
                    this.updates += 1;
                    cx.app_mut().emit(this.model, ());
                });
                let next = cx.listener(|this, cx| match this.follow_up {
                    FollowUp::Release | FollowUp::ReleaseWithBacklog => {
                        let id = cx.entity();
                        assert!(cx.app_mut().release(id));
                    }
                    FollowUp::CountTo(end) => {
                        this.updates += 1;
                        if this.updates < end {
                            cx.app_mut().emit(this.model, ());
                        }
                    }
                });
                let id = cx.entity();
                let mut started = false;
                let observer = cx.app_mut().observe(id, move |_, _| {
                    if !started {
                        started = true;
                        start();
                    }
                });
                let mut remaining = if matches!(self.follow_up, FollowUp::ReleaseWithBacklog) {
                    64
                } else {
                    0
                };
                let subscriber = cx
                    .app_mut()
                    .subscribe(self.model, move |model, _: &(), app| {
                        next();
                        if remaining > 0 {
                            remaining -= 1;
                            app.emit(model, ());
                        }
                    });
                self.subscriptions = Some((observer, subscriber));
            }
            crate::div()
                .w_full()
                .h(20.0)
                .on_click(cx.listener(|_, _| {}))
        }
    }

    let renders = Rc::new(RefCell::new(Vec::new()));
    let mut child = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let id = *child.get_or_insert_with(|| {
            let model = app.create(());
            app.new_view(Child {
                model,
                subscriptions: None,
                updates: 0,
                renders: Rc::clone(&renders),
                follow_up,
            })
        });
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .children((0..placements).map(|_| crate::elements::view(id)))
    })
    .expect("mount child");
    let point = crate::Point::new(5.0, 5.0);
    session.pointer_down(point);
    assert!(session.pointer_up(point));
    for _ in 0..frames {
        session.frame().expect("apply subscriber listeners");
    }
    assert_eq!(
        session.app_context().child_view_count(),
        usize::from(matches!(follow_up, FollowUp::CountTo(_)))
    );
    renders.take()
}

#[test]
fn subscriber_release_precedes_both_placements() {
    assert_eq!(subscriber_renders(2, FollowUp::Release, 1), [0, 0]);
    assert_eq!(
        subscriber_renders(2, FollowUp::ReleaseWithBacklog, 1),
        [0, 0]
    );
}

#[test]
fn subscriber_updates_precede_both_placements() {
    assert_eq!(subscriber_renders(2, FollowUp::CountTo(2), 1), [0, 0, 2, 2]);
}

#[test]
fn subscriber_updates_yield_after_64_effect_rounds() {
    assert_eq!(subscriber_renders(1, FollowUp::CountTo(66), 2), [0, 65, 66]);
    assert_eq!(
        subscriber_renders(2, FollowUp::CountTo(66), 2),
        [0, 0, 65, 65, 66, 66]
    );
}

#[derive(Clone, Copy, PartialEq)]
enum PlacementEvent {
    ReleaseOnMount,
    EmitDuringRender,
    BurstBeforeRender,
    BurstBeforeFrame,
    BurstWithSibling,
}

fn render_event_placements(event: PlacementEvent) -> Vec<u32> {
    struct Child {
        model: Entity<()>,
        subscription: Option<crate::Subscription>,
        count: u32,
        fire: bool,
        event: PlacementEvent,
        sibling: Option<Entity<CountingView>>,
        renders: Rc<RefCell<Vec<u32>>>,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            if self.subscription.is_none() {
                let next = cx.listener(|this, cx| {
                    if this.event == PlacementEvent::ReleaseOnMount {
                        let id = cx.entity();
                        assert!(cx.app_mut().release(id));
                    } else {
                        this.count += 1;
                    }
                });
                let mut remaining = match self.event {
                    PlacementEvent::BurstBeforeRender
                    | PlacementEvent::BurstBeforeFrame
                    | PlacementEvent::BurstWithSibling => 64,
                    _ => 0,
                };
                self.subscription = Some(cx.app_mut().subscribe(
                    self.model,
                    move |model, _: &(), app| {
                        next();
                        if remaining > 0 {
                            remaining -= 1;
                            app.emit(model, ());
                        }
                    },
                ));
            }
            if std::mem::take(&mut self.fire) {
                cx.app_mut().emit(self.model, ());
            }
            self.renders.borrow_mut().push(self.count);
            crate::div()
                .w_full()
                .h(20.0)
                .bg(crate::Color::hex(0x123456 + self.count))
                .on_click(cx.listener(|this, cx| {
                    if matches!(
                        this.event,
                        PlacementEvent::BurstBeforeRender | PlacementEvent::BurstWithSibling
                    ) {
                        cx.app_mut().emit(this.model, ());
                        if let Some(sibling) = this.sibling {
                            cx.app_mut().notify(sibling.id());
                        }
                    } else {
                        this.fire = true;
                    }
                }))
        }
    }

    let renders = Rc::new(RefCell::new(Vec::new()));
    let trigger = Cell::new(None);
    let mut child = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let (id, sibling) = *child.get_or_insert_with(|| {
            let model = app.create(());
            trigger.set(Some(model));
            let sibling = (event == PlacementEvent::BurstWithSibling).then(|| {
                app.new_view(CountingView {
                    renders: Rc::new(Cell::new(0)),
                    notify_during_render: false,
                })
            });
            let id = app.new_view(Child {
                model,
                subscription: None,
                count: 0,
                fire: event == PlacementEvent::ReleaseOnMount,
                event,
                sibling,
                renders: Rc::clone(&renders),
            });
            (id, sibling)
        });
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .child(crate::elements::view(id))
            .child(crate::elements::view(id))
            .children(sibling.map(crate::elements::view))
    })
    .expect("mount both placements");
    if event != PlacementEvent::BurstWithSibling {
        assert_eq!(session.primitives().len(), 2);
    }
    if event == PlacementEvent::ReleaseOnMount {
        assert_eq!(session.app_context().child_view_count(), 0);
    } else {
        if event == PlacementEvent::BurstBeforeFrame {
            session.app_context_mut().emit(trigger.get().unwrap(), ());
        } else {
            let point = crate::Point::new(5.0, 5.0);
            session.pointer_down(point);
            assert!(session.pointer_up(point));
        }
        let before = session.primitive_snapshot().expect("initial colors");
        session.frame().expect("handle the click");
        if event == PlacementEvent::EmitDuringRender {
            assert_eq!(
                session.primitive_snapshot().expect("both still zero"),
                before
            );
        }
        if matches!(
            event,
            PlacementEvent::BurstBeforeFrame | PlacementEvent::BurstWithSibling
        ) {
            assert_eq!(*renders.borrow(), [0, 0, 64, 64]);
        }
        assert!(session.app_context().has_frame_work());
        session.frame().expect("apply emitted event");
        assert_ne!(session.primitive_snapshot().expect("both updated"), before);
    }
    renders.take()
}

#[test]
fn render_events_update_both_placements_in_the_next_frame() {
    assert_eq!(
        render_event_placements(PlacementEvent::EmitDuringRender),
        [0, 0, 0, 0, 1, 1]
    );
}

#[test]
fn render_events_can_release_a_view_after_both_placements_mount() {
    assert_eq!(
        render_event_placements(PlacementEvent::ReleaseOnMount),
        [0, 0]
    );
}

#[test]
fn an_exhausted_effect_batch_waits_for_the_next_frame() {
    assert_eq!(
        render_event_placements(PlacementEvent::BurstBeforeRender),
        [0, 0, 64, 64, 65, 65]
    );
}

#[test]
fn late_listeners_follow_notification_order_before_the_tree_renders() {
    struct Child {
        label: char,
        model: Entity<()>,
        other: Entity<()>,
        subscription: Option<crate::Subscription>,
        calls: Rc<RefCell<Vec<char>>>,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            self.calls
                .borrow_mut()
                .push(self.label.to_ascii_lowercase());
            let _ = cx.app().get(self.model);
            let queued = cx.listener(|this, _| this.calls.borrow_mut().push(this.label));
            self.subscription = Some(cx.app_mut().observe(self.model, move |_, _| queued()));
            crate::div()
                .w_full()
                .h(20.0)
                .on_click(cx.listener(|this, cx| {
                    cx.app_mut().notify(this.other.id());
                    cx.app_mut().notify(this.model.id());
                }))
        }
    }

    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut children = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let (first, second) = *children.get_or_insert_with(|| {
            let a = app.create(());
            let b = app.create(());
            let mut child = |label, model, other| {
                app.new_view(Child {
                    label,
                    model,
                    other,
                    subscription: None,
                    calls: Rc::clone(&calls),
                })
            };
            (child('A', a, b), child('B', b, a))
        });
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .child(crate::elements::view(first))
            .child(crate::elements::view(second))
    })
    .expect("mount siblings");
    let point = crate::Point::new(5.0, 5.0);
    session.pointer_down(point);
    assert!(session.pointer_up(point));
    session.frame().expect("notify B before A");
    assert_eq!(calls.take(), ['a', 'b', 'B', 'A', 'a', 'b']);
}

#[test]
fn a_burst_at_frame_start_does_not_restart_during_child_updates() {
    assert_eq!(
        render_event_placements(PlacementEvent::BurstBeforeFrame),
        [0, 0, 64, 64, 65, 65]
    );
}

#[test]
fn a_second_dirty_child_does_not_restart_a_burst() {
    assert_eq!(
        render_event_placements(PlacementEvent::BurstWithSibling),
        [0, 0, 64, 64, 65, 65]
    );
}

// A's observer queues a listener. It calls B's listener without emitting
// anything, and B can in turn call A's listener directly.
fn direct_chain(limit: u32, release: bool, reads_model: bool) -> (Vec<u32>, usize) {
    type Actions = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

    struct Child {
        model: Entity<()>,
        first: bool,
        reads_model: bool,
        actions: Actions,
        subscription: Option<crate::Subscription>,
        calls: Rc<Cell<u32>>,
        renders: Rc<RefCell<Vec<u32>>>,
        count: u32,
        limit: u32,
        release: bool,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            if self.first || self.reads_model {
                let _ = cx.app().get(self.model);
            }
            if !self.first {
                self.renders.borrow_mut().push(self.count);
            }
            if self.actions.borrow().len() == usize::from(!self.first) {
                let next = cx.listener(|this, cx| {
                    this.calls.set(this.calls.get() + 1);
                    if !this.first && this.release {
                        let id = cx.entity();
                        assert!(cx.app_mut().release(id));
                        return;
                    }
                    this.count += 1;
                    if this.calls.get() < this.limit {
                        this.actions.borrow()[usize::from(this.first)]();
                    }
                });
                self.actions.borrow_mut().push(Box::new(next));
                if self.first {
                    let actions = Rc::clone(&self.actions);
                    self.subscription = Some(
                        cx.app_mut()
                            .observe(self.model, move |_, _| actions.borrow()[0]()),
                    );
                }
            }
            crate::div()
                .w_full()
                .h(20.0)
                .on_click(cx.listener(|this, cx| cx.app_mut().notify(this.model.id())))
        }
    }

    let calls = Rc::new(Cell::new(0));
    let renders = Rc::new(RefCell::new(Vec::new()));
    let mut pair = None;
    let mut session = crate::testing::mount(Size::new(100.0, 100.0), |app| {
        let (a, b) = *pair.get_or_insert_with(|| {
            let model = app.create(());
            let actions = Rc::new(RefCell::new(Vec::new()));
            let mut child = |first| {
                app.new_view(Child {
                    model,
                    first,
                    reads_model,
                    actions: Rc::clone(&actions),
                    subscription: None,
                    count: 0,
                    calls: Rc::clone(&calls),
                    renders: Rc::clone(&renders),
                    limit,
                    release,
                })
            };
            (child(true), child(false))
        });
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .children([a, a, b, b].map(crate::elements::view))
    })
    .expect("mount both copies of A and B");
    let point = crate::Point::new(5.0, 5.0);
    session.pointer_down(point);
    assert!(session.pointer_up(point));
    session.frame().expect("run A and B");
    if !reads_model {
        assert_eq!(calls.get(), 1);
        assert_eq!(*renders.borrow(), [0, 0]);
        assert!(session.app_context().has_frame_work());
        session.frame().expect("update B in its own frame");
    }
    if limit > 64 {
        // A's first listener runs before the bounded follow-up rounds.
        assert_eq!(calls.get(), 65);
        assert!(session.app_context().has_frame_work());
        session.frame().expect("resume the remaining listeners");
    }
    assert_eq!(calls.get(), limit);
    assert!(!session.app_context().has_frame_work());
    if release {
        let stale = crate::Point::new(5.0, 55.0);
        session.pointer_down(stale);
        assert!(session.pointer_up(stale));
        session.frame().expect("ignore B's stale click");
        assert_eq!(calls.get(), limit);
        assert!(!session.app_context().has_frame_work());
    }
    (renders.take(), session.app_context().child_view_count())
}

#[test]
fn one_listener_can_directly_update_both_placements_of_another_view() {
    assert_eq!(direct_chain(2, false, true), (vec![0, 0, 1, 1], 2));
}

#[test]
fn one_listener_can_directly_release_another_view() {
    assert_eq!(direct_chain(2, true, true), (vec![0, 0], 1));
}

#[test]
fn directly_chained_listeners_yield_to_the_next_frame() {
    assert_eq!(
        direct_chain(66, false, true),
        (vec![0, 0, 32, 32, 33, 33], 2)
    );
}

#[test]
fn a_directly_queued_listener_on_a_clean_view_keeps_a_frame_pending() {
    assert_eq!(direct_chain(2, false, false), (vec![0, 0, 1, 1], 2));
    assert_eq!(direct_chain(2, true, false), (vec![0, 0], 1));
}

#[test]
fn a_listener_queued_during_a_full_build_keeps_only_that_window_pending() {
    type Action = Rc<RefCell<Option<Box<dyn Fn()>>>>;
    struct Child(Action, Rc<Cell<u32>>);

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            self.0.replace(Some(Box::new(cx.listener(|this, _| {
                this.1.set(this.1.get() + 1);
            }))));
            crate::div()
        }
    }

    let mut app = crate::testing::headless_app();
    let other = app
        .open_window(WindowOptions::new(), |_| crate::div())
        .unwrap();
    let call = Action::default();
    let runs = Rc::new(Cell::new(0));
    let child = app
        .app_context_mut()
        .new_view(Child(call.clone(), runs.clone()));
    let main = app
        .open_window(WindowOptions::new(), move |_| {
            if let Some(run) = call.take() {
                run();
            }
            crate::div().child(crate::elements::view(child))
        })
        .unwrap();
    app.app_context_mut().request_window_rebuild();
    assert_eq!(app.frame().unwrap(), [main]);
    assert_eq!(runs.get(), 0);
    assert!(app.app_context().has_frame_work());
    assert!(app.app_context_mut().activate_window(other));
    assert!(!app.app_context().has_frame_work());
    assert!(app.app_context().any_window_has_frame_work());
    app.frame().unwrap();
    assert_eq!(runs.get(), 1);
    assert!(!app.app_context().any_window_has_frame_work());
    assert!(app.frame().unwrap().is_empty());
}

#[derive(Clone, Copy, PartialEq)]
enum AfterCall {
    Keep,
    Release,
    Unmount,
}

// A and both placements of B read the same model. During a refresh, either
// A or B's first placement directly queues B's listener without an event.
fn queue_during_render(from_self: bool, after: AfterCall) -> Vec<u32> {
    type Action = Rc<RefCell<Option<Box<dyn Fn()>>>>;
    struct Child {
        model: Entity<()>,
        target: Option<Entity<Self>>,
        action: Action,
        fire: Option<Rc<Cell<bool>>>,
        release: bool,
        renders: Rc<RefCell<Vec<u32>>>,
        value: u32,
    }

    impl View for Child {
        type Element = crate::Div;

        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let _ = cx.app().get(self.model);
            if self.target.is_none() && self.action.borrow().is_none() {
                let next = cx.listener(|this, _| this.value += 1);
                self.action.replace(Some(Box::new(next)));
            }
            if self.fire.as_ref().is_some_and(|fire| fire.replace(false)) {
                self.action.borrow().as_ref().unwrap()();
                if self.release {
                    let target = self.target.unwrap_or_else(|| cx.entity());
                    assert!(cx.app_mut().release(target));
                }
            }
            if self.target.is_none() {
                self.renders.borrow_mut().push(self.value);
            }
            crate::div().h(20.0)
        }
    }

    let fire = Rc::new(Cell::new(false));
    let renders = Rc::new(RefCell::new(Vec::new()));
    let observations = Rc::new(Cell::new(0));
    let seen = observations.clone();
    let pair = Cell::new(None);
    let mut session = crate::testing::mount(Size::new(100.0, 100.0), |app| {
        let (a, b, _) = pair.get().unwrap_or_else(|| {
            let model = app.create(());
            let action = Action::default();
            let mut child = |target: Option<Entity<Child>>| {
                app.new_view(Child {
                    model,
                    target,
                    action: action.clone(),
                    fire: (target.is_none() == from_self).then(|| fire.clone()),
                    release: after == AfterCall::Release,
                    renders: renders.clone(),
                    value: 0,
                })
            };
            let b = child(None);
            let created = (child(Some(b)), b, model);
            pair.set(Some(created));
            created
        });
        let tree = crate::div().flex_col().child(crate::elements::view(a));
        if after == AfterCall::Unmount && fire.get() {
            tree
        } else {
            tree.child(crate::elements::view(b))
                .child(crate::elements::view(b))
        }
    })
    .unwrap();
    let (_, b, model) = pair.get().unwrap();
    let _watch = session
        .app_context_mut()
        .observe(b, move |_, _| seen.set(seen.get() + 1));
    fire.set(true);
    if after == AfterCall::Unmount {
        session.app_context_mut().request_rebuild();
    }
    session.app_context_mut().notify(model.id());
    session.frame().expect("queue B while refreshing");
    let live = after == AfterCall::Keep;
    assert_eq!(observations.get(), 0);
    assert_eq!(
        session.app_context().child_view_count(),
        1 + usize::from(live)
    );
    assert_eq!(session.app_context().has_frame_work(), live, "{renders:?}");
    session
        .frame()
        .expect("deliver B's listener once if still live");
    assert_eq!(observations.get(), u32::from(live));
    assert!(!session.app_context().has_frame_work());
    session.frame().expect("no further callbacks");
    assert_eq!(observations.get(), u32::from(live));
    assert!(!session.app_context().has_frame_work());
    renders.take()
}

#[test]
fn a_render_can_queue_another_views_listener_for_the_next_frame() {
    assert_eq!(
        queue_during_render(false, AfterCall::Keep),
        [0, 0, 0, 0, 1, 1]
    );
}

#[test]
fn a_render_can_queue_its_own_listener_for_the_next_frame() {
    assert_eq!(
        queue_during_render(true, AfterCall::Keep),
        [0, 0, 0, 0, 1, 1]
    );
}

#[test]
fn release_cancels_a_listener_queued_during_render() {
    assert_eq!(queue_during_render(false, AfterCall::Release), [0, 0]);
    assert_eq!(queue_during_render(true, AfterCall::Release), [0, 0, 0]);
}

#[test]
fn removing_the_last_placement_cancels_a_listener_queued_during_render() {
    assert_eq!(queue_during_render(false, AfterCall::Unmount), [0, 0]);
}

#[derive(Clone, Copy, Debug)]
enum BuilderEffect {
    Notify,
    Emit,
    BeforeFrame,
    BeforeRebuild,
    Listener,
}

fn builder_renders(effect: BuilderEffect, end: u32) -> Vec<u32> {
    let renders = Rc::new(RefCell::new(Vec::new()));
    let fire = Cell::new(false);
    let model_id = Cell::new(None);
    let mut pair = None;
    let mut session = crate::testing::mount(Size::new(100.0, 50.0), |app| {
        let (id, model, _watch) = pair.get_or_insert_with(|| {
            let model = app.create(0u32);
            model_id.set(Some(model.id()));
            let watch = match effect {
                BuilderEffect::Emit => app.subscribe(model, |m, _: &(), app| {
                    m.update(app, |value, _| *value += 1).unwrap();
                }),
                _ => observe_burst(app, model, end),
            };
            (
                app.new_view(BurstReader(model, renders.clone())),
                model,
                watch,
            )
        });
        if fire.replace(false) {
            match effect {
                BuilderEffect::Emit => app.emit(*model, ()),
                _ => app.notify(model.id()),
            }
        }
        crate::div()
            .w_full()
            .h_full()
            .flex_col()
            .children([*id, *id].map(crate::elements::view))
    })
    .unwrap();
    let initial = session.primitive_snapshot().unwrap();
    match effect {
        BuilderEffect::BeforeFrame | BuilderEffect::BeforeRebuild => {
            session.app_context_mut().notify(model_id.get().unwrap());
        }
        BuilderEffect::Listener => {
            let point = crate::Point::new(5.0, 5.0);
            session.pointer_down(point);
            assert!(session.pointer_up(point));
        }
        _ => fire.set(true),
    }
    if !matches!(effect, BuilderEffect::BeforeFrame | BuilderEffect::Listener) {
        session.app_context_mut().request_rebuild();
    }
    for start in (0..end).step_by(64) {
        session.frame().unwrap();
        assert_ne!(initial, session.primitive_snapshot().unwrap());
        assert_eq!(session.app_context().has_frame_work(), start + 64 < end);
    }
    session.frame().unwrap();
    assert!(!session.app_context().has_frame_work());
    renders.take()
}

#[test]
fn a_builder_notification_reaches_observers_before_both_readers_render() {
    assert_eq!(builder_renders(BuilderEffect::Notify, 1), [0, 0, 1, 1]);
}

#[test]
fn a_builder_event_can_notify_a_newly_dirty_reader() {
    assert_eq!(builder_renders(BuilderEffect::Emit, 1), [0, 0, 1, 1]);
}

#[test]
fn a_builder_notification_burst_yields_and_finishes_the_reader_update() {
    use BuilderEffect::*;
    for source in [Notify, BeforeFrame, BeforeRebuild, Listener] {
        assert_eq!(
            builder_renders(source, 65),
            [0, 0, 64, 64, 65, 65],
            "{source:?}"
        );
        assert_eq!(
            builder_renders(source, 129),
            [0, 0, 64, 64, 128, 128, 129, 129],
            "{source:?}"
        );
    }
}
