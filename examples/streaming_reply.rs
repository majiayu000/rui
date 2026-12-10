//! A long Markdown reply streaming into a scrollable conversation.
//!
//! Each reply is an entity-backed row. Appending a chunk notifies only the
//! active reply, so the settled history keeps its elements and selection state.
//! Scroll to the end of the conversation to watch the active reply grow.

use rui::core::entity::Entity;
use rui::elements::{AnyElement, SelectionScope};
use rui::prelude::*;
use std::rc::Rc;
use std::time::Duration;

const HISTORY_COUNT: usize = 32;
const CHUNKS: usize = 64;
const TITLE: &str = "# Active reply\n\n";
const REPLY: &str = "Each chunk comes from a **background thread** through an `AppHandle`. \
    Markdown keeps emphasis, links, and selectable text as the reply grows. ";
const PAST_REPLY: &str = "This is a settled reply with **bold**, *emphasis*, and `inline code`.\n\n\
    - A [link](https://github.com/majiayu000/rui)\n- A second point\n";

#[derive(Default)]
struct Reply {
    text: String,
    streaming: bool,
}

struct StreamingReply {
    replies: Vec<Entity<Reply>>,
    on_link: Rc<dyn Fn(&str)>,
}

impl View for StreamingReply {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
        if self.replies.is_empty() {
            self.replies = conversation_replies(cx.app_mut());
        }
        let active = self.replies[HISTORY_COUNT];
        let on_link = Rc::clone(&self.on_link);
        let rows = cx.rows(&self.replies, move |reply, _| {
            render_reply(reply, Rc::clone(&on_link))
        });
        conversation(
            button("Stream reply")
                .primary()
                .on_click(cx.listener(move |_, cx| start_stream(cx.app_mut(), active))),
            reply_scroll_view(rows),
        )
    }
}

fn conversation_replies(cx: &mut AppContext) -> Vec<Entity<Reply>> {
    let mut replies: Vec<_> = (1..=HISTORY_COUNT)
        .map(|index| {
            cx.create(Reply {
                text: format!("## History {index:02}\n\n{PAST_REPLY}"),
                streaming: false,
            })
        })
        .collect();
    // Keep the growing row after the history so its height cannot move
    // settled replies above it.
    replies.push(cx.create(Reply {
        text: TITLE.to_owned(),
        streaming: false,
    }));
    replies
}

fn render_reply(reply: &Reply, on_link: Rc<dyn Fn(&str)>) -> SelectionScope {
    markdown(reply.text.as_str())
        .theme(Theme::dark())
        .on_link(move |url| on_link(url))
        .selectable()
}

fn conversation(button: Button, scroller: ScrollView) -> Div {
    div()
        .w_full()
        .h_full()
        .bg(Theme::dark().colors.surface)
        .p(16.0)
        .flex_col()
        .gap(12.0)
        .child(button)
        .child(scroller)
}

fn reply_scroll_view(rows: impl IntoIterator<Item = impl Into<AnyElement>>) -> ScrollView {
    scroll_view()
        .id("streaming-conversation")
        .accessibility_label("Conversation")
        .w(600.0)
        .h(400.0)
        .child(div().w_full().p(12.0).flex_col().gap(20.0).children(rows))
}

fn append_chunk(cx: &mut AppContext, active: Entity<Reply>, index: usize) {
    if let Some(mut reply) = cx.get_mut(active) {
        reply.text.push_str(REPLY);
        if (index + 1).is_multiple_of(4) {
            reply.text.push_str("\n\n");
        }
        if index + 1 == CHUNKS {
            reply.text.push_str("Reply complete.");
            reply.streaming = false;
        }
    }
    cx.notify(active.id());
}

fn start_stream(cx: &mut AppContext, active: Entity<Reply>) {
    {
        let Some(mut reply) = cx.get_mut(active) else {
            return;
        };
        if reply.streaming {
            return;
        }
        reply.streaming = true;
        reply.text.clear();
        reply.text.push_str(TITLE);
    }
    cx.notify(active.id());
    let handle = cx.app_handle();
    std::thread::spawn(move || {
        for index in 0..CHUNKS {
            std::thread::sleep(Duration::from_millis(30));
            if handle
                .update(move |cx| append_chunk(cx, active, index))
                .is_err()
            {
                return;
            }
        }
    });
}

