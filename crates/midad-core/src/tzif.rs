//! Time zone rules, read from the IANA database in the TZif format (RFC 8536).
//!
//! A zone is not an offset. It is a list of transitions with the offset that
//! applies after each one, and for dates past the last stored transition a
//! rule in the file's footer says what the future looks like. This module reads
//! that file and answers one question: what is the offset, in minutes east of
//! UTC, at this instant?
//!
//! No data is bundled. The database is read from the host, `TZDIR` when it is
//! set and `/usr/share/zoneinfo` otherwise, so a machine without tzdata gets a
//! refusal naming the zone rather than a guessed offset. `docs/TIME.md` records
//! that decision and the alternatives.
//!
//! The name a program passes is data, not a path: it is validated against the
//! characters a zone name is made of before it is joined to the directory, so
//! `../../etc/passwd` is refused and never opened.

use std::path::PathBuf;

/// Where the database lives when `TZDIR` is not set.
const DEFAULT_TZDIR: &str = "/usr/share/zoneinfo";

/// One offset that applies from a transition until the next one.
#[derive(Clone, Copy, Debug)]
struct LocalType {
    /// Minutes east of UTC.
    utoff: i32,
    isdst: bool,
}

/// A parsed zone file.
#[derive(Debug)]
pub struct Zone {
    /// Transition instants, in seconds since the epoch, ascending.
    transitions: Vec<i64>,
    /// The type that applies from `transitions[i]` on.
    types_at: Vec<u8>,
    /// The offset table.
    types: Vec<LocalType>,
    /// What the file says about dates past the last transition.
    footer: Option<Posix>,
}

impl Zone {
    /// Minutes east of UTC at `ms`, milliseconds since the epoch.
    pub fn offset_minutes(&self, ms: i64) -> i32 {
        let t = ms.div_euclid(1000);
        if let Some(last) = self.transitions.last() {
            if t > *last {
                if let Some(p) = &self.footer {
                    return p.offset_at(t);
                }
            }
        }
        if self.transitions.is_empty() || t < self.transitions[0] {
            // Before the first transition the file means the earliest standard
            // time it knows, which is the first type that is not DST.
            if let Some(ty) = self.types.iter().find(|t| !t.isdst) {
                return ty.utoff;
            }
            return self.types.first().map(|t| t.utoff).unwrap_or(0);
        }
        let i = match self.transitions.binary_search(&t) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let idx = self.types_at.get(i).copied().unwrap_or(0) as usize;
        self.types.get(idx).map(|t| t.utoff).unwrap_or(0)
    }
}

/// Whether `name` is a zone name and not a path.
///
/// The characters are the ones the database itself uses: letters, digits, `_`,
/// `-` and `+` inside components, separated by `/`. No component may be empty
/// or `.`, there is no leading `/`, and `..` cannot appear anywhere, so the
/// name can only ever address a file inside the database directory.
pub fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name.starts_with('/') || name.contains("..") {
        return false;
    }
    name.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '+')
    })
}

/// The file a zone name addresses, when the database on this machine has it.
pub fn zone_path(name: &str) -> Option<PathBuf> {
    if !valid_name(name) {
        return None;
    }
    let dir = std::env::var_os("TZDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_TZDIR));
    let path = dir.join(name);
    if path.is_file() { Some(path) } else { None }
}

/// Load a zone from the host's database. `None` when the name is not a zone
/// name, or when this machine has no database that carries it.
pub fn load(name: &str) -> Option<Zone> {
    let bytes = std::fs::read(zone_path(name)?).ok()?;
    parse(&bytes)
}

fn counts(b: &[u8]) -> Option<[u32; 6]> {
    if b.len() < 24 {
        return None;
    }
    let mut out = [0u32; 6];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u32::from_be_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]);
    }
    Some(out)
}

