#[cfg(all(target_os = "macos", feature = "metal"))]
#[path = "../renderer_frame.rs"]
mod native;

#[cfg(all(target_os = "macos", feature = "metal"))]
use native::main;

#[cfg(not(all(target_os = "macos", feature = "metal")))]
fn main() -> std::process::ExitCode {
    eprintln!("renderer_frame requires macOS with the `metal` feature");
    std::process::ExitCode::FAILURE
}
