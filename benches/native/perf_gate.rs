#[cfg(all(target_os = "macos", feature = "metal"))]
#[path = "../perf_gate.rs"]
mod native;

#[cfg(all(target_os = "macos", feature = "metal"))]
use native::main;

#[cfg(not(all(target_os = "macos", feature = "metal")))]
fn main() -> std::process::ExitCode {
    eprintln!("perf_gate requires macOS with the `metal` feature");
    std::process::ExitCode::FAILURE
}
