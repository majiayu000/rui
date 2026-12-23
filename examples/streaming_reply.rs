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
    use rui::testing::{HeadlessSession, mount};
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

    const WINDOW: Size = Size::new(656.0, 480.0);

    type Clicked = Rc<RefCell<Vec<String>>>;

    /// The conversation in a headless window, its active reply, and the links opened.
    fn mounted() -> (
        HeadlessSession<impl FnMut(&mut AppContext) -> Div, Div>,
        Entity<Reply>,
        Clicked,
    ) {
        let clicked = Clicked::default();
        let sink = Rc::clone(&clicked);
        let active = Rc::new(Cell::new(None));
        let created = Rc::clone(&active);
        let view = Cell::new(None);
        let session = mount(WINDOW, move |cx| {
            let view = view.get().unwrap_or_else(|| {
                let replies = conversation_replies(cx);
                created.set(Some(replies[HISTORY_COUNT]));
                let sink = Rc::clone(&sink);
                let entity = cx.new_view(StreamingReply {
                    replies,
                    on_link: Rc::new(move |url| sink.borrow_mut().push(url.to_owned())),
                });
                view.set(Some(entity));
                entity
            });
            div().w_full().h_full().child(rui::elements::view(view))
        })
        .expect("mount");
        let active = active.get().expect("active reply entity");
        (session, active, clicked)
    }

    #[test]
    fn history_selection_scroll_and_final_text_survive_the_stream() {
        let (mut session, handle, clicked) = mounted();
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
        let select_heading = |session: &mut HeadlessSession<_, _>| {
            session.pointer_down(from);
            session.pointer_move(to);
            session.pointer_up(to);
        };
        select_heading(&mut session);

        let copy = |session: &mut HeadlessSession<_, _>| {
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

    /// A click takes longer than the 30 ms between chunks, so its press and
    /// release straddle frames in which the reply it lands on has grown.
    #[test]
    fn links_open_when_chunks_arrive_between_press_and_release() {
        let (mut session, handle, clicked) = mounted();
        let updates = session.app_context().app_handle();
        let push = |session: &mut HeadlessSession<_, _>, text: &'static str| {
            updates
                .update(move |cx| {
                    cx.get_mut(handle).expect("reply").text.push_str(text);
                    cx.notify(handle.id());
                })
                .expect("queue chunk");
            session.frame().expect("streamed frame");
        };
        push(
            &mut session,
            "Read [the guide](https://example.com/guide) and",
        );
        assert!(session.dispatch_scroll_event(&wheel(20_000.0)));
        let guide = |primitives: &[Primitive]| {
            primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text {
                    content, bounds, ..
                } if content.contains("guide") => Some(Point::new(
                    bounds.x() + 20.0,
                    bounds.y() + bounds.height() / 2.0,
                )),
                _ => None,
            })
        };
        let link = guide(session.primitives()).expect("visible link in the active reply");

        session.pointer_down(link);
        // The link's paragraph grows, then a block is added below it.
        for chunk in [
            " keep **reading** ",
            "the reply.\n\n",
            "- next\n",
            "- point\n",
        ] {
            push(&mut session, chunk);
        }
        assert_eq!(guide(session.primitives()), Some(link), "the link moved");
        session.pointer_up(link);
        assert_eq!(*clicked.borrow(), ["https://example.com/guide"]);
    }

    /// Rows kept through 64 updates draw what a conversation built with the
    /// finished reply does, seen from the end of the history and from the end.
    #[cfg(all(target_os = "macos", feature = "metal"))]
    #[test]
    fn the_streamed_conversation_ends_with_the_pixels_of_a_fresh_one() {
        use rui::renderer::RendererError;
        use rui::renderer::metal::MetalRenderer;

        let mut renderer = match MetalRenderer::new() {
            Ok(renderer) => renderer,
            Err(RendererError::BackendUnavailable(_)) => return,
            Err(err) => panic!("metal renderer: {err}"),
        };
        let (mut streamed, active, _) = mounted();
        let updates = streamed.app_context().app_handle();
        for index in 0..CHUNKS {
            updates
                .update(move |cx| append_chunk(cx, active, index))
                .expect("queue chunk");
            streamed.frame().expect("streamed frame");
        }
        let (mut fresh, active, _) = mounted();
        for index in 0..CHUNKS {
            append_chunk(fresh.app_context_mut(), active, index);
        }
        fresh.frame().expect("finished frame");

        let mut captures = Vec::new();
        for scroll in [3860.0, 20_000.0] {
            let [streamed, fresh] = [&mut streamed, &mut fresh].map(|session| {
                assert!(session.dispatch_scroll_event(&wheel(scroll)));
                session.frame().expect("scrolled frame");
                renderer
                    .capture_frame_pixels_at_scale(session.scene(), WINDOW, 2.0)
                    .expect("capture")
            });
            assert!(streamed == fresh, "pixels differ after scrolling {scroll}");
            captures.push(streamed);
        }
        assert!(captures[0] != captures[1], "both scrolls show the same");
    }
}
