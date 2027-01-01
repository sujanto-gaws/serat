//! A bare WebView2 window for the NFR-PRF-02 harness (task #480; NFR-PRF-02, NFR-PRF-08,
//! ADR-0019). `bench/editor-latency/tests/webview2.ts` starts it, drives the page over the
//! DevTools protocol and ends it by closing its standard input.
//!
//! `SERAT_WEBVIEW2_PORT` makes the program itself add `--remote-debugging-port` to wry's
//! default arguments, and `SERAT_WEBVIEW2_DATA` names its data folder. Both go through
//! wry, so neither depends on the WebView2 loader honouring its environment variables.
//!
//! It is not Serat: no Tauri, no IPC, no content security policy, no product code. It shows
//! what Serat's editor bundle does in the WebView2 runtime, set up by the same version of
//! wry with wry's default arguments.

/// The wry whose defaults `WRY_DEFAULT` was copied from; a test holds it to Cargo.lock.
#[cfg(test)]
const WRY_COPIED_FROM: &str = "0.55.1";

/// wry's default browser arguments (`create_environment`, with autoplay, which its
/// attributes have on). Giving any argument replaces all of them, so all are given again.
#[cfg(any(windows, test))]
const WRY_DEFAULT: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --autoplay-policy=no-user-gesture-required";

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Read as _;

    use tao::dpi::{LogicalPosition, LogicalSize};
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::window::WindowBuilder;
    use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows as _};

    // The harness closes the pipe when it is done, or dies and takes the pipe with it.
    std::thread::spawn(|| {
        let mut sink = [0_u8; 64];
        while matches!(std::io::stdin().read(&mut sink), Ok(n) if n > 0) {}
        std::process::exit(0);
    });

    let event_loop = EventLoop::new();
    // The Chromium runs use a 1280x720 viewport. On top of every window: a covered window
    // is throttled by WebView2, and throttled frames are not a measurement.
    let window = WindowBuilder::new()
        .with_title("serat bench: WebView2 host")
        .with_inner_size(LogicalSize::new(1280.0, 720.0))
        .with_position(LogicalPosition::new(0.0, 0.0))
        .with_always_on_top(true)
        .build(&event_loop)?;
    let mut context = WebContext::new(std::env::var_os("SERAT_WEBVIEW2_DATA").map(Into::into));
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        // The harness waits for this title: a document before it is still being replaced.
        .with_html("<!doctype html><title>serat-bench-host</title>")
        .with_focused(true);
    let port = std::env::var("SERAT_WEBVIEW2_PORT").ok();
    if let Some(port) = &port {
        builder = builder.with_additional_browser_args(format!(
            "{WRY_DEFAULT} --remote-debugging-port={}",
            port.parse::<u16>()?
        ));
    }
    let _webview = builder.build(&window)?;
    eprintln!(
        "webview2-host: window and WebView2 {} up; port from {}",
        wry::webview_version().unwrap_or_else(|e| e.to_string()),
        if port.is_some() {
            "the program"
        } else {
            "outside, if at all"
        },
    );

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // The first trials gave a window of another size than asked for; ask again
            // once the loop runs, and say what Windows made of it.
            Event::NewEvents(StartCause::Init) => {
                window.set_maximized(false);
                window.set_inner_size(LogicalSize::new(1280.0, 720.0));
                window.set_outer_position(LogicalPosition::new(0.0, 0.0));
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => eprintln!(
                "webview2-host: window inside {}x{} pixels at scale {}",
                size.width,
                size.height,
                window.scale_factor()
            ),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    })
}

#[cfg(not(windows))]
fn main() {
    eprintln!("webview2-host: WebView2 exists on Windows only");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NFR-PRF-02, task #480: part A runs with Serat's browser arguments only as long as
    /// these are wry's. A new wry fails here until its `create_environment` is read again.
    #[test]
    fn the_copied_arguments_are_from_the_wry_in_the_lock_file() {
        let lock = include_str!("../../../Cargo.lock");
        let wry = format!("name = \"wry\"\nversion = \"{WRY_COPIED_FROM}\"\n");
        let lock = lock.replace("\r\n", "\n");
        assert_eq!(lock.matches("name = \"wry\"\n").count(), 1);
        assert!(
            lock.contains(&wry),
            "wry is no longer {WRY_COPIED_FROM}: compare WRY_DEFAULT with its create_environment"
        );
        assert!(WRY_DEFAULT.contains("--autoplay-policy=no-user-gesture-required"));
        assert!(!WRY_DEFAULT.contains("  "));
    }
}
