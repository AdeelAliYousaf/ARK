#[cfg(windows)]
mod calling;
mod desktop;
#[cfg(windows)]
mod screen;
#[cfg(windows)]
mod stt;
#[cfg(windows)]
mod tts;
#[cfg(windows)]
mod voice;

pub fn run() {
    let _ = tracing_subscriber::fmt().with_target(false).try_init();
    desktop::run();
}
