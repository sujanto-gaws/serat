//! The empty page (task #219, architecture §3.4, TC-248): a window of the same kind as
//! Serat's with no code of ours in it, so that the web view's own share of a start can be
//! told from Serat's (NFR-PRF-01, RISK-016).
//!
//! Built only with `--features empty-page`. It opens a Tauri window of Serat's default
//! size, loads one page from a scheme of its own, writes one line to
//! `SERAT_STARTUP_TRACE` and exits. The page reports through a request on that scheme, so
//! there is no IPC command and no permission to configure.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::{WebviewUrl, WebviewWindowBuilder};

const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><title>empty</title><p>empty</p>
<script>requestAnimationFrame(function () {
  var f1 = performance.now();
  requestAnimationFrame(function () {
    var f2 = performance.now();
    fetch("report?o=" + performance.timeOrigin + "&a=" + f1 + "&b=" + f2);
  });
});</script>"#;

/// The program gives up after this long, so a page that never reports cannot hang a run.
const DEADLINE: Duration = Duration::from_secs(30);

static CREATED_MS: OnceLock<f64> = OnceLock::new();

fn unix_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn query_value(query: &str, key: &str) -> Option<f64> {
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))?
        .parse()
        .ok()
}

fn report(query: &str, t0_ms: f64, out: &std::path::Path) -> Option<()> {
    let received = unix_ms() - t0_ms;
    let origin = query_value(query, "o")?;
    let since = |v: f64| origin + v - t0_ms;
    let line = format!(
        "{{\"profile\":\"{}\",\"t0_to_window_created_ms\":{},\"t0_to_navigation_ms\":{},\
         \"t0_to_frame_1_ms\":{},\"t0_to_frame_2_ms\":{},\"t0_to_received_ms\":{received},\
         \"webview_version\":\"{}\"}}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        // The page can run before `build` returns (Windows waits for the web process).
        CREATED_MS.get().copied().unwrap_or_else(|| since(0.0)),
        since(0.0),
        since(query_value(query, "a")?),
        since(query_value(query, "b")?),
        tauri::webview_version().unwrap_or_default(),
    );
    std::fs::write(out, line).ok()
}

fn main() {
    let (Some(t0), Some(out)) = (
        std::env::var("SERAT_STARTUP_T0_UNIX_NANOS")
            .ok()
            .and_then(|v| v.parse::<f64>().ok()),
        std::env::var_os("SERAT_STARTUP_TRACE"),
    ) else {
        eprintln!("prf01-empty-page: run by prf01-cold-start-terms --split, not by hand");
        std::process::exit(2);
    };
    let t0_ms = t0 / 1.0e6;
    let out = std::path::PathBuf::from(out);

    std::thread::spawn(|| {
        std::thread::sleep(DEADLINE);
        eprintln!("prf01-empty-page: the page did not report in {DEADLINE:?}");
        std::process::exit(1);
    });

    let mut context = tauri::test::mock_context(tauri::test::noop_assets());
    context.config_mut().identifier = "app.serat.bench.emptypage".to_owned();
    let built = tauri::Builder::default()
        .register_uri_scheme_protocol("empty", move |_ctx, request| {
            let reply = |body: &[u8]| {
                tauri::http::Response::builder()
                    .header("Content-Type", "text/html")
                    .body(body.to_vec())
                    .unwrap_or_default()
            };
            if request.uri().path() == "/report" {
                let ok = report(request.uri().query().unwrap_or(""), t0_ms, &out);
                std::process::exit(i32::from(ok.is_none()));
            }
            reply(PAGE.as_bytes())
        })
        .setup(move |app| {
            let url = if cfg!(windows) {
                "http://empty.localhost/index.html"
            } else {
                "empty://localhost/index.html"
            };
            WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::CustomProtocol(url.parse().map_err(Box::new)?),
            )
            .title("Serat empty page")
            // Serat's default window (crates/serat-app/src/settings.rs).
            .inner_size(1280.0, 820.0)
            .build()?;
            let _ = CREATED_MS.set(unix_ms() - t0_ms);
            Ok(())
        })
        .run(context);
    if let Err(e) = built {
        eprintln!("prf01-empty-page: {e}");
        std::process::exit(1);
    }
}
