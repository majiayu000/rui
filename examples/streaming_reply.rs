//! A long Markdown reply streaming into a scrollable conversation.
//!
//! Each reply is an entity-backed row. Appending a chunk notifies only the
//! active reply, so the settled history keeps its elements and selection state.

use rui::core::entity::Entity;
use rui::elements::{AnyElement, SelectionScope};
use rui::prelude::*;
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

#[derive(Default)]
struct StreamingReply {
    replies: Vec<Entity<Reply>>,
}

impl View for StreamingReply {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
        if self.replies.is_empty() {
            self.replies = conversation_replies(cx.app_mut());
        }
        let active = self.replies[0];
        let rows = cx.rows(&self.replies, |reply, _| render_reply(reply));
        conversation(
            button("Stream reply")
                .primary()
                .on_click(cx.listener(move |_, cx| start_stream(cx.app_mut(), active))),
            reply_scroll_view(rows),
        )
    }
}

fn conversation_replies(cx: &mut AppContext) -> Vec<Entity<Reply>> {
    (0..=HISTORY_COUNT)
        .map(|index| {
            cx.create(Reply {
                text: if index == 0 {
                    TITLE.to_owned()
                } else {
                    format!("## History {index:02}\n\n{PAST_REPLY}")
                },
                streaming: false,
            })
        })
        .collect()
}

fn render_reply(reply: &Reply) -> SelectionScope {
    markdown(reply.text.as_str())
        .theme(Theme::dark())
        .on_link(|url| println!("link clicked: {url}"))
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
        StreamingReply::default(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rui::core::event::{KeyCode, KeyEvent, Modifiers, ScrollEvent};
    use rui::core::text_editing::ClipboardItem;
    use rui::renderer::Primitive;
    use rui::testing::mount;
    use std::cell::Cell;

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
        let active = Cell::new(None);
        let view = Cell::new(None);
        let mut session = mount(Size::new(656.0, 480.0), |cx| {
            let view = view.get().unwrap_or_else(|| {
                let replies = conversation_replies(cx);
                active.set(Some(replies[0]));
                let entity = cx.new_view(StreamingReply { replies });
                view.set(Some(entity));
                entity
            });
            div().w_full().h_full().child(rui::elements::view(view))
        })
        .expect("mount");
        let handle = active.get().expect("active reply entity");
        let initial_y = text_y(session.primitives(), "Active reply").expect("title");
        let from = Point::new(29.0, initial_y + 5.0);
        let to = Point::new(260.0, initial_y + 5.0);
        session.pointer_down(from);
        session.pointer_move(to);
        session.pointer_up(to);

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
        assert_eq!(copy(&mut session), "Active reply");

        for index in 0..CHUNKS {
            append_chunk(session.app_context_mut(), handle, index);
            session.frame().expect("streamed frame");
            if index == 16 {
                assert!(session.dispatch_scroll_event(&wheel(50.0)));
                let scrolled = text_y(session.primitives(), "Active reply");
                assert!(scrolled.is_none_or(|y| y < initial_y));
                assert!(session.dispatch_scroll_event(&wheel(-50.0)));
            }
        }
        assert_eq!(copy(&mut session), "Active reply");
        assert_eq!(
            text_y(session.primitives(), "Active reply"),
            Some(initial_y)
        );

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
        assert!(text_y(session.primitives(), "History 32").is_some());
    }
}
