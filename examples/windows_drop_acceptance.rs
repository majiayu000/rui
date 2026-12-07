use rui::prelude::*;

fn main() {
    env_logger::init();

    App::new().run_with_options(
        WindowOptions::new()
            .title("RUI Windows native file drop")
            .size(520.0, 220.0),
        |_| {
            div()
                .w(520.0)
                .h(220.0)
                .flex_row()
                .gap(20.0)
                .child(
                    div()
                        .w(150.0)
                        .h(180.0)
                        .bg(Color::hex(0x254a65))
                        .child(text("Left receiver").color(Color::WHITE))
                        .on_drop_files(|paths| eprintln!("FILE_DROP left {}", paths.len())),
                )
                .child(
                    div()
                        .w(150.0)
                        .h(180.0)
                        .bg(Color::hex(0x315642))
                        .child(text("Right receiver").color(Color::WHITE))
                        .on_drop_files(|paths| {
                            eprintln!("FILE_DROP right {}", paths.len());
                            for path in paths {
                                eprintln!("FILE_DROP_PATH {}", path.display());
                            }
                        }),
                )
        },
    );
}
