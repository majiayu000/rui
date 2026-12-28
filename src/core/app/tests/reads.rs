use super::*;

#[test]
fn nested_renders_collect_only_their_own_reads() {
    let mut app = AppContext::new();
    let a = app.create(0);
    let b = app.create(1);
    let c = app.create(2);
    let (_, outer) = app.recording_reads(|cx| {
        let _ = cx.get(a);
        let (_, middle) = cx.recording_reads(|cx| {
            let _ = cx.get(b);
            let (_, inner) = cx.recording_reads(|cx| {
                let _ = cx.get_mut(c);
                let _ = cx.get(c);
            });
            assert_eq!(inner.collect::<Vec<_>>(), [c.id(), c.id()]);
            let _ = cx.get(b);
        });
        assert_eq!(middle.collect::<Vec<_>>(), [b.id(), b.id()]);
        let _ = cx.get(a);
    });
    assert_eq!(outer.collect::<Vec<_>>(), [a.id(), a.id()]);
    let _ = app.get_mut(c);
    assert!(app.reads.borrow().is_empty());
}

#[test]
fn child_dependencies_switch_after_render_and_disappear_on_release() {
    struct Reader {
        first: Entity<usize>,
        second: Entity<usize>,
        turn: usize,
    }

    impl View for Reader {
        type Element = crate::Div;
        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            let me = cx.entity();
            if self.turn > 0 {
                let old = if self.turn == 1 {
                    self.first
                } else {
                    self.second
                };
                assert!(cx.app().views_reading(old.id()).contains(&me.id()));
            }
            let next = if self.turn == 0 {
                self.first
            } else {
                self.second
            };
            let _ = cx.app().get(next);
            if self.turn == 2 {
                assert!(cx.app_mut().release(me));
            }
            self.turn += 1;
            crate::div()
        }
    }

    let mut app = AppContext::new();
    let first = app.create(1usize);
    let second = app.create(2usize);
    let marker = app.create(3usize);
    let view = app.new_view(Reader {
        first,
        second,
        turn: 0,
    });
    for turn in 0..3 {
        let (_, reads) = app.recording_reads(|cx| {
            let _ = cx.get(marker);
            assert!(cx.render_child_view(view.id()).is_some());
            let _ = cx.get_mut(marker);
        });
        assert_eq!(reads.collect::<Vec<_>>(), [marker.id(), marker.id()]);
        assert_eq!(
            app.views_reading(first.id()).contains(&view.id()),
            turn == 0
        );
        assert_eq!(
            app.views_reading(second.id()).contains(&view.id()),
            turn == 1
        );
    }
    assert!(app.render_child_view(view.id()).is_none());
    assert!(!app.view_reads.contains_key(&view.id()));
}
