//! The library's filter: a BPM range and a set of keys, applied to whichever
//! list is on show, together with the search and the sort. A filter only
//! picks which rows show. It never reorders a list or changes what's in it,
//! so a crate's own order is the same with a filter on or off.

use crate::keys;
use crate::library::SortRow;
use std::fmt;

/// One place on the Camelot wheel: its number (1 to 12) and its letter
/// (A minor, B major).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Camelot {
    pub num: u8,
    pub minor: bool,
}

impl Camelot {
    pub fn new(num: u8, minor: bool) -> Self {
        debug_assert!((1..=12).contains(&num));
        Self { num, minor }
    }

    /// Where a key (see [`crate::keys`]) sits on the wheel.
    pub fn of_key(key: i8) -> Option<Self> {
        if !(0..24).contains(&key) {
            return None;
        }
        let rank = keys::camelot_rank(key);
        Some(Self::new(rank / 2 + 1, rank.is_multiple_of(2)))
    }

    pub fn letter(self) -> char {
        if self.minor {
            'A'
        } else {
            'B'
        }
    }

    /// `steps` places round the wheel (negative: the other way), same letter.
    pub fn turn(self, steps: i32) -> Self {
        let num = (self.num as i32 - 1 + steps).rem_euclid(12) + 1;
        Self::new(num as u8, self.minor)
    }

    /// The same number, the other letter: the relative major or minor.
    pub fn relative(self) -> Self {
        Self::new(self.num, !self.minor)
    }

    fn bit(self) -> u32 {
        1 << ((self.num as u32 - 1) * 2 + u32::from(!self.minor))
    }
}

impl fmt::Display for Camelot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.num, self.letter())
    }
}

/// A set of places on the Camelot wheel, 1A to 12B.
///
/// Written as it's typed in the filter: `8A`, `4-7B` (4B, 5B, 6B, 7B), `10`
/// or `10-12` (both letters), `Am` or `F#` (a key's name), separated by
/// spaces or commas. A range goes up the wheel from its first number to its
/// second, past 12 back round to 1, so `11-2A` is 11A 12A 1A 2A.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeySet(u32);

impl KeySet {
    pub const NONE: KeySet = KeySet(0);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    pub fn has(self, c: Camelot) -> bool {
        self.0 & c.bit() != 0
    }

    /// Whether a track in `key` (see [`crate::keys`]) is in the set.
    pub fn has_key(self, key: i8) -> bool {
        Camelot::of_key(key).is_some_and(|c| self.has(c))
    }

    pub fn with(self, c: Camelot) -> Self {
        Self(self.0 | c.bit())
    }

