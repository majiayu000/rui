//! `stream_full` and `stream_rows`: the conversation of `examples/streaming_reply.rs`,
//! 32 settled Markdown replies above one that grows by a chunk per frame, read at
//! a fixed offset. `stream_full` builds every reply again each frame; `stream_rows` keeps
//! each in an entity and notifies only the growing one.
//!
//! `COMPARE_SAMPLES=54` ends the run at the example's 64th chunk (10 warm up). Both
//! cases then print a hash of the last frame's text and pixels, which must agree.

use super::{Harness, SCALE_FACTOR, measure};
use rui::core::entity::Entity;
use rui::elements::{AnyElement, SelectionScope, scroll_view};
use rui::renderer::Primitive;
use rui::{AppContext, Size, Theme, div, markdown};
use std::hash::{DefaultHasher, Hash, Hasher};

const VIEWPORT: Size = Size::new(656.0, 480.0);
const SETTLED: usize = 32;
/// Shows the end of the last settled reply with the growing one below it.
const OFFSET: f32 = 3_800.0;
const TITLE: &str = "# Active reply\n\n";
const CHUNK: &str = "Each chunk comes from a **background thread** through an `AppHandle`. \
    Markdown keeps emphasis, links, and selectable text as the reply grows. ";
const SETTLED_REPLY: &str = "This is a settled reply with **bold**, *emphasis*, and `inline code`.\n\n\
    - A [link](https://github.com/majiayu000/rui)\n- A second point\n";

fn push_chunk(reply: &mut String, turn: usize) {
    reply.push_str(CHUNK);
    if (turn + 1).is_multiple_of(4) {
        reply.push_str("\n\n");
    }
}

fn row(reply: &str) -> SelectionScope {
    markdown(reply)
        .theme(Theme::dark())
        .on_link(|_| {})
        .selectable()
}

fn conversation(rows: impl IntoIterator<Item = impl Into<AnyElement>>) -> rui::Div {
    let scroller = scroll_view()
        .id("stream")
        .offset(0.0, OFFSET)
        .w(VIEWPORT.width)
        .h(VIEWPORT.height)
        .child(
            div()
                .w_full()
                .p(12.0)
                // So the offset is in range before the reply has grown.
                .pb(VIEWPORT.height)
                .flex_col()
                .gap(20.0)
                .children(rows),
        );
    div()
        .w_full()
        .h_full()
        .bg(Theme::dark().colors.surface)
        .child(scroller)
}

pub(super) fn run(case: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut harness = Harness::new()?;
    let mut replies: Vec<String> = (1..=SETTLED)
        .map(|index| format!("## History {index:02}\n\n{SETTLED_REPLY}"))
        .collect();
    replies.push(TITLE.to_owned());
    if case == "stream_full" {
        measure(case, &mut harness, |harness, turn| {
            push_chunk(&mut replies[SETTLED], turn);
            harness.frame(
                conversation(replies.iter().map(|reply| row(reply))),
                VIEWPORT,
            )
        })?;
    } else {
        let mut context = AppContext::new();
        let rows: Vec<Entity<String>> = replies
            .into_iter()
            .map(|reply| context.create(reply))
            .collect();
        let active = rows[SETTLED];
        let mut build =
            move |cx: &mut AppContext| conversation(cx.rows(&rows, |reply: &String, _| row(reply)));
        let mut root = div();
        measure(case, &mut harness, |harness, turn| {
            if let Some(mut reply) = context.get_mut(active) {
                push_chunk(&mut reply, turn);
            }
            context.notify(active.id());
            harness.app_frame(&mut context, &mut root, &mut build, VIEWPORT)
        })?;
    }
    harness.save_png_if_asked(case, VIEWPORT)?;
    let mut text = DefaultHasher::new();
    for primitive in harness.scene.primitives() {
        if let Primitive::Text {
            content, bounds, ..
        } = primitive
        {
            content.hash(&mut text);
            [bounds.x().to_bits(), bounds.y().to_bits()].hash(&mut text);
        }
    }
    let mut pixels = DefaultHasher::new();
    harness
        .renderer
        .capture_frame_pixels_at_scale(&harness.scene, VIEWPORT, SCALE_FACTOR)?
        .hash(&mut pixels);
    println!(
        "rui {case} last_frame_text={:016x} last_frame_pixels={:016x}",
        text.finish(),
        pixels.finish()
    );
    Ok(())
}