/// Parse a TZif file. `None` when the bytes are not one.
pub fn parse(bytes: &[u8]) -> Option<Zone> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    let version = bytes[4];
    let [mut isutcnt, mut isstdcnt, mut leapcnt, mut timecnt, mut typecnt, mut charcnt] =
        counts(&bytes[20..44])?;
    let mut off = 44usize;
    let mut wide = false;
    if version >= b'2' {
        // Skip the 32-bit block; the 64-bit one after it is the same shape with
        // eight-byte times, and it is the one that reaches past 2038.
        off += (timecnt as usize) * 4
            + (timecnt as usize)
            + (typecnt as usize) * 6
            + (charcnt as usize)
            + (leapcnt as usize) * 8
            + (isstdcnt as usize)
            + (isutcnt as usize);
        if bytes.len() < off + 44 || &bytes[off..off + 4] != b"TZif" {
            return None;
        }
        [isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt] = counts(&bytes[off + 20..off + 44])?;
        off += 44;
        wide = true;
    }
    let tsize = if wide { 8 } else { 4 };
    let lsize = if wide { 12 } else { 8 };
    let need = (timecnt as usize) * tsize
        + (timecnt as usize)
        + (typecnt as usize) * 6
        + (charcnt as usize)
        + (leapcnt as usize) * lsize
        + (isstdcnt as usize)
        + (isutcnt as usize);
    if bytes.len() < off + need || typecnt == 0 {
        return None;
    }
    let mut transitions = Vec::with_capacity(timecnt as usize);
    for i in 0..timecnt as usize {
        let at = off + i * tsize;
        let v = if wide {
            i64::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3], bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
        } else {
            i32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as i64
        };
        transitions.push(v);
    }
    off += (timecnt as usize) * tsize;
    let types_at = bytes[off..off + timecnt as usize].to_vec();
    off += timecnt as usize;
    let mut types = Vec::with_capacity(typecnt as usize);
    for i in 0..typecnt as usize {
        let at = off + i * 6;
        let utoff = i32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) / 60;
        types.push(LocalType { utoff, isdst: bytes[at + 4] != 0 });
    }
    off += (typecnt as usize) * 6 + (charcnt as usize) + (leapcnt as usize) * lsize + (isstdcnt as usize) + (isutcnt as usize);
    let footer = if wide { footer_text(&bytes[off..]).and_then(Posix::parse) } else { None };
    Some(Zone { transitions, types_at, types, footer })
}

/// The `\n`-delimited rule string a version 2+ file ends with.
fn footer_text(rest: &[u8]) -> Option<&str> {
    if rest.first() != Some(&b'\n') {
        return None;
    }
    let end = rest[1..].iter().position(|b| *b == b'\n')? + 1;
    std::str::from_utf8(&rest[1..end]).ok().filter(|s| !s.is_empty())
}

/// The rule a file's footer carries, for dates past the last transition.
///
/// The grammar is the POSIX `TZ` string: a standard name and how far it is
/// *west* of UTC, then optionally a daylight name, its own offset, and the two
/// rules that start and end it.
#[derive(Debug)]
struct Posix {
    std_off: i32,
    dst: Option<Daylight>,
}

#[derive(Debug)]
struct Daylight {
    off: i32,
    start: Rule,
    end: Rule,
}

#[derive(Debug)]
struct Rule {
    kind: RuleKind,
    /// Seconds after local midnight; may be negative or past 24 hours.
    time: i32,
}

#[derive(Debug)]
enum RuleKind {
    /// `Jn`: day 1 to 365, February 29 never counted.
    JulianNoLeap(i32),
    /// `n`: day 0 to 365, February 29 counted.
    Julian(i32),
    /// `Mm.w.d`: month, week (5 is the last), weekday (0 is Sunday).
    MonthWeekDay(i32, i32, i32),
}

impl Posix {
    fn parse(s: &str) -> Option<Posix> {
        let mut p = Parser { b: s.as_bytes(), i: 0 };
        p.name()?;
        let std_off = -p.offset()?;
        if p.done() {
            return Some(Posix { std_off, dst: None });
        }
        p.name()?;
        let off = if p.peek_digit_or_sign() { -p.offset()? } else { std_off + 60 };
        if p.done() {
            return None;
        }
        p.expect(b',')?;
        let start = p.rule()?;
        p.expect(b',')?;
        let end = p.rule()?;
        Some(Posix { std_off, dst: Some(Daylight { off, start, end }) })
    }

    /// Minutes east of UTC at `t` seconds since the epoch.
    fn offset_at(&self, t: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std_off;
        };
        let year = year_of(t + i64::from(self.std_off) * 60);
        let start = dst.start.instant(year, self.std_off);
        let end = dst.end.instant(year, dst.off);
        let in_dst = if start < end {
            t >= start && t < end
        } else {
            // Southern hemisphere: the season wraps the new year.
            t >= start || t < end
        };
        if in_dst { dst.off } else { self.std_off }
    }
}