fn main() {
    App::new().run_view_with_options(
        WindowOptions::new()
            .title("RUI streaming reply")
            .size(656.0, 480.0),
        StreamingReply {
            replies: Vec::new(),
            on_link: Rc::new(|url| println!("link clicked: {url}")),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rui::core::event::{Cursor, KeyCode, KeyEvent, Modifiers, ScrollEvent};
    use rui::core::text_editing::ClipboardItem;
    use rui::renderer::Primitive;
    use rui::testing::mount;
    use std::cell::{Cell, RefCell};

    fn text_y(primitives: &[Primitive], needle: &str) -> Option<f32> {
        primitives.iter().find_map(|primitive| match primitive {
            Primitive::Text {
                content, bounds, ..
            } if content.contains(needle) => Some(bounds.y()),
            _ => None,
        })
    }

    fn wheel(delta_y: f32) -> ScrollEvent {
        ScrollEvent {
            position: Point::new(100.0, 200.0),
            delta_x: 0.0,
            delta_y,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn history_selection_scroll_and_final_text_survive_the_stream() {
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let active = Cell::new(None);
        let view = Cell::new(None);
        let mut session = mount(Size::new(656.0, 480.0), |cx| {
            let view = view.get().unwrap_or_else(|| {
                let replies = conversation_replies(cx);
                active.set(Some(replies[HISTORY_COUNT]));
                let clicked = Rc::clone(&clicked);
                let entity = cx.new_view(StreamingReply {
                    replies,
                    on_link: Rc::new(move |url| clicked.borrow_mut().push(url.to_owned())),
                });
                view.set(Some(entity));
                entity
            });
            div().w_full().h_full().child(rui::elements::view(view))
        })
        .expect("mount");
        let handle = active.get().expect("active reply entity");
        let updates = session.app_context().app_handle();
        // Same requested wheel offset as the foreground probe in #415. Fonts
        // can differ by backend, so identify the visible heading from the frame.
        assert!(session.dispatch_scroll_event(&wheel(3860.0)));
        let (heading, initial_y) = (1..=HISTORY_COUNT)
            .find_map(|index| {
                let heading = format!("History {index:02}");
                let y = text_y(session.primitives(), &heading)?;
                (y > 60.0 && y < 300.0).then_some((heading, y))
            })
            .expect("settled heading in the viewport");
        let from = Point::new(29.0, initial_y + 5.0);
        let to = Point::new(260.0, initial_y + 5.0);
        let select_heading = |session: &mut rui::testing::HeadlessSession<_, _>| {
            session.pointer_down(from);
            session.pointer_move(to);
            session.pointer_up(to);
        };
        select_heading(&mut session);

        let copy = |session: &mut rui::testing::HeadlessSession<_, _>| {
            session
                .app_context()
                .write_to_clipboard(ClipboardItem::new_string(""))
                .expect("clipboard");
            session.dispatch_key_event(&KeyEvent::new(KeyCode::C, Modifiers::meta()));
            session
                .app_context()
                .read_from_clipboard()
                .expect("clipboard")
                .expect("selected text")
                .text()
                .to_owned()
        };
        assert_eq!(copy(&mut session), heading);

        for index in 0..CHUNKS {
            updates
                .update(move |cx| append_chunk(cx, handle, index))
                .expect("queue chunk");
            session.frame().expect("streamed frame");
            assert_eq!(
                text_y(session.primitives(), &heading),
                Some(initial_y),
                "history moved after chunk {index}"
            );
            if index + 1 == CHUNKS / 2 {
                assert_eq!(copy(&mut session), heading);
                let link = session
                    .primitives()
                    .iter()
                    .find_map(|primitive| match primitive {
                        Primitive::Text {
                            content, bounds, ..
                        } if content.as_ref() == "link"
                            && bounds.y() > initial_y
                            && bounds.y() < 400.0 =>
                        {
                            Some(Point::new(
                                bounds.x() + 4.0,
                                bounds.y() + bounds.height() / 2.0,
                            ))
                        }
                        _ => None,
                    })
                    .expect("visible link in settled history");
                session.pointer_move(link);
                assert_eq!(session.cursor(), Cursor::Pointer);
                session.pointer_down(link);
                assert!(session.pointer_up(link));
                assert_eq!(*clicked.borrow(), ["https://github.com/majiayu000/rui"]);
                select_heading(&mut session);
            }
        }
        assert_eq!(copy(&mut session), heading);

        let mut expected = TITLE.to_owned();
        for index in 0..CHUNKS {
            expected.push_str(REPLY);
            if (index + 1).is_multiple_of(4) {
                expected.push_str("\n\n");
            }
        }
        expected.push_str("Reply complete.");
        let reply = session.app_context().get(handle).expect("reply");
        assert_eq!(reply.text, expected);
        assert!(!reply.streaming);
        drop(reply);

        assert!(session.dispatch_scroll_event(&wheel(20_000.0)));
        assert!(text_y(session.primitives(), "Reply complete.").is_some());
    }
}