    pub fn toggle(&mut self, c: Camelot) {
        self.0 ^= c.bit();
    }

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Every number from `from` up the wheel to `to` (past 12 back round to
    /// 1), in the letter `minor` says, or in both when it's `None`.
    pub fn span(from: u8, to: u8, minor: Option<bool>) -> Self {
        let mut set = Self::NONE;
        let steps = (to as i32 - from as i32).rem_euclid(12);
        for s in 0..=steps {
            let num = Camelot::new(from, true).turn(s).num;
            for m in [true, false] {
                if minor.is_none_or(|x| x == m) {
                    set = set.with(Camelot::new(num, m));
                }
            }
        }
        set
    }

    /// Every key between two clicked ones, the shorter way round the wheel
    /// (up the wheel when they're opposite). In their letter, or in both
    /// letters when the two have different ones.
    pub fn between(a: Camelot, b: Camelot) -> Self {
        let up = (b.num as i32 - a.num as i32).rem_euclid(12);
        let (from, to) = if up <= 6 {
            (a.num, b.num)
        } else {
            (b.num, a.num)
        };
        let minor = (a.minor == b.minor).then_some(a.minor);
        Self::span(from, to, minor)
    }

    /// The keys that mix in key with `key`, as the Camelot wheel has it: the
    /// same place, one step either way round, and the relative major or
    /// minor. Empty if the key isn't known.
    pub fn compatible(key: i8) -> Self {
        match Camelot::of_key(key) {
            Some(c) => Self::NONE
                .with(c)
                .with(c.turn(1))
                .with(c.turn(-1))
                .with(c.relative()),
            None => Self::NONE,
        }
    }

    /// The numbers whose `A`, `B` or both are in the set, as `[bool; 12]`.
    fn row(self, pick: impl Fn(bool, bool) -> bool) -> [bool; 12] {
        let mut row = [false; 12];
        for (i, slot) in row.iter_mut().enumerate() {
            let num = i as u8 + 1;
            *slot = pick(
                self.has(Camelot::new(num, true)),
                self.has(Camelot::new(num, false)),
            );
        }
        row
    }
}

/// Runs of numbers next to each other on the wheel: (first number, length),
/// in order of their first number.
fn runs(row: &[bool; 12]) -> Vec<(u8, u8)> {
    if row.iter().all(|&b| b) {
        return vec![(1, 12)];
    }
    let mut out = Vec::new();
    for i in 0..12 {
        if row[i] && !row[(i + 11) % 12] {
            let len = (0..12).take_while(|s| row[(i + s) % 12]).count();
            out.push((i as u8 + 1, len as u8));
        }
    }
    out
}

impl fmt::Display for KeySet {
    /// The short way to type it back in, in order round the wheel: each
    /// letter's runs of numbers (`7-9A`, `8B`), and a run that's in both
    /// letters without one (`4-7`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let a = runs(&self.row(|a, _| a));
        let b = runs(&self.row(|_, b| b));
        let text = |(start, len): (u8, u8), letter: &str| {
            let end = Camelot::new(start, true).turn(len as i32 - 1).num;
            match (len, letter) {
                // One number in both letters reads better spelled out.
                (1, "") => format!("{start}A {start}B"),
                (1, l) => format!("{start}{l}"),
                (_, l) => format!("{start}-{end}{l}"),
            }
        };
        let mut parts: Vec<(u8, u8, String)> = Vec::new();
        for &r in &a {
            parts.push(match b.contains(&r) {
                true => (r.0, 0, text(r, "")),
                false => (r.0, 1, text(r, "A")),
            });
        }
        for &r in b.iter().filter(|r| !a.contains(r)) {
            parts.push((r.0, 2, text(r, "B")));
        }
        parts.sort();
        let texts: Vec<&str> = parts.iter().map(|(_, _, t)| t.as_str()).collect();
        f.write_str(&texts.join(" "))
    }
}

/// A Camelot number with or without its letter: `8`, `8A`, `12b`.
fn num_letter(s: &str) -> Option<(u8, Option<bool>)> {
    let s = s.trim().to_ascii_uppercase();
    let (digits, minor) = match s.strip_suffix('A') {
        Some(d) => (d, Some(true)),
        None => match s.strip_suffix('B') {
            Some(d) => (d, Some(false)),
            None => (s.as_str(), None),
        },
    };
    let num: u8 = digits.parse().ok()?;
    (1..=12).contains(&num).then_some((num, minor))
}

/// A key's name, strictly: a letter A to G, then perhaps ♯ or ♭ (`#`, `b`),
/// then perhaps `m`, `min`, `minor`, `maj` or `major`.
fn key_name(t: &str) -> Option<i8> {
    let mut chars = t.chars();
    if !chars.next()?.is_ascii_alphabetic() {
        return None;
    }
    let rest = chars.as_str();
    let rest = rest.strip_prefix(['#', '♯', 'b', '♭']).unwrap_or(rest);
    let suffix = rest.to_lowercase();
    let ok = matches!(
        suffix.as_str(),
        "" | "m" | "min" | "minor" | "maj" | "major"
    );
    if !ok || !matches!(t.chars().next(), Some('A'..='G' | 'a'..='g')) {
        return None;
    }
    keys::parse(t)
}

