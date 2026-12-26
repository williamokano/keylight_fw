//! A tiny dependency-free progress bar for long loops (e.g. the ATSD dump).
//! Draws to stderr only when it is a terminal; otherwise stays quiet so piped
//! output and CI logs are clean.

use std::io::{IsTerminal, Write};
use std::time::Instant;

pub struct Bar {
    total: u64,
    start: Instant,
    last_draw: Instant,
    tty: bool,
    width: usize,
    label: String,
}

impl Bar {
    pub fn new(total: u64, label: &str) -> Bar {
        let now = Instant::now();
        Bar {
            total,
            start: now,
            last_draw: now - std::time::Duration::from_secs(1),
            tty: std::io::stderr().is_terminal(),
            width: 32,
            label: label.to_string(),
        }
    }

    /// Call with the number of items completed so far. Throttled to ~10 fps.
    pub fn update(&mut self, done: u64) {
        if !self.tty {
            return;
        }
        let now = Instant::now();
        if done < self.total && now.duration_since(self.last_draw).as_millis() < 100 {
            return;
        }
        self.last_draw = now;
        self.render(done, now);
    }

    pub fn finish(&mut self) {
        if !self.tty {
            return;
        }
        self.render(self.total, Instant::now());
        eprintln!();
    }

    fn render(&self, done: u64, now: Instant) {
        let frac = if self.total == 0 {
            1.0
        } else {
            (done as f64 / self.total as f64).clamp(0.0, 1.0)
        };
        let filled = (frac * self.width as f64).round() as usize;
        let bar: String = "█".repeat(filled) + &"░".repeat(self.width - filled);
        let elapsed = now.duration_since(self.start).as_secs_f64();
        let rate = if elapsed > 0.0 {
            done as f64 / elapsed
        } else {
            0.0
        };
        let eta = if rate > 0.0 {
            ((self.total - done) as f64 / rate) as u64
        } else {
            0
        };
        eprint!(
            "\r{} [{}] {:>3.0}%  {}/{}  {:.0}/s  ETA {}s   ",
            self.label,
            bar,
            frac * 100.0,
            done,
            self.total,
            rate,
            eta
        );
        std::io::stderr().flush().ok();
    }
}
