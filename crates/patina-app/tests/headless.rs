//! `patina --headless` with injected input. Kittest never calls
//! `raw_input_hook`, so key and click commands used to wait for ever.
//! Its own test binary: `run_headless` makes its own GPU device.

use std::sync::mpsc;
use std::time::Duration;

use patina_app::{StartOptions, parse_script, run_headless};

#[test]
fn headless_key_and_click_finish() {
    let script =
        parse_script("demo\nwait\nkey R\nclick 300 300\nkey Escape\nkey M\nquit\n").unwrap();
    let options = StartOptions {
        headless: true,
        script,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(run_headless(options, [800.0, 600.0]));
    });
    let r = rx
        .recv_timeout(Duration::from_secs(120))
        .expect("headless run hung on injected input");
    r.unwrap();
}
