//! Settings and file locations.

use crate::drop_match::{Lead, LEAD_BARS};
use crate::model::{XfCurve, DECKS, HOT_CUES};
use crate::protocol::DEFAULT_PORT;
use crate::render::LocalParams;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub device: String,
    /// Stereo pair: 0 = channels 1/2, 1 = channels 3/4, ...
    pub pair: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// `None` = the system default output.
    pub master: Option<Route>,
    pub cue: Option<Route>,
    /// Delayed copy of the master for streaming (e.g. a virtual cable into OBS).
    pub broadcast: Option<Route>,
    pub broadcast_delay_ms: u32,
    /// The broadcast delay while this booth is in a room as a broadcaster.
    /// Longer than a DJ's: the joining DJ's moves take two hops to get here,
    /// and the audience can't tell a stream that's a second late.
    pub broadcaster_delay_ms: u32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master: None,
            cue: None,
            broadcast: None,
            broadcast_delay_ms: 500,
            broadcaster_delay_ms: 1000,
        }
    }
}

/// The broadcast delays you can pick, in ms.
pub const BROADCAST_DELAY_MS: std::ops::RangeInclusive<u32> = 200..=2000;

/// Moves that reach a broadcaster within this much of its delay are too
/// close: the sound card's buffer and the next spike eat the rest.
pub const LATE_MARGIN_US: i64 = 100_000;

/// A broadcast delay that leaves room for moves arriving `late_us` after
/// they happen: a quarter second spare, rounded up to a quarter second and
/// no more than the longest delay.
pub fn broadcast_delay_for(late_us: i64) -> u32 {
    let want_ms = (late_us.max(0) + 250_000) as f64 / 1000.0;
    let ms = ((want_ms / 250.0).ceil() * 250.0) as u32;
    ms.clamp(*BROADCAST_DELAY_MS.start(), *BROADCAST_DELAY_MS.end())
}

/// A column of the library's track list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortColumn {
    Title,
    Artist,
    Bpm,
    Key,
    Time,
}

/// How the library's track list is sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySort {
    pub column: SortColumn,
    pub descending: bool,
}

/// How often the screen redraws. The decks and waveforms animate at this
/// rate; mouse and keyboard input still redraw straight away, and controller
/// moves never wait for the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    /// At most this many frames a second.
    Cap(u32),
    /// Every time the monitor refreshes (144 times a second on a 144 Hz monitor).
    Monitor,
}

impl FrameRate {
    pub const CHOICES: [FrameRate; 6] = [
        FrameRate::Cap(30),
        FrameRate::Cap(60),
        FrameRate::Cap(75),
        FrameRate::Cap(120),
        FrameRate::Cap(144),
        FrameRate::Monitor,
    ];

    pub fn label(self) -> String {
        match self {
            FrameRate::Cap(fps) => format!("{fps} fps"),
            FrameRate::Monitor => "Match monitor".to_string(),
        }
    }
}