impl Rule {
    /// The instant this rule takes effect in `year`, in seconds since the epoch.
    fn instant(&self, year: i32, off_before: i32) -> i64 {
        let day = match self.kind {
            RuleKind::JulianNoLeap(n) => {
                let mut doy = n - 1;
                if is_leap(year) && n >= 60 {
                    doy += 1;
                }
                days_from_civil(year, 1, 1) + i64::from(doy)
            }
            RuleKind::Julian(n) => days_from_civil(year, 1, 1) + i64::from(n),
            RuleKind::MonthWeekDay(m, w, d) => {
                let first = days_from_civil(year, m as u32, 1);
                let first_wd = (first + 4).rem_euclid(7) as i32;
                let mut day = first + i64::from((d - first_wd).rem_euclid(7));
                if w == 5 {
                    // The last one in the month: step a week at a time.
                    while day + 7 < first + days_in_month(year, m) {
                        day += 7;
                    }
                } else {
                    day += i64::from((w - 1) * 7);
                }
                day
            }
        };
        day * 86_400 + i64::from(self.time) - i64::from(off_before) * 60
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn done(&self) -> bool {
        self.i >= self.b.len()
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn expect(&mut self, c: u8) -> Option<()> {
        if self.peek()? == c {
            self.i += 1;
            Some(())
        } else {
            None
        }
    }
    fn peek_digit_or_sign(&self) -> bool {
        matches!(self.peek(), Some(b'0'..=b'9' | b'+' | b'-'))
    }
    /// A zone name: three or more letters, or anything inside angle brackets.
    fn name(&mut self) -> Option<()> {
        if self.peek()? == b'<' {
            self.i += 1;
            while self.peek()? != b'>' {
                self.i += 1;
            }
            self.i += 1;
            return Some(());
        }
        let start = self.i;
        while matches!(self.peek(), Some(b'a'..=b'z' | b'A'..=b'Z')) {
            self.i += 1;
        }
        if self.i - start < 3 { None } else { Some(()) }
    }
    /// `[+-]hh[:mm[:ss]]`, in minutes east of UTC.
    fn offset(&mut self) -> Option<i32> {
        let sign = match self.peek()? {
            b'-' => {
                self.i += 1;
                -1
            }
            b'+' => {
                self.i += 1;
                1
            }
            _ => 1,
        };
        let hh = self.number()?;
        let mut mm = 0;
        let mut ss = 0;
        if self.peek() == Some(b':') {
            self.i += 1;
            mm = self.number()?;
            if self.peek() == Some(b':') {
                self.i += 1;
                ss = self.number()?;
            }
        }
        Some(sign * (hh * 60 + mm + ss / 60))
    }
    fn number(&mut self) -> Option<i32> {
        let start = self.i;
        let mut n: i32 = 0;
        while let Some(c @ b'0'..=b'9') = self.peek() {
            n = n.checked_mul(10)?.checked_add(i32::from(c - b'0'))?;
            self.i += 1;
        }
        if self.i == start { None } else { Some(n) }
    }
    fn rule(&mut self) -> Option<Rule> {
        let kind = match self.peek()? {
            b'J' => {
                self.i += 1;
                RuleKind::JulianNoLeap(self.number()?)
            }
            b'M' => {
                self.i += 1;
                let m = self.number()?;
                self.expect(b'.')?;
                let w = self.number()?;
                self.expect(b'.')?;
                let d = self.number()?;
                if !(1..=12).contains(&m) || !(1..=5).contains(&w) || !(0..=6).contains(&d) {
                    return None;
                }
                RuleKind::MonthWeekDay(m, w, d)
            }
            _ => RuleKind::Julian(self.number()?),
        };
        let mut time = 7200;
        if self.peek() == Some(b'/') {
            self.i += 1;
            time = self.offset()? * 60;
        }
        Some(Rule { kind, time })
    }
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: i32) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        _ => 28,
    }
}

