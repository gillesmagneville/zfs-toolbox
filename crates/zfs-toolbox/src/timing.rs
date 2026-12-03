// SPDX-License-Identifier: GPL-3.0-only
//! A timing log, to find what makes the window slow on a given machine.
//!
//! Off by default. Started with `ZFS_TOOLBOX_TIMING=1`, the application
//! writes to its standard error:
//! - how long each marked step took (reading the server, building each
//!   page, building and showing an actions menu...);
//! - every time the window's thread stops answering for more than
//!   0.3 s, for how long, and which marked step was running then
//!   (“nothing marked” points at GTK itself: layout, drawing,
//!   accessibility).
//!
//! The messages are for diagnosis and stay in English.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;

/// Above this, the window counts as blocked.
const STALL: Duration = Duration::from_millis(300);

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("ZFS_TOOLBOX_TIMING").is_ok_and(|v| !v.is_empty() && v != "0")
    })
}

fn origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

fn since_start() -> Duration {
    origin().elapsed()
}

/// Writes a line of the log, when it is on.
pub fn log(message: &str) {
    if enabled() {
        eprintln!(
            "[zfs-toolbox timing {:>9.3} s] {message}",
            since_start().as_secs_f64()
        );
    }
}

static MAIN_THREAD: OnceLock<ThreadId> = OnceLock::new();

/// The marked steps running in the window's thread, innermost last.
static RUNNING: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn on_main_thread() -> bool {
    MAIN_THREAD
        .get()
        .is_some_and(|id| *id == std::thread::current().id())
}

/// A marked step: its duration is logged when it ends (when dropped).
#[must_use]
pub struct Span {
    label: Option<String>,
    start: Instant,
    main: bool,
}

pub fn span(label: impl Into<String>) -> Span {
    if !enabled() {
        return Span {
            label: None,
            start: Instant::now(),
            main: false,
        };
    }
    let label = label.into();
    let main = on_main_thread();
    if main {
        if let Ok(mut running) = RUNNING.lock() {
            running.push(label.clone());
        }
    }
    Span {
        label: Some(label),
        start: Instant::now(),
        main,
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(label) = &self.label else { return };
        if self.main {
            if let Ok(mut running) = RUNNING.lock() {
                running.pop();
            }
        }
        let thread = if self.main { "" } else { " [background]" };
        log(&format!(
            "{label}: {:.1} ms{thread}",
            self.start.elapsed().as_secs_f64() * 1000.0
        ));
    }
}

/// Watches the window's thread, when the log is on: a timer of the
/// window's main loop beats every 50 ms, and another thread reports when
/// the beats stop.
pub fn start_watchdog() {
    if !enabled() {
        return;
    }
    if MAIN_THREAD.set(std::thread::current().id()).is_err() {
        return;
    }
    log("timing log on; watching the window's thread");
    static BEAT: AtomicU64 = AtomicU64::new(0);
    let now_ms = || since_start().as_millis() as u64;
    BEAT.store(now_ms(), Ordering::Relaxed);
    glib::timeout_add_local(Duration::from_millis(50), move || {
        BEAT.store(now_ms(), Ordering::Relaxed);
        glib::ControlFlow::Continue
    });
    std::thread::spawn(move || {
        let stall = STALL.as_millis() as u64;
        // Start of the current stall, and when to report it next.
        let mut blocked: Option<(u64, u64)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let beat = BEAT.load(Ordering::Relaxed);
            let lag = now_ms().saturating_sub(beat);
            let doing = || {
                RUNNING
                    .lock()
                    .ok()
                    .and_then(|r| (!r.is_empty()).then(|| r.join(" > ")))
                    .unwrap_or_else(|| {
                        "nothing marked (GTK layout, drawing or accessibility, or an unmarked call)"
                            .to_owned()
                    })
            };
            match blocked {
                None if lag > stall => {
                    log(&format!(
                        "window blocked (no answer for {lag} ms) during: {}",
                        doing()
                    ));
                    blocked = Some((beat, 1000));
                }
                Some((since, next)) if lag > stall => {
                    if lag >= next {
                        log(&format!(
                            "window still blocked after {:.1} s, during: {}",
                            lag as f64 / 1000.0,
                            doing()
                        ));
                        blocked = Some((since, next * 2));
                    }
                }
                Some((since, _)) => {
                    log(&format!(
                        "window answering again after {:.2} s blocked",
                        beat.saturating_sub(since) as f64 / 1000.0
                    ));
                    blocked = None;
                }
                None => {}
            }
        }
    });
}

/// Follows a popover from the click to the frames that follow: mapped
/// (GTK asked the display server for it), then the next frames painted
/// (the frame clock is shared with the window). A menu mapped and painted
/// quickly but not seen on screen points outside the application.
pub fn watch_popover(popover: &gtk::Popover, label: String, clicked: Rc<Cell<Instant>>) {
    fn ms(clicked: &Cell<Instant>) -> f64 {
        clicked.get().elapsed().as_secs_f64() * 1000.0
    }
    let label = Rc::new(label);
    {
        let label = Rc::clone(&label);
        let clicked = Rc::clone(&clicked);
        popover.connect_map(move |popover| {
            let renderer = popover
                .renderer()
                .map_or_else(|| "none".to_owned(), |r| r.type_().name().to_owned());
            let (width, height) = (popover.width(), popover.height());
            log(&format!(
                "{label}: mapped {:.1} ms after the click ({width}×{height}, renderer {renderer})",
                ms(&clicked)
            ));
            let Some(clock) = popover.surface().map(|s| s.frame_clock()) else {
                log(&format!("{label}: no frame clock"));
                return;
            };
            // The first frames only.
            let frames = Cell::new(0u32);
            let label = Rc::clone(&label);
            let clicked = Rc::clone(&clicked);
            let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
            let id = {
                let handler = Rc::clone(&handler);
                let popover = popover.downgrade();
                clock.connect_after_paint(move |clock| {
                    let n = frames.get() + 1;
                    frames.set(n);
                    let size = popover
                        .upgrade()
                        .map(|p| format!("{}×{}", p.width(), p.height()))
                        .unwrap_or_default();
                    log(&format!(
                        "{label}: frame {n} painted {:.1} ms after the click ({size})",
                        ms(&clicked)
                    ));
                    if n >= 3 {
                        if let Some(id) = handler.take() {
                            clock.disconnect(id);
                        }
                    }
                })
            };
            handler.set(Some(id));
        });
    }
    popover.connect_unmap(move |_| {
        log(&format!(
            "{label}: closed {:.1} ms after the click",
            ms(&clicked)
        ));
    });
}

/// The display and rendering setup, at start-up.
pub fn log_setup(native: &gtk::Native) {
    if !enabled() {
        return;
    }
    let display = native.display();
    let renderer = native
        .renderer()
        .map_or_else(|| "none".to_owned(), |r| r.type_().name().to_owned());
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| "-".to_owned());
    log(&format!(
        "GTK {}.{}.{}, display {}, renderer {renderer}; XDG_SESSION_TYPE={} GDK_BACKEND={} GSK_RENDERER={} NO_AT_BRIDGE={}",
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version(),
        display.type_().name(),
        env("XDG_SESSION_TYPE"),
        env("GDK_BACKEND"),
        env("GSK_RENDERER"),
        env("NO_AT_BRIDGE"),
    ));
}