impl Default for FrameRate {
    fn default() -> Self {
        FrameRate::Cap(60)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub name: String,
    /// Version of the terms this user accepted (0 = not yet).
    pub terms_accepted: u32,
    pub library_folders: Vec<PathBuf>,
    pub audio: AudioSettings,
    pub midi_device: Option<String>,
    pub host_port: u16,
    pub last_join: String,
    /// "Broadcaster only" was ticked the last time this booth joined.
    pub join_as_broadcaster: bool,
    pub max_upload_mb_s: f32,
    /// Each deck's tempo fader range, A to D: 0.08 = ±8%. Up to v0.16 one
    /// range served every deck, saved as `tempo_range`: it goes to all four.
    #[serde(alias = "tempo_range", deserialize_with = "tempo_ranges_any")]
    pub tempo_ranges: [f64; DECKS],
    pub local: LocalParams,
    /// None: each list in its own order (folder, crate or share order).
    pub library_sort: Option<LibrarySort>,
    pub frame_rate: FrameRate,
    /// The crossfader curve this booth last picked. It starts every session
    /// on it; joining a room takes the host's curve instead.
    pub crossfader_curve: XfCurve,
    /// Show decks C and D (they also show whenever one has a track).
    pub four_decks: bool,
    /// The FX strip under the waveforms is open (FX in the top bar).
    pub fx_strip: bool,
    /// LOOP IN goes on the nearest beat and LOOP OUT makes the loop 1 bar,
    /// ½ bar, 2 bars … (on tracks with a beatgrid). Off: exactly at the
    /// playhead. Each DJ's own: the booth that presses decides.
    pub quantize_loops: bool,
    /// What the Drop Matcher was last set to.
    pub drop_match: DropMatchPrefs,
    /// Where REC saves recordings. None: the Music folder.
    pub record_dir: Option<PathBuf>,
}

/// What the Drop Matcher remembers from one use to the next: this booth's
/// own, like the rest of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DropMatchPrefs {
    /// The decks the DJ last picked (or swapped): the one playing, then the
    /// one coming in. None: the window picks them itself.
    pub decks: Option<[u8; 2]>,
    /// The hot cue slot picked for each mark: the start on the playing
    /// deck, the start on the incoming deck, then where they meet on each.
    /// None: the first empty slot.
    pub slots: [Option<u8>; 4],
    /// The tick boxes: the start on the playing deck, the start on the
    /// incoming deck, where they meet, (unused), parking.
    pub marks: [bool; 5],
    pub lead: Lead,
    /// The Drop Matcher is a window of its own, not one inside Tandem's.
    pub own_window: bool,
    /// Where that window's corner was last, in screen pixels.
    pub window_px: Option<[i32; 2]>,
    /// How wide it was, in points.
    pub window_w: Option<f32>,
}

impl Default for DropMatchPrefs {
    fn default() -> Self {
        Self {
            decks: None,
            slots: [None; 4],
            marks: [true, true, false, false, true],
            lead: Lead::Cue,
            own_window: false,
            window_px: None,
            window_w: None,
        }
    }
}

impl DropMatchPrefs {
    /// The same, without anything a settings file edited by hand could
    /// hold that the window can't use: a deck or slot that doesn't exist,
    /// one deck in both roles, a lead-in that isn't offered.
    pub fn clean(mut self) -> Self {
        self.decks = self
            .decks
            .filter(|&[p, i]| p != i && (p as usize) < DECKS && (i as usize) < DECKS);
        for s in &mut self.slots {
            *s = s.filter(|&s| (s as usize) < HOT_CUES);
        }
        // Two marks on one deck can't share a slot: the later one gives way.
        for (first, second) in [(0, 2), (1, 3)] {
            if self.slots[first].is_some() && self.slots[first] == self.slots[second] {
                self.slots[second] = None;
            }
        }
        if let Lead::Bars(n) = self.lead {
            if !LEAD_BARS.contains(&n) {
                self.lead = Lead::Cue;
            }
        }
        self.window_w = self.window_w.filter(|w| w.is_finite() && *w > 0.0);
        self
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: String::new(),
            terms_accepted: 0,
            library_folders: Vec::new(),
            audio: AudioSettings::default(),
            midi_device: None,
            host_port: DEFAULT_PORT,
            last_join: String::new(),
            join_as_broadcaster: false,
            max_upload_mb_s: 2.0,
            tempo_ranges: [DEFAULT_TEMPO_RANGE; DECKS],
            local: LocalParams::default(),
            library_sort: None,
            frame_rate: FrameRate::default(),
            crossfader_curve: XfCurve::default(),
            four_decks: false,
            fx_strip: true,
            quantize_loops: true,
            drop_match: DropMatchPrefs::default(),
            record_dir: None,
        }
    }
}

/// The tempo fader ranges a deck can have, as on the Denon SC Live 4 (but
/// for its ±4% and ±20%): ±6% to ±100%. At ±100% the bottom of the fader
/// stops the track and the top plays it at double speed.
pub const TEMPO_RANGES: [f64; 7] = [0.06, 0.08, 0.10, 0.16, 0.25, 0.50, 1.00];

/// A deck's tempo range until the DJ picks another.
pub const DEFAULT_TEMPO_RANGE: f64 = 0.08;