fn token(t: &str) -> Result<KeySet, String> {
    let bad = || format!("\"{t}\" isn't a key: type 8A, 4-7B, 10-12 or Am");
    if let Some((a, b)) = t.split_once('-') {
        let (from, l1) = num_letter(a).ok_or_else(bad)?;
        let (to, l2) = num_letter(b).ok_or_else(bad)?;
        let minor = match (l1, l2) {
            (Some(x), Some(y)) if x != y => {
                return Err(format!(
                    "\"{t}\": a range is in one letter, or in both without one ({from}-{to}A, {from}-{to}B or {from}-{to})"
                ))
            }
            (x, y) => x.or(y),
        };
        return Ok(KeySet::span(from, to, minor));
    }
    if let Some((num, minor)) = num_letter(t) {
        return Ok(KeySet::span(num, num, minor));
    }
    key_name(t)
        .and_then(Camelot::of_key)
        .map(|c| KeySet::NONE.with(c))
        .ok_or_else(bad)
}

impl std::str::FromStr for KeySet {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        // "4 - 7A", "4–7A" and "4-7A" are one range.
        let s = s.replace(['–', '—'], "-");
        let parts: Vec<&str> = s.split('-').collect();
        let last = parts.len() - 1;
        let joined = (parts.iter().enumerate())
            .map(|(i, p)| match i {
                0 => p.trim_end(),
                i if i == last => p.trim_start(),
                _ => p.trim(),
            })
            .collect::<Vec<_>>()
            .join("-");
        let mut set = KeySet::NONE;
        let tokens = joined.split(|c: char| c == ',' || c == ';' || c.is_whitespace());
        for t in tokens.filter(|t| !t.is_empty()) {
            set = set.union(token(t)?);
        }
        Ok(set)
    }
}

/// A BPM as typed in the filter's boxes: empty is no limit. Takes a comma
/// for the decimal point too.
pub fn parse_bpm(s: &str) -> Result<Option<f64>, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.replace(',', ".").parse::<f64>() {
        Ok(b) if b.is_finite() && (1.0..=999.0).contains(&b) => Ok(Some(b)),
        _ => Err(format!("\"{t}\" isn't a BPM")),
    }
}

/// A BPM for show: whole numbers without a decimal.
pub fn bpm_text(b: f64) -> String {
    if (b - b.round()).abs() < 0.05 {
        format!("{:.0}", b.round())
    } else {
        format!("{b:.1}")
    }
}

/// What the library's list is filtered by. Off when it has no BPM limits
/// and no keys.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrackFilter {
    pub bpm_min: Option<f64>,
    pub bpm_max: Option<f64>,
    /// A track also fits at half or double its BPM: an 87 BPM track in a
    /// 170 to 176 filter, or a 140 in a 68 to 72.
    pub half_double: bool,
    pub keys: KeySet,
}

/// How far either side of a deck's BPM "Match deck" sets the range.
pub const NEAR_BPM: f64 = 0.05;

impl TrackFilter {
    pub fn is_on(&self) -> bool {
        self.bpm_on() || self.keys_on()
    }

    pub fn bpm_on(&self) -> bool {
        self.bpm_min.is_some() || self.bpm_max.is_some()
    }

    pub fn keys_on(&self) -> bool {
        !self.keys.is_empty()
    }

    /// The BPM range, low to high whichever way round it was typed. None
    /// without a limit.
    pub fn bpm_range(&self) -> Option<(f64, f64)> {
        if !self.bpm_on() {
            return None;
        }
        let lo = self.bpm_min.unwrap_or(0.0);
        let hi = self.bpm_max.unwrap_or(f64::INFINITY);
        Some(if lo <= hi { (lo, hi) } else { (hi, lo) })
    }