/// The year a local time falls in.
fn year_of(local_seconds: i64) -> i32 {
    crate::runtime::civil_from_days(local_seconds.div_euclid(86_400)).0 as i32
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    crate::runtime::days_from_civil(i64::from(y), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Zone {
        let path = format!("{}/tests/fixtures/tzif/{name}", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        parse(&bytes).unwrap_or_else(|| panic!("{path} did not parse"))
    }

    /// A UTC instant, so the test reads as the date it is about.
    fn at(y: i64, m: u32, d: u32, hh: i64) -> i64 {
        (crate::runtime::days_from_civil(y, m, d) * 86_400 + hh * 3600) * 1000
    }

    #[test]
    fn a_zone_that_moved_back_to_summer_time() {
        // Egypt dropped summer time in 2011 and brought it back in 2023, so a
        // table written once would be wrong for either the years before or the
        // years after. Cairo is +02:00 in winter and +03:00 in summer.
        let cairo = fixture("Africa/Cairo");
        assert_eq!(cairo.offset_minutes(at(2026, 1, 15, 12)), 120);
        assert_eq!(cairo.offset_minutes(at(2026, 3, 1, 12)), 120);
        assert_eq!(cairo.offset_minutes(at(2026, 7, 1, 12)), 180);
        assert_eq!(cairo.offset_minutes(at(2026, 11, 15, 12)), 120);
        // Past the last stored transition the footer decides, and it has to
        // keep deciding the same way.
        assert_eq!(cairo.offset_minutes(at(2060, 7, 1, 12)), 180);
        assert_eq!(cairo.offset_minutes(at(2060, 1, 15, 12)), 120);
    }

    #[test]
    fn the_half_hour_zone() {
        // Lord Howe Island is +10:30 and moves to +11:00 for summer, a half
        // hour of daylight saving, which is the case that breaks code that
        // assumes whole hours.
        let lhi = fixture("Australia/Lord_Howe");
        assert_eq!(lhi.offset_minutes(at(2026, 1, 15, 12)), 660);
        assert_eq!(lhi.offset_minutes(at(2026, 7, 1, 12)), 630);
        assert_eq!(lhi.offset_minutes(at(2060, 1, 15, 12)), 660);
        assert_eq!(lhi.offset_minutes(at(2060, 7, 1, 12)), 630);
    }

    #[test]
    fn the_ordinary_northern_zones() {
        let london = fixture("Europe/London");
        assert_eq!(london.offset_minutes(at(2026, 1, 15, 12)), 0);
        assert_eq!(london.offset_minutes(at(2026, 7, 1, 12)), 60);
        assert_eq!(london.offset_minutes(at(2060, 7, 1, 12)), 60);
        let ny = fixture("America/New_York");
        assert_eq!(ny.offset_minutes(at(2026, 1, 15, 12)), -300);
        assert_eq!(ny.offset_minutes(at(2026, 7, 1, 12)), -240);
        assert_eq!(ny.offset_minutes(at(2060, 1, 15, 12)), -300);
    }

    #[test]
    fn a_zone_with_no_daylight_saving_and_a_half_hour_offset() {
        let kolkata = fixture("Asia/Kolkata");
        assert_eq!(kolkata.offset_minutes(at(2026, 1, 15, 12)), 330);
        assert_eq!(kolkata.offset_minutes(at(2026, 7, 1, 12)), 330);
        assert_eq!(kolkata.offset_minutes(at(2060, 7, 1, 12)), 330);
    }

    #[test]
    fn the_moment_of_a_transition_belongs_to_the_offset_after_it() {
        // Cairo starts summer time at 00:00 on the last Friday of April, local
        // standard time. The instant of the change is +03:00, not +02:00.
        let cairo = fixture("Africa/Cairo");
        let before = at(2026, 4, 23, 21) + 59 * 60 * 1000;
        let after = at(2026, 4, 23, 22);
        assert_eq!(cairo.offset_minutes(before), 120);
        assert_eq!(cairo.offset_minutes(after), 180);
    }

    #[test]
    fn a_name_is_not_a_path() {
        for bad in [
            "../../etc/passwd",
            "/etc/passwd",
            "Africa/../../etc/passwd",
            "Africa//Cairo",
            "Africa/./Cairo",
            "",
            "Africa/Cairo\0",
        ] {
            assert!(!valid_name(bad), "{bad:?} is not a zone name");
            assert!(zone_path(bad).is_none(), "{bad:?} must not resolve to a file");
        }
        for good in ["Africa/Cairo", "UTC", "America/Argentina/Buenos_Aires", "Etc/GMT+5", "America/Port-au_Prince"] {
            assert!(valid_name(good), "{good:?} is a zone name");
        }
    }

    #[test]
    fn the_host_database_answers_when_it_is_there() {
        // A machine without tzdata is not a failure: the zone is refused by
        // name, which is the documented behaviour. Where it is installed, the
        // same file the fixtures came from must parse and agree.
        let Some(zone) = load("Africa/Cairo") else {
            return;
        };
        assert_eq!(zone.offset_minutes(at(2026, 7, 1, 12)), 180);
        assert_eq!(zone.offset_minutes(at(2026, 1, 15, 12)), 120);
        assert!(load("../../etc/passwd").is_none(), "a path is not a zone");
        assert!(load("Nowhere/Nothing").is_none(), "an unknown zone is refused");
    }
}