/// The next tempo range down or up [`TEMPO_RANGES`] from `range`, stopping
/// at the ends. A range that isn't in the list goes to the nearest one that
/// way.
pub fn step_tempo_range(range: f64, up: bool) -> f64 {
    let next = if up {
        TEMPO_RANGES.iter().find(|&&r| r > range + 1e-9)
    } else {
        TEMPO_RANGES.iter().rev().find(|&&r| r < range - 1e-9)
    };
    match next {
        Some(&r) => r,
        // At an end, or past it: as far as the list goes.
        None if up => range.max(TEMPO_RANGES[TEMPO_RANGES.len() - 1]),
        None => range.min(TEMPO_RANGES[0]),
    }
}

/// "±8%".
pub fn tempo_range_label(range: f64) -> String {
    format!("±{:.0}%", range * 100.0)
}

/// Each deck's tempo range, from a settings file of any age: one range for
/// every deck (`tempo_range`, up to v0.16), or one each, any number of them.
/// Anything else, and a range that can't be one, is ±8%: a strict field
/// would fail to load, and with it every other setting.
fn tempo_ranges_any<'de, D: Deserializer<'de>>(d: D) -> Result<[f64; DECKS], D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        One(f64),
        Each(Vec<f64>),
        Other(serde::de::IgnoredAny),
    }
    let range = |r: f64| {
        if r.is_finite() && r >= 0.01 {
            r.min(1.0)
        } else {
            DEFAULT_TEMPO_RANGE
        }
    };
    Ok(match Saved::deserialize(d)? {
        Saved::One(r) => [range(r); DECKS],
        Saved::Each(v) => {
            std::array::from_fn(|i| v.get(i).copied().map_or(DEFAULT_TEMPO_RANGE, range))
        }
        Saved::Other(_) => [DEFAULT_TEMPO_RANGE; DECKS],
    })
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        match serde_json::to_vec_pretty(self) {
            Ok(b) => {
                let tmp = path.with_extension("tmp");
                if std::fs::write(&tmp, b)
                    .and_then(|_| std::fs::rename(&tmp, path))
                    .is_err()
                {
                    log::warn!("couldn't save settings to {}", path.display());
                }
            }
            Err(e) => log::warn!("couldn't serialise settings: {e}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    /// Temporary copies of partner tracks for the current session.
    pub cache_dir: PathBuf,
    /// Where accepted shares are saved.
    pub shared_dir: PathBuf,
    pub mappings_dir: PathBuf,
    pub music_dir: Option<PathBuf>,
    pub settings_file: PathBuf,
    pub library_cache: PathBuf,
    pub consent_log: PathBuf,
    pub log_file: PathBuf,
    /// Names the files of a recording while it runs, so one left
    /// unfinished by a crash is repaired at the next start.
    pub recording_marker: PathBuf,
}

impl Paths {
    /// Standard per-user locations (%APPDATA%\Tandem and %LOCALAPPDATA%\Tandem on Windows).
    pub fn detect() -> anyhow::Result<Self> {
        let dirs = directories::ProjectDirs::from("", "", "Tandem")
            .ok_or_else(|| anyhow::anyhow!("no home directory"))?;
        let music_dir =
            directories::UserDirs::new().and_then(|u| u.audio_dir().map(Path::to_path_buf));
        let data_dir = dirs.data_local_dir().to_path_buf();
        let shared_dir = music_dir
            .as_ref()
            .map(|m| m.join("Tandem Shared"))
            .unwrap_or_else(|| data_dir.join("Shared"));
        Ok(Self::build(
            dirs.config_dir().to_path_buf(),
            data_dir,
            shared_dir,
            music_dir,
        ))
    }

    /// Everything under one folder (tests and the self-test).
    pub fn under(root: &Path) -> Self {
        Self::build(
            root.join("config"),
            root.join("data"),
            root.join("Tandem Shared"),
            None,
        )
    }

    fn build(
        config_dir: PathBuf,
        data_dir: PathBuf,
        shared_dir: PathBuf,
        music_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            settings_file: config_dir.join("settings.json"),
            mappings_dir: config_dir.join("mappings"),
            cache_dir: data_dir.join("session-cache"),
            library_cache: data_dir.join("library-cache.json"),
            consent_log: data_dir.join("consent-log.jsonl"),
            log_file: data_dir.join("tandem.log"),
            recording_marker: data_dir.join("recording.txt"),
            config_dir,
            data_dir,
            shared_dir,
            music_dir,
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [
            &self.config_dir,
            &self.data_dir,
            &self.cache_dir,
            &self.mappings_dir,
            &self.shared_dir,
        ] {
            std::fs::create_dir_all(d)?;
        }
        Ok(())
    }

    /// Session copies of partner tracks never outlive a session.
    pub fn clear_session_cache(&self) {
        if let Ok(rd) = std::fs::read_dir(&self.cache_dir) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Make a string safe to use as a file or folder name.
pub fn sanitize_file_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() {
        "untitled".into()
    } else {
        cleaned.chars().take(120).collect()
    }
}

/// `path`, or `path (2)`, `path (3)`... if it already exists.
pub fn unique_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 2..1000 {
        let p = path.with_file_name(format!("{stem} ({i}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_for_late_moves() {
        assert_eq!(broadcast_delay_for(0), 250);
        assert_eq!(broadcast_delay_for(450_000), 750);
        assert_eq!(broadcast_delay_for(500_000), 750);
        assert_eq!(broadcast_delay_for(620_000), 1000);
        assert_eq!(broadcast_delay_for(1_900_000), 2000);
        assert_eq!(broadcast_delay_for(5_000_000), 2000);
    }

    #[test]
    fn old_settings_get_the_broadcaster_delay() {
        let old = r#"{"audio": {"master": null, "cue": null, "broadcast": null, "broadcast_delay_ms": 700}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.audio.broadcast_delay_ms, 700);
        assert_eq!(s.audio.broadcaster_delay_ms, 1000);
    }

    #[test]
    fn settings_saved_with_two_decks_still_load() {
        // v0.8: two headphone cues. A strict four-deck array would fail to
        // load and throw every setting away.
        let old: Settings = serde_json::from_str(
            r#"{"name":"Alice","terms_accepted":1,"local":{"pfl":[false,true],"cue_mix":0.5}}"#,
        )
        .unwrap();
        assert_eq!((old.name.as_str(), old.terms_accepted), ("Alice", 1));
        assert_eq!(old.local.pfl, [false, true, false, false]);
        assert_eq!(old.local.cue_mix, 0.5);
        assert!(!old.four_decks);
        // Loop IN/OUT quantize came later, on by default.
        assert!(old.quantize_loops);
        let off: Settings = serde_json::from_str(r#"{"quantize_loops":false}"#).unwrap();
        assert!(!off.quantize_loops);
    }

    #[test]
    fn each_deck_has_its_own_tempo_range() {
        // Up to v0.16: one range for every deck.
        let old: Settings = serde_json::from_str(r#"{"name":"Alice","tempo_range":0.16}"#).unwrap();
        assert_eq!(old.tempo_ranges, [0.16; DECKS]);
        assert_eq!(old.name, "Alice");
        // Older still: none saved.
        let none: Settings = serde_json::from_str(r#"{"name":"Alice"}"#).unwrap();
        assert_eq!(none.tempo_ranges, [0.08; DECKS]);
        // Now: one each, and back the same.
        let s = Settings {
            tempo_ranges: [0.08, 1.0, 0.5, 0.06],
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            json.contains(r#""tempo_ranges":[0.08,1.0,0.5,0.06]"#),
            "{json}"
        );
        assert!(!json.contains(r#""tempo_range":"#), "{json}");
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tempo_ranges, s.tempo_ranges);
        // Whatever is there, the rest of the settings still load.
        for (saved, ranges) in [
            (r#"[0.25, 0.5]"#, [0.25, 0.5, 0.08, 0.08]),
            (r#"[0.1, 0.1, 0.1, 0.1, 0.1]"#, [0.1; DECKS]),
            (r#""wide""#, [0.08; DECKS]),
            (r#"0"#, [0.08; DECKS]),
            (r#"-0.5"#, [0.08; DECKS]),
            (r#"3"#, [1.0; DECKS]),
            (r#"null"#, [0.08; DECKS]),
        ] {
            let s: Settings =
                serde_json::from_str(&format!(r#"{{"name":"Alice","tempo_ranges":{saved}}}"#))
                    .unwrap();
            assert_eq!(
                (s.name.as_str(), s.tempo_ranges),
                ("Alice", ranges),
                "{saved}"
            );
        }
    }

    #[test]
    fn tempo_ranges_step_and_stop_at_the_ends() {
        let mut r = 0.08;
        let mut up = vec![];
        for _ in 0..7 {
            r = step_tempo_range(r, true);
            up.push(r);
        }
        assert_eq!(up, [0.10, 0.16, 0.25, 0.50, 1.00, 1.00, 1.00]);
        let mut down = vec![];
        for _ in 0..8 {
            r = step_tempo_range(r, false);
            down.push(r);
        }
        assert_eq!(down, [0.50, 0.25, 0.16, 0.10, 0.08, 0.06, 0.06, 0.06]);
        // A range from elsewhere goes to the nearest one that way.
        assert_eq!(step_tempo_range(0.12, true), 0.16);
        assert_eq!(step_tempo_range(0.12, false), 0.10);
        assert_eq!(step_tempo_range(0.04, false), 0.04);
        assert_eq!(step_tempo_range(0.04, true), 0.06);
        assert_eq!(
            TEMPO_RANGES.map(tempo_range_label),
            ["±6%", "±8%", "±10%", "±16%", "±25%", "±50%", "±100%"]
        );
    }

    #[test]
    fn frame_rate_defaults_to_60_and_round_trips() {
        // A settings file from before the option existed.
        let old: Settings = serde_json::from_str(r#"{"name":"Alice"}"#).unwrap();
        assert_eq!(old.frame_rate, FrameRate::Cap(60));
        for f in FrameRate::CHOICES {
            let s = Settings {
                frame_rate: f,
                ..Settings::default()
            };
            let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(back.frame_rate, f);
        }
    }

    #[test]
    fn the_drop_matcher_remembers_its_choices() {
        // A settings file from before the Drop Matcher: its defaults.
        let old: Settings = serde_json::from_str(r#"{"name":"Alice"}"#).unwrap();
        assert_eq!(old.drop_match, DropMatchPrefs::default());
        assert_eq!(old.drop_match.marks, [true, true, false, false, true]);
        // What the DJ picked comes back as it was.
        let mut s = Settings::default();
        s.drop_match = DropMatchPrefs {
            decks: Some([1, 0]),
            slots: [Some(7), Some(6), None, Some(0)],
            marks: [true, false, true, false, false],
            lead: Lead::Bars(32),
            own_window: true,
            window_px: Some([-1900, 140]),
            window_w: Some(812.0),
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.drop_match, s.drop_match);
        assert_eq!(back.drop_match.clean(), s.drop_match);
        // Part of it written by an older build: the rest keeps its default.
        let part: Settings =
            serde_json::from_str(r#"{"drop_match":{"lead":{"Bars":16}}}"#).unwrap();
        assert_eq!(part.drop_match.lead, Lead::Bars(16));
        assert_eq!(part.drop_match.marks, DropMatchPrefs::default().marks);
    }

    #[test]
    fn drop_matcher_choices_the_window_cant_use_are_dropped() {
        let odd = DropMatchPrefs {
            decks: Some([2, 2]),
            slots: [Some(3), Some(200), Some(3), Some(5)],
            lead: Lead::Bars(7),
            window_w: Some(f32::NAN),
            ..DropMatchPrefs::default()
        }
        .clean();
        assert_eq!(odd.decks, None);
        // No slot 201, and two marks on one deck don't share a slot.
        assert_eq!(odd.slots, [Some(3), None, None, Some(5)]);
        assert_eq!(odd.lead, Lead::Cue);
        assert_eq!(odd.window_w, None);
        assert_eq!(
            DropMatchPrefs {
                decks: Some([0, 9]),
                ..DropMatchPrefs::default()
            }
            .clean()
            .decks,
            None
        );
    }
}
