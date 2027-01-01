//! A bare WebView2 window for the NFR-PRF-02 harness (task #480; NFR-PRF-02, NFR-PRF-08,
//! ADR-0019). `bench/editor-latency/tests/webview2.ts` starts it, drives the page over the
//! DevTools protocol and ends it by closing its standard input.
//!
//! It is not Serat: no Tauri, no IPC, no content security policy, no product code. It shows
//! what Serat's editor bundle does in the WebView2 runtime, set up by the same version of
//! wry with wry's default arguments.

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Read as _;

    use tao::dpi::{LogicalPosition, LogicalSize};
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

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
    let _webview = WebViewBuilder::new()
        .with_url("about:blank")
        .with_focused(true)
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    })
}

#[cfg(not(windows))]
fn main() {
    eprintln!("webview2-host: WebView2 exists on Windows only");
    std::process::exit(2);
}
