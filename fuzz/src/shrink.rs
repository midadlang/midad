//! Shrinking a crashing input to the smallest one that still crashes.
//!
//! Two passes, both greedy: drop whole lines while the crash survives, then cut
//! the file down character by character. Every trial is a real run of the
//! case in a child process, so the answer is the smallest input that still
//! reproduces, not the smallest input a heuristic thinks should.

use std::time::{Duration, Instant};

/// A budgeted trial: `true` when `candidate` still crashes.
pub struct Trial<'a> {
    run: &'a mut dyn FnMut(&str) -> bool,
    used: usize,
    max: usize,
    start: Instant,
    max_seconds: u64,
}

impl<'a> Trial<'a> {
    pub fn new(run: &'a mut dyn FnMut(&str) -> bool, max: usize, max_seconds: u64) -> Trial<'a> {
        Trial {
            run,
            used: 0,
            max,
            start: Instant::now(),
            max_seconds,
        }
    }

    fn spent(&self) -> bool {
        self.used >= self.max || self.start.elapsed() >= Duration::from_secs(self.max_seconds)
    }

    fn test(&mut self, candidate: &str) -> bool {
        if self.spent() {
            return false;
        }
        self.used += 1;
        (self.run)(candidate)
    }

    pub fn used(&self) -> usize {
        self.used
    }
}

/// The smallest source this budget can find that still crashes.
pub fn shrink(original: &str, trial: &mut Trial<'_>) -> String {
    let mut best = original.to_string();
    // 1. lines, in windows that halve
    let mut lines: Vec<String> = best.split_inclusive('\n').map(str::to_string).collect();
    if lines.len() > 1 {
        let mut width = (lines.len() / 2).max(1);
        while width >= 1 {
            let mut i = 0;
            while i < lines.len() {
                let end = (i + width).min(lines.len());
                let mut candidate: Vec<String> = Vec::with_capacity(lines.len());
                candidate.extend_from_slice(&lines[..i]);
                candidate.extend_from_slice(&lines[end..]);
                let text: String = candidate.concat();
                if trial.test(&text) {
                    lines = candidate;
                } else {
                    i += width;
                }
            }
            if width == 1 {
                break;
            }
            width /= 2;
        }
        best = lines.concat();
    }
    // 2. the smallest prefix that still crashes
    let mut lo = 0usize;
    let mut hi = best.chars().count();
    let mut cut = None;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let candidate = take_chars(&best, mid);
        if trial.test(&candidate) {
            cut = Some(mid);
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    if let Some(n) = cut {
        best = take_chars(&best, n);
    }
    // 3. character windows, from wide to narrow
    for width in [32usize, 8, 2, 1] {
        let mut i = 0;
        while i < best.chars().count() {
            let candidate = remove_chars(&best, i, width);
            if trial.test(&candidate) {
                best = candidate;
            } else {
                i += width;
            }
        }
    }
    best
}

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Remove `width` characters at character offset `at`.
fn remove_chars(s: &str, at: usize, width: usize) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        if i < at || i >= at + width {
            out.push(c);
        }
    }
    out
}