    /// Whether a track's BPM is in the range. The BPM is taken as the list
    /// shows it, to 0.1, so a track that reads 128.0 is in "up to 128". A
    /// track with no BPM is out while there's a range.
    pub fn bpm_fits(&self, bpm: Option<f64>) -> bool {
        let Some((lo, hi)) = self.bpm_range() else {
            return true;
        };
        let Some(b) = bpm.filter(|b| b.is_finite() && *b > 0.0) else {
            return false;
        };
        let fits = |b: f64| (lo..=hi).contains(&((b * 10.0).round() / 10.0));
        fits(b) || (self.half_double && (fits(b * 2.0) || fits(b / 2.0)))
    }

    /// Whether a track's key is one of the keys. A track with no key is out
    /// while there are keys.
    pub fn key_fits(&self, key: Option<i8>) -> bool {
        !self.keys_on() || key.is_some_and(|k| self.keys.has_key(k))
    }

    pub fn fits(&self, bpm: Option<f64>, key: Option<i8>) -> bool {
        self.bpm_fits(bpm) && self.key_fits(key)
    }

    /// The range "Match deck" sets around a deck's BPM: 5% either way, to
    /// the nearest whole BPM.
    pub fn near_bpm(bpm: f64) -> (f64, f64) {
        (
            (bpm * (1.0 - NEAR_BPM)).round(),
            (bpm * (1.0 + NEAR_BPM)).round(),
        )
    }

    /// What it filters by, in a few words: "120–128 BPM, or half or double
    /// time · 8A 9A". Empty when it's off.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some((lo, hi)) = self.bpm_range() {
            let range = match (
                self.bpm_min.is_some() && self.bpm_max.is_some(),
                hi.is_finite(),
            ) {
                (true, _) if lo == hi => format!("{} BPM", bpm_text(lo)),
                (true, _) => format!("{}–{} BPM", bpm_text(lo), bpm_text(hi)),
                (false, true) => format!("up to {} BPM", bpm_text(hi)),
                (false, false) => format!("{} BPM and up", bpm_text(lo)),
            };
            parts.push(if self.half_double {
                format!("{range}, or half or double time")
            } else {
                range
            });
        }
        if self.keys_on() {
            parts.push(format!("key {}", self.keys));
        }
        parts.join(" · ")
    }
}

/// What a filter took out of a list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FilterCounts {
    /// Rows it hides (that the search alone would show).
    pub hidden: usize,
    /// Of those, rows with no BPM yet, while it has a BPM range.
    pub no_bpm: usize,
    /// Of those, rows with no key yet, while it has keys.
    pub no_key: usize,
}

impl FilterCounts {
    /// "Hides 28 tracks: 5 have no BPM yet, 2 no key".
    pub fn describe(&self) -> String {
        let n = self.hidden;
        let mut text = format!("hides {n} track{}", if n == 1 { "" } else { "s" });
        let mut why = Vec::new();
        if self.no_bpm > 0 {
            why.push(format!(
                "{} {} no BPM yet",
                self.no_bpm,
                if self.no_bpm == 1 { "has" } else { "have" }
            ));
        }
        if self.no_key > 0 {
            let verb = match (why.is_empty(), self.no_key) {
                (false, _) => "",
                (true, 1) => "has ",
                (true, _) => "have ",
            };
            why.push(format!("{} {verb}no key yet", self.no_key));
        }
        if !why.is_empty() {
            text.push_str(&format!(" ({})", why.join(", ")));
        }
        text
    }
}

