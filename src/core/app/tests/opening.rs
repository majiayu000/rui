//! Notifications still in flight when several windows build their first trees.

use super::*;

fn open_readers(late: bool, windows: usize, end: u32) -> Vec<Vec<u32>> {
    let mut app = crate::testing::headless_app();
    let model = app.app_context_mut().create(0u32);
    let _watch = observe_burst(app.app_context_mut(), model, end);
    let open = |app: &mut AppContext, mut fire| {
        let renders = Rc::new(RefCell::new(Vec::new()));
        let id = app.new_view(BurstReader(model, renders.clone()));
        app.open_window(WindowOptions::new(), move |app| {
            if std::mem::take(&mut fire) {
                app.notify(model.id());
            }
            crate::div().child(crate::elements::view(id))
        });
        renders
    };
    let first = open(app.app_context_mut(), !late);
    if late {
        app.frame().unwrap();
        app.app_context_mut().notify(model.id());
        app.frame().unwrap();
        assert_eq!(*first.borrow(), [0, 64]);
    }
    let mut logs = vec![first];
    logs.extend((1..windows).map(|_| open(app.app_context_mut(), false)));
    app.frame().unwrap();
    assert!(!app.app_context().any_window_has_frame_work());
    assert!(app.frame().unwrap().is_empty());
    logs.into_iter().map(|log| log.take()).collect()
}

#[test]
fn first_trees_keep_notifications_deferred_by_an_earlier_window() {
    assert_eq!(open_readers(false, 2, 65), [vec![64, 65], vec![64, 65]]);
}

#[test]
fn all_three_windows_reach_the_final_value_without_extra_frames() {
    assert_eq!(open_readers(false, 3, 65), vec![vec![64, 65]; 3]);
}

#[test]
fn a_window_opened_after_the_notification_can_still_see_its_result() {
    assert_eq!(open_readers(true, 2, 65), [vec![0, 64, 65], vec![64, 65]]);
}

#[test]
fn a_first_tree_does_not_repeat_notifications_already_settled() {
    assert_eq!(
        open_readers(false, 3, 64),
        [vec![64, 64], vec![64], vec![64]]
    );
}

#[test]
fn new_windows_ignore_deferred_notifications_for_other_roots_and_released_entities() {
    for is_root in [true, false] {
        let mut app = crate::testing::headless_app();
        let first = app
            .open_window(WindowOptions::new(), |_| crate::div())
            .unwrap();
        let model = app.app_context_mut().create(0u32);
        if is_root {
            app.app_context_mut()
                .attach_root_view(first, model.id(), ViewNotifier::new());
        }
        let _watch = observe_burst(app.app_context_mut(), model, 65);
        app.app_context_mut().notify(model.id());
        app.frame().unwrap();
        assert_eq!(*app.app_context().get(model).unwrap(), 64);
        if !is_root {
            assert!(app.app_context_mut().release(model));
        }
        let builds = Rc::new(Cell::new(0));
        let seen = builds.clone();
        app.open_window(WindowOptions::new(), move |_| {
            seen.set(seen.get() + 1);
            crate::div()
        })
        .unwrap();
        assert_eq!(builds.get(), 1);
        assert!(app.frame().unwrap().is_empty());
    }
}