/// Keep the rows (indices into a list) that `filter` lets through, in their
/// order, and count the ones it took out. `row` gives a row's cells, as for
/// [`crate::library::sort_rows`].
pub fn filter_rows<'a>(
    rows: &mut Vec<usize>,
    filter: &TrackFilter,
    row: impl Fn(usize) -> SortRow<'a>,
) -> FilterCounts {
    let mut counts = FilterCounts::default();
    if !filter.is_on() {
        return counts;
    }
    rows.retain(|&i| {
        let r = row(i);
        let bpm = r.bpm.filter(|b| b.is_finite() && *b > 0.0);
        let key = r.key.filter(|k| (0..24).contains(k));
        if filter.fits(bpm, key) {
            return true;
        }
        counts.hidden += 1;
        counts.no_bpm += usize::from(filter.bpm_on() && bpm.is_none());
        counts.no_key += usize::from(filter.keys_on() && key.is_none());
        false
    });
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(s: &str) -> KeySet {
        s.parse().unwrap()
    }

    fn c(s: &str) -> Camelot {
        Camelot::of_key(keys::parse(s).unwrap()).unwrap()
    }

    #[test]
    fn camelot_places_match_the_keys_module() {
        for k in 0..24 {
            let place = Camelot::of_key(k).unwrap();
            assert_eq!(place.to_string(), keys::camelot(k));
        }
        assert_eq!(Camelot::of_key(-1), None);
        assert_eq!(Camelot::of_key(24), None);
        assert_eq!(c("12B").turn(1), c("1B"));
        assert_eq!(c("1A").turn(-1), c("12A"));
        assert_eq!(c("8A").relative(), c("8B"));
    }

    #[test]
    fn keys_are_typed_one_by_one_or_as_ranges() {
        assert_eq!(set("8A"), KeySet::NONE.with(c("8A")));
        assert_eq!(set("8a"), set("8A"));
        assert_eq!(set("8"), set("8A 8B"));
        assert_eq!(set("4-7B"), set("4B 5B 6B 7B"));
        assert_eq!(set("4B-7B"), set("4-7B"));
        assert_eq!(set("4-7"), set("4-7A, 4-7B"));
        assert_eq!(set("4 - 7A"), set("4-7A"));
        assert_eq!(set("4–7A"), set("4-7A"));
        // Ranges go up the wheel and round past 12.
        assert_eq!(set("11-2A"), set("11A 12A 1A 2A"));
        assert_eq!(set("1-12").len(), 24);
        assert_eq!(set("5-5A"), set("5A"));
        // Names of keys.
        assert_eq!(set("Am"), set("8A"));
        assert_eq!(set("C"), set("8B"));
        assert_eq!(set("F#m"), set("11A"));
        assert_eq!(set("Dbm, Ab"), set("12A 4B"));
        assert_eq!(set(""), KeySet::NONE);
        assert_eq!(set("  ,, "), KeySet::NONE);
        for bad in [
            "13A", "0", "8C", "Hm", "Bad", "4A-7B", "x", "8A-", "-8A", "A minor",
        ] {
            assert!(bad.parse::<KeySet>().is_err(), "{bad} parsed");
        }
    }

    #[test]
    fn a_key_set_is_written_the_short_way_and_reads_back() {
        assert_eq!(set("8A 9A 10A").to_string(), "8-10A");
        assert_eq!(set("4-7").to_string(), "4-7");
        assert_eq!(set("8A 8B").to_string(), "8A 8B");
        assert_eq!(set("12A 1A 2A").to_string(), "12-2A");
        assert_eq!(set("4-7 8A 11B 3B").to_string(), "3-7B 4-8A 11B");
        assert_eq!(set("7A 8A 9A 8B").to_string(), "7-9A 8B");
        assert_eq!(set("1-12A").to_string(), "1-12A");
        assert_eq!(set("1-12").to_string(), "1-12");
        assert_eq!(set("5A 5B 6A").to_string(), "5-6A 5B");
        assert_eq!(KeySet::NONE.to_string(), "");
        // Every set of a few keys reads back as itself.
        for a in 0..24 {
            for b in 0..24 {
                for d in [0, 5, 11] {
                    let s = KeySet::NONE
                        .with(Camelot::of_key(a).unwrap())
                        .with(Camelot::of_key(b).unwrap())
                        .union(KeySet::span(1 + d, 3 + d, Some(a % 2 == 0)));
                    assert_eq!(set(&s.to_string()), s, "{s}");
                }
            }
        }
    }

    #[test]
    fn a_range_clicked_goes_the_short_way_round() {
        assert_eq!(KeySet::between(c("4A"), c("7A")), set("4-7A"));
        assert_eq!(KeySet::between(c("7A"), c("4A")), set("4-7A"));
        assert_eq!(KeySet::between(c("11B"), c("2B")), set("11-2B"));
        assert_eq!(KeySet::between(c("4A"), c("6B")), set("4-6"));
        assert_eq!(KeySet::between(c("8A"), c("8A")), set("8A"));
        assert_eq!(KeySet::between(c("8A"), c("8B")), set("8"));
    }

    #[test]
    fn compatible_keys_are_the_camelot_neighbours() {
        let am = keys::parse("Am").unwrap();
        assert_eq!(KeySet::compatible(am), set("7A 8A 9A 8B"));
        assert_eq!(
            KeySet::compatible(keys::parse("12B").unwrap()),
            set("11B 12B 1B 12A")
        );
        assert_eq!(KeySet::compatible(-1), KeySet::NONE);
    }

    #[test]
    fn bpm_boxes_read_numbers_or_nothing() {
        assert_eq!(parse_bpm(""), Ok(None));
        assert_eq!(parse_bpm(" 128 "), Ok(Some(128.0)));
        assert_eq!(parse_bpm("127,5"), Ok(Some(127.5)));
        assert!(parse_bpm("fast").is_err());
        assert!(parse_bpm("0").is_err());
        assert!(parse_bpm("-5").is_err());
        assert!(parse_bpm("NaN").is_err());
    }

    fn bpm(lo: Option<f64>, hi: Option<f64>) -> TrackFilter {
        TrackFilter {
            bpm_min: lo,
            bpm_max: hi,
            ..Default::default()
        }
    }

    #[test]
    fn a_bpm_range_takes_the_bpm_the_list_shows() {
        let f = bpm(Some(120.0), Some(128.0));
        assert!(f.bpm_fits(Some(120.0)));
        assert!(f.bpm_fits(Some(128.0)));
        assert!(f.bpm_fits(Some(128.04)), "shows as 128.0");
        assert!(!f.bpm_fits(Some(128.06)), "shows as 128.1");
        assert!(!f.bpm_fits(Some(119.9)));
        assert!(!f.bpm_fits(None), "no BPM: out");
        assert!(!f.bpm_fits(Some(0.0)));
        // Typed the wrong way round, it's the same range.
        assert_eq!(
            bpm(Some(128.0), Some(120.0)).bpm_range(),
            Some((120.0, 128.0))
        );
        // Open at one end.
        assert!(bpm(Some(170.0), None).bpm_fits(Some(186.0)));
        assert!(!bpm(Some(170.0), None).bpm_fits(Some(169.0)));
        assert!(bpm(None, Some(100.0)).bpm_fits(Some(70.0)));
        // No range: every track fits, even with no BPM.
        assert!(TrackFilter::default().bpm_fits(None));
    }

    #[test]
    fn half_and_double_time_count_when_asked() {
        let mut f = bpm(Some(170.0), Some(176.0));
        assert!(!f.bpm_fits(Some(87.0)));
        f.half_double = true;
        assert!(f.bpm_fits(Some(87.0)), "87 doubled is 174");
        assert!(f.bpm_fits(Some(174.0)));
        assert!(!f.bpm_fits(Some(100.0)));
        let mut f = bpm(Some(68.0), Some(72.0));
        f.half_double = true;
        assert!(f.bpm_fits(Some(140.0)), "140 halved is 70");
        assert!(!f.bpm_fits(None));
    }

    #[test]
    fn keys_let_through_only_their_tracks() {
        let f = TrackFilter {
            keys: set("8A 9A"),
            ..Default::default()
        };
        assert!(f.key_fits(keys::parse("Am")));
        assert!(f.key_fits(keys::parse("Em")));
        assert!(!f.key_fits(keys::parse("C")), "8B isn't 8A");
        assert!(!f.key_fits(None), "no key: out");
        assert!(TrackFilter::default().key_fits(None));
    }

    #[test]
    fn match_deck_takes_five_percent_either_side() {
        assert_eq!(TrackFilter::near_bpm(124.0), (118.0, 130.0));
        assert_eq!(TrackFilter::near_bpm(174.0), (165.0, 183.0));
    }

    struct T {
        bpm: Option<f64>,
        key: Option<i8>,
    }

    fn row(t: &T) -> SortRow<'_> {
        SortRow {
            title: "",
            artist: "",
            bpm: t.bpm,
            key: t.key,
            duration: 0.0,
        }
    }

    #[test]
    fn filtering_keeps_the_order_and_counts_what_it_hides() {
        let am = keys::parse("Am");
        let c_maj = keys::parse("C");
        let list = [
            T {
                bpm: Some(126.0),
                key: am,
            }, // 0: in
            T { bpm: None, key: am }, // 1: no BPM
            T {
                bpm: Some(140.0),
                key: am,
            }, // 2: out of range
            T {
                bpm: Some(124.0),
                key: None,
            }, // 3: no key
            T {
                bpm: None,
                key: None,
            }, // 4: neither
            T {
                bpm: Some(122.0),
                key: c_maj,
            }, // 5: wrong key
            T {
                bpm: Some(121.0),
                key: am,
            }, // 6: in
        ];
        // The rows as the search and sort left them: 6 before 0.
        let start = vec![6, 5, 4, 3, 2, 1, 0];
        let f = TrackFilter {
            bpm_min: Some(120.0),
            bpm_max: Some(128.0),
            keys: set("8A"),
            ..Default::default()
        };
        let mut rows = start.clone();
        let counts = filter_rows(&mut rows, &f, |i| row(&list[i]));
        assert_eq!(rows, [6, 0], "kept in the order it was given");
        assert_eq!(
            counts,
            FilterCounts {
                hidden: 5,
                no_bpm: 2,
                no_key: 2
            }
        );
        // BPM only: tracks with no key aren't counted as missing one.
        let mut rows = start.clone();
        let counts = filter_rows(&mut rows, &bpm(Some(120.0), Some(128.0)), |i| row(&list[i]));
        assert_eq!(rows, [6, 5, 3, 0]);
        assert_eq!(
            counts,
            FilterCounts {
                hidden: 3,
                no_bpm: 2,
                no_key: 0
            }
        );
        // Off: nothing changes.
        let mut rows = start.clone();
        let counts = filter_rows(&mut rows, &TrackFilter::default(), |i| row(&list[i]));
        assert_eq!((rows, counts), (start, FilterCounts::default()));
    }

    #[test]
    fn a_filter_describes_itself() {
        assert_eq!(TrackFilter::default().describe(), "");
        assert!(!TrackFilter::default().is_on());
        let mut f = bpm(Some(120.0), Some(128.0));
        assert_eq!(f.describe(), "120–128 BPM");
        f.half_double = true;
        f.keys = set("8A 9A");
        assert_eq!(
            f.describe(),
            "120–128 BPM, or half or double time · key 8-9A"
        );
        assert_eq!(bpm(Some(170.0), None).describe(), "170 BPM and up");
        assert_eq!(bpm(None, Some(99.5)).describe(), "up to 99.5 BPM");
        assert_eq!(bpm(Some(128.0), Some(120.0)).describe(), "120–128 BPM");
        assert_eq!(bpm(Some(124.0), Some(124.0)).describe(), "124 BPM");
        let counts = FilterCounts {
            hidden: 28,
            no_bpm: 5,
            no_key: 2,
        };
        assert_eq!(
            counts.describe(),
            "hides 28 tracks (5 have no BPM yet, 2 no key yet)"
        );
        let counts = FilterCounts {
            hidden: 1,
            no_bpm: 0,
            no_key: 1,
        };
        assert_eq!(counts.describe(), "hides 1 track (1 has no key yet)");
        assert_eq!(FilterCounts::default().describe(), "hides 0 tracks");
    }
}
