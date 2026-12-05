//! Room state as a pure function of timestamped events.
//!
//! A deck's playhead is modelled analytically: while playing,
//! `position(t) = anchor_pos + (t - anchor_time) * rate`. Every event
//! re-anchors at its own timestamp. So given the same events, any machine
//! can compute exactly where every deck is at any shared time, including
//! times in the past (that is how the delayed broadcast lane works) and
//! including events that arrive late over the network.

use crate::grid::BeatGrid;
use crate::spin;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Decks A–D. A and C sit on the crossfader's left, B and D on its right.
pub const DECKS: usize = 4;
pub const HOT_CUES: usize = 8;
/// Beat loop sizes (in beats) on the pads and buttons: ¼ to 32.
pub const BEAT_LOOPS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
/// Loop roll sizes (in beats) on the roll pads, short to long: 1/16 to ½
/// on the top row and 1 to 8 on the bottom, as on Pioneer's roll pads.
pub const ROLLS: [f64; 8] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
/// Shortest loop (seconds): LOOP OUT closer than this to LOOP IN does
/// nothing, and halving stops here.
pub const MIN_LOOP: f64 = 0.01;
/// Longest beat loop, in beats.
const MAX_LOOP_BEATS: f64 = 512.0;
/// The room's tempo limits, for every deck, synced or not: stopped (a ±100%
/// tempo fader at its bottom) to double speed (at its top).
pub const TEMPO_MIN: f64 = 0.0;
pub const TEMPO_MAX: f64 = 2.0;
/// Beat length (seconds) for beat loops on a track with no beatgrid (120 BPM).
const NO_GRID_BEAT: f64 = 0.5;

/// The length (in beats) of a quantized loop whose LOOP OUT was pressed
/// `beats` after its in point: whichever of ¼ beat, ½ beat, 1 beat, ½ bar,
/// 1 bar, 2 bars, 4 bars … 128 bars is nearest. Pressing OUT about a bar
/// after IN makes a 1-bar loop.
pub fn quantized_loop_beats(beats: f64) -> f64 {
    let mut len = BEAT_LOOPS[0];
    while len < MAX_LOOP_BEATS && beats >= len * 1.5 {
        len *= 2.0;
    }
    len
}

/// "A", "B", "C", "D" for deck 0–3.
pub fn deck_letter(d: usize) -> char {
    (b'A' + d as u8) as char
}

/// Content hash (BLAKE3) of a track file. Two peers with the same file have
/// the same id, whatever they named it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackId(pub [u8; 32]);

impl TrackId {
    pub fn of_bytes(b: &[u8]) -> Self {
        TrackId(*blake3::hash(b).as_bytes())
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, o) in out.iter_mut().enumerate() {
            *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Some(TrackId(out))
    }

    pub fn short(&self) -> String {
        self.to_hex()[..8].to_string()
    }
}

impl fmt::Debug for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TrackId({})", self.short())
    }
}

impl fmt::Display for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.short())
    }
}

impl Serialize for TrackId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for TrackId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        TrackId::from_hex(&s).ok_or_else(|| serde::de::Error::custom("bad track id"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeckState {
    pub track: Option<TrackId>,
    /// Track length in seconds (from the loader's decode, so identical everywhere).
    pub duration: f64,
    pub playing: bool,
    /// Shared time (us) at which it last started playing: a real PLAY, not
    /// a CUE or hot cue preview. When the sync master stops, the deck that
    /// has been playing longest takes over.
    #[serde(default)]
    pub started: i64,
    /// Shared time (us) at which `anchor_pos` was true.
    pub anchor_time: i64,
    /// Track position in seconds at `anchor_time`.
    pub anchor_pos: f64,
    /// Playback speed, 1.0 = original. (No key lock yet: pitch follows.)
    pub tempo: f64,
    /// Somebody has set the tempo, or the deck has been synced. A tempo
    /// fader that hasn't moved yet takes the deck to where it sits only
    /// while nobody has (see [`MidiEngine`](crate::mapping::MidiEngine)).
    #[serde(default)]
    pub tempo_set: bool,
    /// Temporary speed offset while a pitch-bend button is held (e.g. -0.04).
    pub bend: f64,
    pub cue_point: f64,
    /// True while CUE or a hot cue is held from a pause (CDJ-style
    /// preview): releasing it goes back to that point, paused.
    pub cue_preview: bool,
    /// While previewing: the hot cue being held (`None` = the CUE button).
    #[serde(default)]
    pub preview_slot: Option<u8>,
    pub hot_cues: [Option<f64>; HOT_CUES],
    pub volume: f32,
    /// [low, mid, high]; 0.5 = unity, 0 = kill.
    pub eq: [f32; 3],
    /// Channel trim (gain); 0.5 = unity.
    pub trim: f32,
    /// One-knob filter: 0.5 = off, below = low-pass, above = high-pass.
    pub filter: f32,
    /// True while the DJ's hand is on the jog platter (vinyl mode): the
    /// record is held, and jog movement moves the playhead directly.
    pub scratching: bool,
    /// The record was let go mid-spin: its speed at `anchor_time` (track
    /// seconds per second, negative = backwards). It runs on and slows down
    /// by itself (see [`crate::spin`]). `None`: it moves at the deck's speed.
    #[serde(default)]
    pub spin: Option<f64>,
    /// Where the track's beats and bars are (None: no steady beat found).
    pub grid: Option<BeatGrid>,
    /// SYNC on: the deck follows the master's tempo and beats, whichever
    /// deck that is (on the master itself: it follows the next one). Only a
    /// DJ turns it off ([`Action::Sync`]): it stays on through the track
    /// ending, a new master, a new track and an eject.
    pub synced: bool,
    /// Detected key: 0-11 major (C = 0), 12-23 minor; -1 unknown.
    pub key: i8,
    /// Key shift in semitones (pitch only, tempo unchanged).
    pub key_shift: i8,
    /// Key lock: tempo changes don't change pitch.
    pub key_lock: bool,
    /// Key sync (KEY SYNC, or MATCH KEY on screen): the key shift keeps the
    /// deck in the key its key target sounds in (see
    /// [`RoomState::key_target`]), until it's released. Always with key
    /// lock on.
    #[serde(default)]
    pub key_synced: bool,
    /// Loop in point (seconds), set by LOOP IN or a beat loop.
    #[serde(default)]
    pub loop_in: Option<f64>,
    /// Loop out point. None while a LOOP IN waits for LOOP OUT.
    #[serde(default)]
    pub loop_out: Option<f64>,
    /// Looping: on reaching `loop_out`, playback carries on from `loop_in`.
    /// While looping, the anchor is always before `loop_out`.
    #[serde(default)]
    pub looping: bool,
    /// The loop's length in beats, for loops made from the grid (beat loops,
    /// and halving or doubling them). None for loops set by hand.
    #[serde(default)]
    pub loop_beats: Option<f64>,
    /// A loop roll is held: the playhead goes round the roll, while the
    /// track runs on underneath (see [`Roll`]).
    #[serde(default)]
    pub roll: Option<Roll>,
    /// The channel's effects, after its fader and the crossfader.
    #[serde(default)]
    pub fx: FxBank,
    /// Bumped on every discontinuity (load, play, pause, jump). The renderer
    /// hard-syncs when it changes and smoothly chases otherwise.
    pub gen: u64,
    /// Peer id of whoever last touched this deck.
    pub last_touch: u64,
}

impl Default for DeckState {
    fn default() -> Self {
        Self {
            track: None,
            duration: 0.0,
            playing: false,
            started: 0,
            anchor_time: 0,
            anchor_pos: 0.0,
            tempo: 1.0,
            tempo_set: false,
            bend: 0.0,
            cue_point: 0.0,
            cue_preview: false,
            preview_slot: None,
            hot_cues: [None; HOT_CUES],
            volume: 1.0,
            eq: [0.5; 3],
            trim: 0.5,
            filter: 0.5,
            scratching: false,
            spin: None,
            grid: None,
            synced: false,
            key: -1,
            key_shift: 0,
            key_lock: true,
            key_synced: false,
            loop_in: None,
            loop_out: None,
            looping: false,
            loop_beats: None,
            roll: None,
            fx: FxBank::default(),
            gen: 0,
            last_touch: 0,
        }
    }
}

/// A loop roll (a slip loop): a beat loop that plays only while its pad is
/// held. The deck's playhead goes round it, and the track runs on
/// underneath at the deck's speed, so letting go carries on exactly where
/// the track would have been without the roll.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Roll {
    /// The size held, in beats (one of [`ROLLS`], or any size from the UI).
    pub beats: f64,
    /// The roll's loop, on the grid: `loop_in..loop_out` (seconds).
    pub loop_in: f64,
    pub loop_out: f64,
    /// Shared time (us) at which the track underneath was at `slip_pos`.
    pub slip_time: i64,
    /// Where the track underneath was at `slip_time` (seconds). It moves at
    /// the deck's play speed, and goes round the deck's ordinary loop if
    /// one is playing.
    pub slip_pos: f64,
}

impl DeckState {
    pub fn rate(&self) -> f64 {
        self.tempo * (1.0 + self.bend)
    }

    /// Track position (seconds) at shared time `t`. While looping, the
    /// playhead goes round the loop: it's still analytic, just wrapped.
    pub fn position_at(&self, t: i64) -> f64 {
        if self.track.is_none() {
            return 0.0;
        }
        let p = self.anchor_pos + self.motion(t).0;
        self.wrap(p).clamp(0.0, self.duration.max(0.0))
    }

    /// Where the track is at shared time `t`: while a loop roll is held,
    /// where it has got to underneath the roll (and where playback carries
    /// on when the roll ends); otherwise the playhead.
    pub fn slip_position_at(&self, t: i64) -> f64 {
        let Some(r) = self.roll else {
            return self.position_at(t);
        };
        if self.track.is_none() {
            return 0.0;
        }
        // Written like `motion`, so before the roll first goes round, the
        // track underneath and the playhead agree to the last bit.
        let dt = (t - r.slip_time) as f64 * 1e-6;
        let p = r.slip_pos + dt * self.rest_speed();
        wrap_in(self.ordinary_loop(), p).clamp(0.0, self.duration.max(0.0))
    }

    /// The speed the playhead moves at when nobody is holding the record:
    /// the play speed, or 0 when paused.
    fn rest_speed(&self) -> f64 {
        if self.playing {
            self.rate()
        } else {
            0.0
        }
    }

    /// From `anchor_time` to shared time `t`: how far the playhead has moved
    /// (before going round a loop), its speed at `t` (track seconds per
    /// second), and whether a record let go mid-spin is still running on.
    fn motion(&self, t: i64) -> (f64, f64, bool) {
        let dt = (t - self.anchor_time) as f64 * 1e-6;
        if self.scratching {
            return (0.0, 0.0, false);
        }
        let rest = self.rest_speed();
        match self.spin {
            Some(v) => spin::motion(v, rest, dt),
            None => (dt * rest, rest, false),
        }
    }

    /// How fast the playhead is moving at time `t`, in track seconds per
    /// second (negative = backwards).
    pub fn speed_at(&self, t: i64) -> f64 {
        self.motion(t).1
    }

    /// True while a record let go mid-spin is still running on at time `t`.
    pub fn spinning_at(&self, t: i64) -> bool {
        self.motion(t).2
    }

    /// Making sound at time `t`: the track is playing (holding CUE or a hot
    /// cue from a pause too), under the DJ's hand, rolling, or still
    /// spinning after being let go, and hasn't run off either end.
    pub fn sounding_at(&self, t: i64) -> bool {
        if self.track.is_none() {
            return false;
        }
        // A roll goes round on the grid even after the track underneath
        // has run out.
        if self.scratching || self.roll.is_some() {
            return true;
        }
        let (v, p) = (self.speed_at(t), self.position_at(t));
        (v > 0.0 && p < self.duration) || (v < 0.0 && p > 0.0)
    }

    /// Playing at time `t`, for the sync master: not a CUE or hot cue
    /// preview, and not run off the end of the track.
    fn live_at(&self, t: i64) -> bool {
        let ran_out = self.position_at(t) >= self.duration
            && !self.scratching
            && self.active_loop().is_none()
            && self.speed_at(t) > 0.0;
        self.playing && !self.cue_preview && !ran_out
    }

    /// The loop that's set, `(in, out)`, whether or not it's playing.
    pub fn loop_span(&self) -> Option<(f64, f64)> {
        match (self.loop_in, self.loop_out) {
            (Some(a), Some(b)) if b > a => Some((a, b)),
            _ => None,
        }
    }

    /// The loop the playhead is going round, `(in, out)`: a loop roll
    /// while one is held, otherwise the loop while looping.
    pub fn active_loop(&self) -> Option<(f64, f64)> {
        self.roll_span().or_else(|| self.ordinary_loop())
    }

    /// The loop roll being held, `(in, out)`.
    pub fn roll_span(&self) -> Option<(f64, f64)> {
        self.roll
            .map(|r| (r.loop_in, r.loop_out))
            .filter(|&(a, b)| b > a)
    }

    /// The ordinary loop while looping (under a roll, the track goes round
    /// it underneath).
    fn ordinary_loop(&self) -> Option<(f64, f64)> {
        self.loop_span().filter(|_| self.looping)
    }

    /// A position as heard while looping: at or past the loop out point, it
    /// has gone round the loop. Positions before the loop are left alone (a
    /// playhead there walks into the loop and gets caught).
    fn wrap(&self, p: f64) -> f64 {
        wrap_in(self.active_loop(), p)
    }

    /// Length of one beat (seconds) at `pos`, from the grid.
    fn beat_len_at(&self, pos: f64) -> f64 {
        self.grid
            .map(|g| 60.0 / g.bpm_at(pos))
            .unwrap_or(NO_GRID_BEAT)
    }

    /// The beat nearest `p` that's inside the track (`p` itself with no
    /// grid): where a quantized LOOP IN goes.
    fn snap_to_beat(&self, p: f64) -> f64 {
        let Some(g) = self.grid else { return p };
        let (before, after) = g.beats_around(p);
        let inside = |x: f64| (0.0..self.duration).contains(&x);
        if inside(after) && (after - p < p - before || !inside(before)) {
            after
        } else if inside(before) {
            before
        } else {
            p
        }
    }

    /// How much higher (as a frequency ratio) the deck sounds than the
    /// original recording.
    pub fn pitch_ratio(&self) -> f64 {
        self.pitch_at(self.rate())
    }

    /// The same, playing at speed `rate`.
    fn pitch_at(&self, rate: f64) -> f64 {
        let shift = 2f64.powf(self.key_shift as f64 / 12.0);
        if self.key_lock {
            shift
        } else {
            shift * rate
        }
    }

    /// The key the deck is sounding in right now (after key shift and, with
    /// key lock off, tempo), rounded to the nearest semitone. None if it
    /// isn't known, or with key lock off its tempo has stopped it.
    pub fn sounding_key(&self) -> Option<i8> {
        self.key_in(self.pitch_ratio())
    }

    /// The key the deck sounds in at its tempo: as
    /// [`DeckState::sounding_key`], leaving out a pitch bend or a nudge.
    /// What key sync and MATCH KEY match, so nudging a deck doesn't move
    /// the key of a deck that follows it.
    pub fn tempo_key(&self) -> Option<i8> {
        self.key_in(self.pitch_at(self.tempo))
    }

    /// The track's key, sounding `ratio` times higher.
    fn key_in(&self, ratio: f64) -> Option<i8> {
        if self.key < 0 || ratio <= 0.0 || !ratio.is_finite() {
            return None;
        }
        let semis = (12.0 * ratio.log2()).round() as i32;
        let pc = (self.key as i32 % 12 + semis).rem_euclid(12);
        Some((pc + if self.key >= 12 { 12 } else { 0 }) as i8)
    }

    /// The track's own BPM where the playhead is at time `t` (from the grid).
    pub fn bpm_at(&self, t: i64) -> Option<f64> {
        let g = self.grid.as_ref()?;
        self.track.map(|_| g.bpm_at(self.position_at(t)))
    }

    /// The deck's BPM at time `t`, as the tempo fader sets it (ignores nudges).
    pub fn effective_bpm_at(&self, t: i64) -> Option<f64> {
        self.bpm_at(t).map(|b| b * self.tempo)
    }

    /// Position within the beat (0..1) at time `t`, counting beats `mult`
    /// times as fast (0.5 = half time). Under a loop roll it's the track
    /// underneath that counts, since that's where the deck carries on.
    fn beat_phase(&self, mult: f64, t: i64) -> f64 {
        self.grid
            .map(|g| g.phase(self.slip_position_at(t), mult))
            .unwrap_or(0.0)
    }

    /// When (shared time) the playing deck will next reach a grid marker
    /// where the tempo changes, if that's within `horizon` us of `now`.
    pub fn next_tempo_change(&self, now: i64, horizon: i64) -> Option<i64> {
        let g = self.grid.as_ref()?;
        let rate = self.rate();
        if self.track.is_none()
            || !self.playing
            || self.scratching
            || self.spinning_at(now)
            || rate <= 1e-6
        {
            return None;
        }
        let pos = self.position_at(now);
        let m = g.markers();
        let here = m[g.section(pos)].bpm;
        // Going round a loop, the deck only reaches markers inside it, and
        // the tempo can also change where it jumps back to the loop in point.
        let (limit, back_to) = match self.active_loop() {
            Some((a, b)) if pos < b => (b, Some(a)),
            _ => (f64::INFINITY, None),
        };
        let at = match m
            .iter()
            .find(|x| x.pos > pos && x.pos < limit && x.bpm != here)
        {
            Some(next) => next.pos,
            None if back_to.is_some_and(|a| g.bpm_at(a) != here) => limit,
            None => return None,
        };
        let dt = ((at - pos) / rate * 1e6).ceil() as i64;
        (dt <= horizon).then_some(now + dt)
    }

    fn reanchor(&mut self, t: i64) {
        let (_, speed, spinning) = self.motion(t);
        let slip = self.slip_position_at(t);
        self.anchor_pos = self.position_at(t);
        self.anchor_time = t;
        // A spinning record keeps its momentum through whatever changed.
        self.spin = spinning.then_some(speed);
        // So does the track running on under a roll.
        if let Some(r) = &mut self.roll {
            r.slip_pos = slip;
            r.slip_time = t;
        }
    }

    /// A loop `beats` long on the grid around position `p` (from `p`, at
    /// 120 BPM, without a grid), moved up into the track if it would start
    /// before it and cut short at its end: `(in, out, whole)`, `whole` false
    /// if the end cut it short. None if that leaves less than [`MIN_LOOP`].
    fn grid_loop(&self, p: f64, beats: f64) -> Option<(f64, f64, bool)> {
        let (mut a, mut b) = match self.grid {
            Some(g) => g.beat_loop(p, beats),
            None => (p, p + beats * NO_GRID_BEAT),
        };
        if a < 0.0 {
            // Starts before the track: move it up to the first slice that
            // starts inside it.
            let step = (b - a) * beats.min(1.0) / beats;
            let shift = (-a / step).ceil() * step;
            a += shift;
            b += shift;
        }
        let end = b.min(self.duration);
        (end - a >= MIN_LOOP).then_some((a, end, end == b))
    }

    /// Let go of a loop roll: playback carries on from where the track has
    /// got to underneath. Seamless if the roll hasn't gone round yet.
    fn end_roll(&mut self, t: i64) {
        if self.roll.is_none() {
            return;
        }
        let heard = self.position_at(t);
        let p = self.slip_position_at(t);
        self.roll = None;
        self.anchor_pos = p;
        self.anchor_time = t;
        if (p - heard).abs() > 1e-6 || self.spin.is_some() {
            self.spin = None;
            self.gen += 1;
        }
    }

    fn clear_loop(&mut self) {
        self.loop_in = None;
        self.loop_out = None;
        self.looping = false;
        self.loop_beats = None;
    }

    /// Keep a looping deck's anchor inside its loop (anything that moved it
    /// to or past the out point has gone round the loop), and the track
    /// under a roll inside the ordinary loop.
    fn settle_loop(&mut self) {
        if self.looping && self.loop_span().is_none() {
            self.looping = false;
        }
        if self.roll.is_some() && self.roll_span().is_none() {
            self.roll = None;
        }
        self.anchor_pos = wrap_in(self.active_loop(), self.anchor_pos);
        let ordinary = self.ordinary_loop();
        if let Some(r) = &mut self.roll {
            r.slip_pos = wrap_in(ordinary, r.slip_pos);
        }
    }
}

/// Position `p` gone round loop `lp` (if at or past its out point).
fn wrap_in(lp: Option<(f64, f64)>, p: f64) -> f64 {
    match lp {
        Some((a, b)) if p >= b => a + (p - a).rem_euclid(b - a),
        _ => p,
    }
}

/// How the crossfader shares the volume between the decks, like the curve
/// switch on a club mixer. Part of the room, so both booths (and the
/// broadcast) hear the same mix. Gains: [`crate::render::xfader_gain`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum XfCurve {
    /// Straight fades: both decks at half volume (-6 dB) in the middle.
    Linear,
    /// Both decks at -3 dB in the middle, so a blend of two tracks stays
    /// about as loud as one.
    #[default]
    ConstantPower,
    /// Both decks at full volume in the middle; each only fades on the far
    /// half. A deck playing on its own stays at full volume.
    FullCentre,
    /// Both decks at full volume almost all the way across: a deck cuts in
    /// within the last few percent of travel.
    Scratch,
}

impl XfCurve {
    /// Smoothest to sharpest.
    pub const ALL: [XfCurve; 4] = [
        XfCurve::Linear,
        XfCurve::ConstantPower,
        XfCurve::FullCentre,
        XfCurve::Scratch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            XfCurve::Linear => "Linear",
            XfCurve::ConstantPower => "Constant power",
            XfCurve::FullCentre => "Full centre",
            XfCurve::Scratch => "Scratch",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            XfCurve::Linear => {
                "Each deck fades evenly across the whole travel. In the middle both are at half volume (−6 dB): long, gentle blends."
            }
            XfCurve::ConstantPower => {
                "Both decks at −3 dB in the middle, so a blend of two tracks stays about as loud as one. A deck playing on its own gets quieter in the middle."
            }
            XfCurve::FullCentre => {
                "Both decks at full volume in the middle; each fades out only on the far half. A deck playing on its own stays at full volume until the fader passes the middle."
            }
            XfCurve::Scratch => {
                "Both decks at full volume almost all the way across. A deck cuts in within the last 3% of travel, for cuts and scratching."
            }
        }
    }
}

/// Which side of the crossfader a channel is on, like the assign switch
/// under each channel of a club mixer. Part of the room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum XfSide {
    /// The crossfader's left: full with the crossfader at A.
    A,
    /// Not on the crossfader: only the channel fader sets its level.
    Thru,
    /// The crossfader's right.
    B,
}

impl XfSide {
    /// Left to right, as on a mixer's switch.
    pub const ALL: [XfSide; 3] = [XfSide::A, XfSide::Thru, XfSide::B];

    /// Decks A and C start on the left, B and D on the right.
    pub fn default_for(deck: usize) -> Self {
        if deck.is_multiple_of(2) {
            XfSide::A
        } else {
            XfSide::B
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            XfSide::A => "A",
            XfSide::Thru => "THRU",
            XfSide::B => "B",
        }
    }
}

fn default_xf_assign() -> [XfSide; DECKS] {
    std::array::from_fn(XfSide::default_for)
}

/// What every channel's filter knob works, like the Sweep FX buttons on a
/// Denon SC Live 4: one for the whole mixer, part of the room (see
/// [`RoomState::sweep_fx`]). The effects sit in the channel, where the
/// filter is, before the fader (see `sweep.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SweepFx {
    /// The filter: low-pass to the left, high-pass to the right.
    Filter,
    /// An echo on top of the sound: shorter to the left, longer to the
    /// right, with more repeats the further it turns.
    Echo,
    /// Noise on top of the sound: pink to the left, white to the right.
    Noise,
    /// The sound fades into its own echo: 1 beat to the left, ½ beat to the
    /// right. All the way, only the echo is left.
    WashOut,
}

impl SweepFx {
    /// In the order the buttons are, left to right.
    pub const ALL: [SweepFx; 4] = [
        SweepFx::Filter,
        SweepFx::Echo,
        SweepFx::Noise,
        SweepFx::WashOut,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SweepFx::Filter => "FILTER",
            SweepFx::Echo => "ECHO",
            SweepFx::Noise => "NOISE",
            SweepFx::WashOut => "WASH OUT",
        }
    }

    /// Six letters at most, for narrow places.
    pub fn short(self) -> &'static str {
        match self {
            SweepFx::Filter => "FILTER",
            SweepFx::Echo => "ECHO",
            SweepFx::Noise => "NOISE",
            SweepFx::WashOut => "WASH",
        }
    }

    /// What turning the knob does.
    pub fn about(self) -> &'static str {
        match self {
            SweepFx::Filter => "Left: low-pass. Right: high-pass. All the way, the channel is silent.",
            SweepFx::Echo => {
                "Echo: left, shorter (½ to ¼ beat); right, longer (½ to 1 beat). The further it turns, the louder the echo and the more it repeats. Back in the middle, the echo rings out."
            }
            SweepFx::Noise => {
                "Noise: left, pink (deeper); right, white (brighter). The further it turns, the louder, but always well under the music. Only while the deck plays."
            }
            SweepFx::WashOut => {
                "Wash out: the track fades into its own echo, 1 beat to the left, ½ beat to the right. All the way, only the echo is left. Back in the middle, the echo rings out."
            }
        }
    }
}

/// A new room's sweep FX: the filter, so the knobs do what they always did.
fn default_sweep_fx() -> Option<SweepFx> {
    Some(SweepFx::Filter)
}

/// Effect slots in a deck's bank. They run in series, 1 → 2 → 3.
pub const FX_SLOTS: usize = 3;
/// What a bank's BEATS steps through, in beats: 1/16 to 32, with ¾ (the
/// classic echo time, which Pioneer mixers and the DDJ-FLX6 step through).
pub const FX_BEATS: [f64; 11] = [
    0.0625, 0.125, 0.25, 0.5, 0.75, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0,
];
/// A new bank's BEATS: 1 beat.
pub const FX_BEATS_DEFAULT: u8 = 5;

/// An effect a slot can hold (see `fx.rs` for what each does).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FxKind {
    Echo,
    Reverb,
    Phaser,
}

impl FxKind {
    /// In the order a slot's effect menu lists them.
    pub const ALL: [FxKind; 3] = [FxKind::Echo, FxKind::Reverb, FxKind::Phaser];

    pub fn label(self) -> &'static str {
        match self {
            FxKind::Echo => "ECHO",
            FxKind::Reverb => "REVERB",
            FxKind::Phaser => "PHASER",
        }
    }

    /// Four letters, for narrow places.
    pub fn short(self) -> &'static str {
        match self {
            FxKind::Echo => "ECHO",
            FxKind::Reverb => "VERB",
            FxKind::Phaser => "PHSR",
        }
    }

    /// What it does, and what DEPTH and BEATS do for it.
    pub fn about(self) -> &'static str {
        match self {
            FxKind::Echo => {
                "Echo: the sound repeats every BEATS, each repeat quieter and duller. DEPTH sets how loud the echoes are and how long they go on. Switched off, the echoes ring out; depth down silences them at once."
            }
            FxKind::Reverb => {
                "Reverb: a room round the sound. Up to half DEPTH it adds reverb under the sound; past half the sound itself fades, to reverb alone. BEATS sets how long it rings (60 dB in twice BEATS). Switched off, the tail rings out."
            }
            FxKind::Phaser => {
                "Phaser: notches that sweep up and back once every BEATS, locked to the beatgrid. DEPTH sets how deep they cut."
            }
        }
    }

    /// The next effect in [`FxKind::ALL`], round to the first.
    pub fn next(self) -> FxKind {
        let i = FxKind::ALL.iter().position(|&k| k == self).unwrap_or(0);
        FxKind::ALL[(i + 1) % FxKind::ALL.len()]
    }
}

/// One effect slot of a deck's bank.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxSlot {
    pub kind: FxKind,
    pub on: bool,
    /// 0..1: what it means is the effect's own (see `fx.rs`).
    pub depth: f32,
    /// Shared time (us) the slot was last switched on or changed effect: a
    /// starting point every booth agrees on, for effects that need one (a
    /// phaser on a track with no beatgrid).
    pub since: i64,
}

/// A deck's effects: three slots in series and one BEATS value, which sets
/// each effect's time from the deck's own BPM. Part of the room, like the
/// EQ, so every booth and the broadcast hear the same effects. It belongs
/// to the channel: loading or ejecting a track leaves it alone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxBank {
    pub slots: [FxSlot; FX_SLOTS],
    /// An index into [`FX_BEATS`]. An index rather than a float, so it
    /// survives JSON exactly (floats without `float_roundtrip` don't).
    pub beats: u8,
}

impl Default for FxBank {
    /// Echo, reverb and phaser, all off at half depth, BEATS 1.
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|i| FxSlot {
                kind: FxKind::ALL[i % FxKind::ALL.len()],
                on: false,
                depth: 0.5,
                since: 0,
            }),
            beats: FX_BEATS_DEFAULT,
        }
    }
}

impl FxBank {
    /// The bank's BEATS, in beats.
    pub fn beats(&self) -> f64 {
        FX_BEATS[(self.beats as usize).min(FX_BEATS.len() - 1)]
    }

    /// Any slot switched on.
    pub fn any_on(&self) -> bool {
        self.slots.iter().any(|s| s.on)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomState {
    pub decks: [DeckState; DECKS],
    /// 0 = full left (decks on side A), 1 = full right (side B).
    pub crossfader: f32,
    pub xf_touch: u64,
    #[serde(default)]
    pub xf_curve: XfCurve,
    /// Which side of the crossfader each channel is on.
    #[serde(default = "default_xf_assign")]
    pub xf_assign: [XfSide; DECKS],
    /// The sync master: the deck that SYNC on another deck matches, and that
    /// the synced decks follow. The first deck to play becomes it (see
    /// `settle_master`), and [`Action::Master`] moves it. None until then.
    #[serde(default)]
    pub master: Option<u8>,
    /// A DJ made the master with [`Action::Master`] while it stood still: it
    /// stays the master until it has played, whatever else starts.
    #[serde(default)]
    pub master_picked: bool,
    /// What every channel's filter knob works (None: sweep FX are off, and
    /// the knobs do nothing). The filter until [`Action::SweepFx`] says
    /// otherwise.
    #[serde(default = "default_sweep_fx")]
    pub sweep_fx: Option<SweepFx>,
}

impl Default for RoomState {
    fn default() -> Self {
        Self {
            decks: [DeckState::default(); DECKS],
            crossfader: 0.5,
            xf_touch: 0,
            xf_curve: XfCurve::default(),
            xf_assign: default_xf_assign(),
            master: None,
            master_picked: false,
            sweep_fx: default_sweep_fx(),
        }
    }
}

/// Everything a DJ can do to the shared room. Deterministic: applying the
/// same actions in the same order gives bit-identical state on any machine.
///
/// Not `Copy`: beatgrids are boxed so the common, tiny events stay small.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "a")]
pub enum Action {
    /// Put a track on the deck, paused at `cue`. Dropped if the deck can be
    /// heard in the master at that moment (see
    /// [`RoomState::audible_in_master`]): nobody loads over music the room
    /// is hearing.
    Load {
        deck: u8,
        track: TrackId,
        duration: f64,
        cue: f64,
        /// The loader's beatgrid, so every booth uses the same one.
        #[serde(default)]
        grid: Option<Box<BeatGrid>>,
        /// Detected key (see [`DeckState::key`]), -1 unknown.
        #[serde(default = "no_key")]
        key: i8,
        /// The loading booth's saved hot cues for this track, so every booth
        /// starts with the same ones. Boxed, and left out when there are
        /// none, so the common load stays small.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hot_cues: Option<Box<[Option<f64>; HOT_CUES]>>,
    },
    /// Replace the beatgrid of `track` (ignored if the deck has moved on to
    /// another track). None: no beat.
    SetGrid {
        deck: u8,
        track: TrackId,
        grid: Option<Box<BeatGrid>>,
    },
    /// The deck has just reached a grid marker where the tempo changes: if
    /// it's synced, re-match the tempos so the beats stay locked. Scheduled
    /// by a booth for the exact moment. Also sent when the sync master has
    /// run out and another deck is playing: like any event, it hands over.
    Relock {
        deck: u8,
    },
    /// Key lock on/off.
    KeyLock {
        deck: u8,
        on: bool,
    },
    /// Shift the key by this many semitones from the original. On a deck
    /// that's key synced, it ends key sync: the hand wins.
    KeyShift {
        deck: u8,
        semitones: i8,
    },
    /// KEY SYNC on: the deck's key shift matches its key target (see
    /// [`RoomState::key_target`]), with key lock on, and keeps matching it
    /// (see `settle_keys`). Does nothing if there's nothing to match. Off:
    /// key sync ends and the deck goes back to its track's own key (key
    /// shift 0); key lock stays as it is.
    KeySync {
        deck: u8,
        on: bool,
    },
    /// SYNC on: match the sync master's tempo and beat phase (see
    /// [`RoomState::sync_target`]). Both decks are synced from then on, and
    /// the synced decks' tempos stay locked together. On the master that
    /// synced decks follow, its SYNC comes on and nothing moves. SYNC off:
    /// the deck goes back to its track's own BPM (tempo 1.0), where its
    /// playhead is. Nothing but this turns a deck's SYNC off.
    Sync {
        deck: u8,
        on: bool,
    },
    /// MASTER: the deck becomes the sync master. If others are synced and
    /// it isn't, it joins them, and they match its tempo and beats.
    Master {
        deck: u8,
    },
    /// Take the track off the deck, leaving it empty and its mixer channel
    /// as it is. Dropped, like [`Action::Load`], if the deck can be heard in
    /// the master at that moment; on an empty deck it does nothing.
    Eject {
        deck: u8,
    },
    Play {
        deck: u8,
    },
    Pause {
        deck: u8,
    },
    CueDown {
        deck: u8,
    },
    CueUp {
        deck: u8,
    },
    /// Jump to the hot cue and play; if the slot is empty, set it here.
    /// Pressed while paused, it plays only while held (see [`Action::HotCueUp`]).
    HotCue {
        deck: u8,
        slot: u8,
    },
    /// Hot cue released. Ends a preview started from a pause: back to the
    /// hot cue, paused.
    HotCueUp {
        deck: u8,
        slot: u8,
    },
    ClearHotCue {
        deck: u8,
        slot: u8,
    },
    /// Put hot cue `slot` at `pos` (clamped to the track), replacing
    /// whatever was there, without jumping: the Drop Matcher's markers.
    /// Ignored if the deck has moved on to another track.
    SetHotCue {
        deck: u8,
        track: TrackId,
        slot: u8,
        pos: f64,
    },
    /// LOOP IN: a loop starts at the playhead, and LOOP OUT ends it. While
    /// looping, it moves the start of the loop to the playhead instead.
    /// `quantize` (the pressing DJ's setting): on the nearest beat instead,
    /// on a track with a beatgrid.
    LoopIn {
        deck: u8,
        #[serde(default)]
        quantize: bool,
    },
    /// LOOP OUT: the loop ends at the playhead, and playback goes back to
    /// the loop in point and loops. While looping, it moves the end here.
    /// `quantize`: on a track with a beatgrid, the loop is the length from
    /// [`quantized_loop_beats`] instead (1 bar, ½ bar, 2 bars …), and a
    /// playhead already past the end has gone round the loop.
    LoopOut {
        deck: u8,
        #[serde(default)]
        quantize: bool,
    },
    /// RELOOP/EXIT: while looping, leave the loop (playback carries on
    /// through it). Otherwise jump back to the loop in point and loop again.
    Reloop {
        deck: u8,
    },
    /// A loop `beats` long, on the grid around the playhead. While a loop
    /// of the same size plays, it leaves the loop instead. A different size
    /// resizes the playing loop from its in point.
    BeatLoop {
        deck: u8,
        beats: f64,
    },
    /// Halve the loop, keeping its in point.
    LoopHalve {
        deck: u8,
    },
    /// Double the loop, keeping its in point.
    LoopDouble {
        deck: u8,
    },
    /// A loop roll pad pressed (`on`) or let go. While held, `beats` beats
    /// loop on the grid from the beat the playhead is in (like a beat loop),
    /// and the track runs on underneath; letting go carries on where the
    /// track has got to. Another size while one is held switches to it,
    /// from the same in point, staying in step with the track underneath.
    /// Only on a playing deck. Letting go of a size that isn't the one
    /// rolling does nothing.
    Roll {
        deck: u8,
        beats: f64,
        on: bool,
    },
    Seek {
        deck: u8,
        pos: f64,
    },
    Tempo {
        deck: u8,
        tempo: f64,
    },
    Bend {
        deck: u8,
        bend: f64,
    },
    /// Shift the playhead by `delta` seconds (jog wheel). The renderer turns
    /// small shifts into a smooth speed change rather than a jump.
    Nudge {
        deck: u8,
        delta: f64,
    },
    Volume {
        deck: u8,
        v: f32,
    },
    Eq {
        deck: u8,
        band: u8,
        v: f32,
    },
    Trim {
        deck: u8,
        v: f32,
    },
    Filter {
        deck: u8,
        v: f32,
    },
    /// What every channel's filter knob works, for the whole mixer (None:
    /// off, the knobs do nothing). A value, not a toggle, so late and
    /// reordered moves come out the same everywhere. An echo that was
    /// going rings out.
    SweepFx {
        kind: Option<SweepFx>,
    },
    /// Put the channel on a side of the crossfader, or through it.
    XfAssign {
        deck: u8,
        side: XfSide,
    },
    /// Hand on / off the jog platter (vinyl mode). On letting go, `spin` is
    /// how fast the hand was moving the record (track seconds per second,
    /// negative = backwards): fast enough, and the record spins on by itself.
    JogTouch {
        deck: u8,
        down: bool,
        #[serde(default)]
        spin: f32,
    },
    Crossfader {
        v: f32,
    },
    /// The crossfader's curve, for the whole room.
    CrossfaderCurve {
        curve: XfCurve,
    },
    /// Switch an effect slot on or off. A value, not a toggle, so late and
    /// reordered moves come out the same everywhere. Switched off, the
    /// effect's tail rings out.
    FxOn {
        deck: u8,
        slot: u8,
        on: bool,
    },
    /// An effect slot's depth (0..1).
    FxDepth {
        deck: u8,
        slot: u8,
        v: f32,
    },
    /// The effect in a slot. A slot that's on switches effect at once, and
    /// the old one rings out.
    FxSelect {
        deck: u8,
        slot: u8,
        kind: FxKind,
    },
    /// The bank's BEATS: an index into [`FX_BEATS`].
    FxBeats {
        deck: u8,
        beats: u8,
    },
}

impl Action {
    pub fn deck(&self) -> Option<usize> {
        use Action::*;
        match *self {
            Load { deck, .. }
            | SetGrid { deck, .. }
            | Relock { deck }
            | Eject { deck }
            | Play { deck }
            | Pause { deck }
            | CueDown { deck }
            | CueUp { deck }
            | HotCue { deck, .. }
            | HotCueUp { deck, .. }
            | ClearHotCue { deck, .. }
            | SetHotCue { deck, .. }
            | LoopIn { deck, .. }
            | LoopOut { deck, .. }
            | Reloop { deck }
            | BeatLoop { deck, .. }
            | LoopHalve { deck }
            | LoopDouble { deck }
            | Roll { deck, .. }
            | Seek { deck, .. }
            | Tempo { deck, .. }
            | Bend { deck, .. }
            | Nudge { deck, .. }
            | Volume { deck, .. }
            | Eq { deck, .. }
            | Trim { deck, .. }
            | Filter { deck, .. }
            | XfAssign { deck, .. }
            | JogTouch { deck, .. }
            | Sync { deck, .. }
            | Master { deck }
            | KeyLock { deck, .. }
            | KeyShift { deck, .. }
            | KeySync { deck, .. }
            | FxOn { deck, .. }
            | FxDepth { deck, .. }
            | FxSelect { deck, .. }
            | FxBeats { deck, .. } => Some(deck as usize),
            SweepFx { .. } | Crossfader { .. } | CrossfaderCurve { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Shared time (us) at which the action happened.
    pub time: i64,
    /// Peer id of the DJ who did it.
    pub origin: u64,
    /// Per-origin sequence number; (origin, seq) identifies an event.
    pub seq: u64,
    pub action: Action,
}

impl Event {
    /// Total order used everywhere, so ties resolve identically on every peer.
    pub fn key(&self) -> (i64, u64, u64) {
        (self.time, self.origin, self.seq)
    }
}

impl RoomState {
    pub fn apply(&mut self, ev: &Event) {
        // The master may have run out since the last event.
        self.settle_master(ev.time);
        let loads = match ev.action {
            Action::Load { deck, .. } => {
                Some(deck as usize).filter(|&d| d < DECKS && !self.audible_in_master(d, ev.time))
            }
            _ => None,
        };
        self.apply_event(ev);
        for d in &mut self.decks {
            d.settle_loop();
        }
        self.settle_master(ev.time);
        if let Some(d) = loads {
            // A synced deck keeps SYNC through a new track and takes the
            // master's tempo, in the half or double time nearest the track's
            // own BPM, as SYNC pressed now would (it starts on the beat when
            // it plays). Only now: if it was the master, there's a new one.
            // Until the track has a beatgrid, it plays at its own BPM.
            if self.decks[d].synced && self.master_deck() != Some(d) {
                self.decks[d].tempo = 1.0;
            }
            self.relock(d, ev.time);
        }
        self.settle_keys();
    }

    /// The decks other than `x`, in the order `x` looks at them: its partner
    /// across the crossfader first (A and B, C and D), then the rest.
    fn others(x: usize) -> impl Iterator<Item = usize> {
        let partner = x ^ 1;
        std::iter::once(partner)
            .filter(|&p| p < DECKS)
            .chain((0..DECKS).filter(move |&d| d != x && d != partner))
    }

    /// The sync master, if there is one and it has a track with a beatgrid.
    pub fn master_deck(&self) -> Option<usize> {
        self.master
            .map(usize::from)
            .filter(|&m| m < DECKS && has_beat(&self.decks[m]))
    }

    /// The deck that deck `x` syncs to: the master. Before anything has
    /// played there's none, and it's another deck with a beatgrid, the one
    /// across the crossfader first. The master syncs to nobody.
    pub fn sync_target(&self, x: usize) -> Option<usize> {
        match self.master_deck() {
            Some(m) => Some(m).filter(|&m| m != x),
            None => Self::others(x).find(|&y| has_beat(&self.decks[y])),
        }
    }

    /// SYNC can lock deck `x`: it has a beatgrid, and a deck to sync to.
    pub fn can_sync(&self, x: usize) -> bool {
        has_beat(&self.decks[x]) && self.sync_target(x).is_some()
    }

    /// MASTER can make deck `x` the sync master: it has a beatgrid.
    pub fn can_lead(&self, x: usize) -> bool {
        has_beat(&self.decks[x])
    }

    /// Deck `x` is the master, and some other deck follows it (SYNC on).
    pub fn leads(&self, x: usize) -> bool {
        self.master_deck() == Some(x) && (0..DECKS).any(|d| d != x && self.decks[d].synced)
    }

    /// Deck `x`'s tempo moves with the synced decks': it's synced, or it's
    /// the master they follow, its own SYNC on or not.
    pub fn in_sync_group(&self, x: usize) -> bool {
        self.decks[x].synced || self.leads(x)
    }

    /// The deck that key sync (MATCH KEY) on deck `x` matches: the sync
    /// master, synced to it or not. With no master, the deck `x` is mixed
    /// against (see [`RoomState::mix_partner`]). The master matches nobody.
    pub fn key_target(&self, x: usize) -> Option<usize> {
        self.mix_partner(x)
            .filter(|_| self.master_deck() != Some(x))
    }

    /// The key shift key sync gives deck `x`, to sound in its target's key
    /// as it sounds now at its tempo (see [`DeckState::tempo_key`]), or that
    /// key's relative major/minor. None if there's no target, or either
    /// deck's key isn't known.
    pub fn key_match(&self, x: usize) -> Option<i8> {
        let to = self.decks[self.key_target(x)?].tempo_key()?;
        let d = &self.decks[x];
        (d.track.is_some() && d.key >= 0).then(|| crate::keys::match_shift(d.key, to))
    }

    /// The deck `x` is being mixed against, for comparing keys: the sync
    /// master, otherwise (`x` is the master, or there's none) a deck that's
    /// playing (its partner across the crossfader first), otherwise any
    /// deck with a track.
    pub fn mix_partner(&self, x: usize) -> Option<usize> {
        let d = &self.decks;
        self.master_deck()
            .filter(|&m| m != x)
            .or_else(|| Self::others(x).find(|&y| d[y].track.is_some() && d[y].playing))
            .or_else(|| Self::others(x).find(|&y| d[y].track.is_some()))
    }

    /// Deck `x` is making sound at time `t` (see [`DeckState::sounding_at`])
    /// and can be heard in the master: louder there than
    /// [`render::SILENT_GAIN`](crate::render::SILENT_GAIN), −40 dB, by
    /// [`render::master_gain`](crate::render::master_gain). The channel
    /// fader at about 10% or below, the crossfader at the far end from the
    /// deck, or the filter turned all the way (while the knobs work the
    /// filter), each make it silent. The headphone cue doesn't count. A track can't be loaded onto a deck that's
    /// audible, nor ejected from it.
    pub fn audible_in_master(&self, x: usize, t: i64) -> bool {
        x < DECKS
            && self.decks[x].sounding_at(t)
            && crate::render::master_gain(self, x) > crate::render::SILENT_GAIN
    }

    /// Why a track can't be loaded onto deck `x` at time `t`, to tell the
    /// DJ, or None if it can be.
    pub fn load_refusal(&self, x: usize, t: i64) -> Option<String> {
        self.audible_in_master(x, t).then(|| {
            format!(
                "Deck {} is playing: pause it or pull its fader down to load onto it.",
                deck_letter(x)
            )
        })
    }

    /// The same for ejecting deck `x`'s track.
    pub fn eject_refusal(&self, x: usize, t: i64) -> Option<String> {
        self.audible_in_master(x, t).then(|| {
            format!(
                "Deck {} is playing: pause it or pull its fader down to eject it.",
                deck_letter(x)
            )
        })
    }

    /// Of the decks with a beatgrid that are playing at time `t`, the one
    /// that has been playing longest (the first of any started at the same
    /// moment): among the synced ones only, or all; never deck `not`.
    fn longest_playing(&self, t: i64, synced: bool, not: Option<usize>) -> Option<usize> {
        (0..DECKS)
            .filter(|&d| {
                let st = &self.decks[d];
                Some(d) != not && has_beat(st) && st.live_at(t) && (st.synced || !synced)
            })
            .min_by_key(|&d| self.decks[d].started)
    }

    /// Keep the master sensible, before every event (the master may have
    /// run out since the last one) and after it.
    ///
    /// - With no master, the deck that's playing becomes it. A CUE or hot
    ///   cue preview isn't playing: it neither takes nor keeps the master.
    /// - A master that stops, runs out or loses its track or beatgrid hands
    ///   over to a synced deck that's playing, otherwise to any that is (the
    ///   one playing longest), so the deck you're hearing leads. With nothing
    ///   else playing it stays, until another deck starts. A deck that was
    ///   made the master while it stood still stays until it has played (see
    ///   [`RoomState::master_picked`]).
    /// - Nothing here turns SYNC off: every synced deck follows whichever
    ///   deck is the master, the old master too if its SYNC is on, until a
    ///   DJ turns it off. A new master that isn't synced (none of the synced
    ///   decks was playing) gives them its tempo.
    fn settle_master(&mut self, t: i64) {
        for d in &mut self.decks {
            d.tempo_set |= d.synced;
        }
        let current = self.master_deck();
        if current.is_some_and(|m| self.decks[m].live_at(t)) {
            self.master_picked = false;
        } else if current.is_none() || !self.master_picked {
            self.hand_over(current, t);
        }
    }

    /// Pass the master on from deck `from`, which isn't playing (None: it
    /// lost its track, or there was no master). See `settle_master`.
    fn hand_over(&mut self, from: Option<usize>, t: i64) {
        let next = self
            .longest_playing(t, true, None)
            .or_else(|| self.longest_playing(t, false, None));
        if next.is_none() && from.is_some() {
            return;
        }
        let synced = || (0..DECKS).find(|&d| self.decks[d].synced && has_beat(&self.decks[d]));
        let master = next.or_else(synced);
        self.master = master.map(|d| d as u8);
        self.master_picked = false;
        if let Some(m) = master.filter(|&m| !self.decks[m].synced) {
            // None of the synced decks is playing, or it would lead: they
            // take the new master's tempo, where nobody hears it.
            self.relock(m, t);
        }
    }

    /// The master isn't playing at time `t` and somebody else is (it ran
    /// out): any event hands it over (see `settle_master`).
    pub fn master_due(&self, t: i64) -> bool {
        let mut s = *self;
        s.settle_master(t);
        s.master != self.master
    }

    fn apply_event(&mut self, ev: &Event) {
        let t = ev.time;
        if let Action::Crossfader { v } = ev.action {
            self.crossfader = v.clamp(0.0, 1.0);
            self.xf_touch = ev.origin;
            return;
        }
        if let Action::CrossfaderCurve { curve } = ev.action {
            self.xf_curve = curve;
            return;
        }
        if let Action::SweepFx { kind } = ev.action {
            self.sweep_fx = kind;
            return;
        }
        let Some(deck) = ev.action.deck() else { return };
        if deck >= DECKS {
            return;
        }
        let eject = matches!(ev.action, Action::Eject { .. });
        if (eject || matches!(ev.action, Action::Load { .. })) && self.audible_in_master(deck, t) {
            // Never over music the room can hear (nor is it ejected),
            // whichever booth did it and however it raced the faders: the
            // deck carries on as it was.
            return;
        }
        if eject && self.decks[deck].track.is_none() {
            return;
        }
        if let Action::XfAssign { side, .. } = ev.action {
            self.decks[deck].last_touch = ev.origin;
            self.xf_assign[deck] = side;
            return;
        }
        if let Action::Sync { on, .. } = ev.action {
            self.decks[deck].last_touch = ev.origin;
            if on {
                self.sync_on(deck, t);
            } else if self.decks[deck].synced {
                self.sync_off(deck, t);
            }
            return;
        }
        if let Action::Master { .. } = ev.action {
            self.decks[deck].last_touch = ev.origin;
            self.lead(deck, t);
            return;
        }
        if let Action::KeySync { on, .. } = ev.action {
            self.decks[deck].last_touch = ev.origin;
            if on {
                self.key_sync_on(deck, t);
            } else {
                let d = &mut self.decks[deck];
                d.key_synced = false;
                d.key_shift = 0;
            }
            return;
        }
        if let Action::Relock { .. } = ev.action {
            // Automatic, so it doesn't count as anyone touching the deck.
            self.relock(deck, t);
            return;
        }
        if matches!(ev.action, Action::Load { .. } | Action::Eject { .. })
            && self.master == Some(deck as u8)
        {
            // A new track on the master: it gives up the master (a deck
            // that's playing takes over, see `settle_master`).
            self.master = None;
        }
        let was_playing = self.decks[deck].playing;
        let was_looping = self.decks[deck].looping;
        // A jump, PAUSE or any loop control lets go of a loop roll first.
        let lets_go = lets_go_of_roll(&ev.action, &self.decks[deck]);
        // Moves the playhead to somewhere chosen (a cue, a seek): if that's
        // outside a playing loop, the loop ends.
        let lands = matches!(
            ev.action,
            Action::Seek { .. }
                | Action::HotCue { .. }
                | Action::HotCueUp { .. }
                | Action::CueDown { .. }
                | Action::CueUp { .. }
        );
        let jumps = lands
            || lets_go
            || matches!(
                ev.action,
                Action::Nudge { .. }
                    | Action::JogTouch { .. }
                    | Action::LoopOut { .. }
                    | Action::Reloop { .. }
                    | Action::BeatLoop { .. }
                    | Action::LoopHalve { .. }
                    | Action::Roll { .. }
            );
        let bpm_before = if jumps {
            self.decks[deck].bpm_at(t)
        } else {
            None
        };
        if lets_go {
            self.decks[deck].end_roll(t);
        }
        self.apply_deck(deck, ev);
        if lands {
            let d = &mut self.decks[deck];
            if let Some((a, b)) = d.active_loop() {
                if d.anchor_pos < a || d.anchor_pos >= b {
                    d.looping = false;
                }
            }
        }
        // Settle the loop now, so the BPM check below sees where it lands.
        self.decks[deck].settle_loop();
        match ev.action {
            Action::Tempo { .. } => self.follow_tempo(deck, t),
            Action::Play { .. } if !was_playing && self.decks[deck].synced => {
                // Starting a synced deck: start it on the beat.
                self.rephase(deck, t);
            }
            // Leaving a loop shorter than a beat (or not on the beat) can
            // leave a synced deck between beats: put it back on the beat.
            Action::Reloop { .. } | Action::BeatLoop { .. }
                if was_looping
                    && !self.decks[deck].looping
                    && self.decks[deck].synced
                    && self.decks[deck].playing =>
            {
                self.rephase(deck, t);
            }
            // The deck's own BPM may have changed under a sync lock.
            Action::SetGrid { .. } => self.relock(deck, t),
            _ if jumps && self.decks[deck].bpm_at(t) != bpm_before => self.relock(deck, t),
            _ => {}
        }
    }

    /// SYNC on deck `x`: match the master, and be synced with it. On the
    /// master that synced decks follow, it's synced too from now on (it
    /// follows the next master), and nothing moves.
    fn sync_on(&mut self, x: usize, t: i64) {
        if self.leads(x) {
            self.decks[x].synced = true;
            return;
        }
        let Some(y) = self.sync_target(x) else { return };
        if !self.sync_deck(x, y, t, true) {
            return;
        }
        self.decks[x].synced = true;
        self.decks[y].synced = true;
        if self.master_deck().is_none() {
            // Nothing has played yet: the first deck synced to leads.
            self.master = Some(y as u8);
        }
    }

    /// SYNC off on synced deck `x`: back to its track's own BPM, where its
    /// playhead is. Only `x`: the other synced decks stay synced. If it was
    /// the master, another synced deck leads them from now on, one that's
    /// playing first. But if `x` is the only one playing, it's the one the
    /// room hears: it stays the master, and the synced decks, which were
    /// waiting for it, take its new tempo.
    fn sync_off(&mut self, x: usize, t: i64) {
        let d = &mut self.decks[x];
        d.synced = false;
        d.reanchor(t);
        d.tempo = 1.0;
        if self.master != Some(x as u8) {
            return;
        }
        let synced = |d: &DeckState| d.synced && has_beat(d);
        let next = match self.longest_playing(t, true, None) {
            None if !self.decks[x].live_at(t) => (0..DECKS).find(|&d| synced(&self.decks[d])),
            playing => playing,
        };
        match next {
            Some(n) => {
                self.master = Some(n as u8);
                self.master_picked = false;
            }
            None => self.relock(x, t),
        }
    }

    /// MASTER on deck `x`: it's the sync master from now on. If others are
    /// synced and it isn't, it joins them and they match it. Decks already
    /// locked to it are left as they are.
    fn lead(&mut self, x: usize, t: i64) {
        if !self.can_lead(x) || self.master == Some(x as u8) {
            return;
        }
        self.master = Some(x as u8);
        // Unless it's playing (see `settle_master`).
        self.master_picked = true;
        if self.decks[x].synced {
            return;
        }
        for d in 0..DECKS {
            if d != x && self.decks[d].synced && self.sync_deck(d, x, t, true) {
                self.decks[x].synced = true;
            }
        }
    }

    /// KEY SYNC on deck `x`: key lock on, and the key its target sounds in,
    /// from now on. With nothing to match it does nothing.
    fn key_sync_on(&mut self, x: usize, t: i64) {
        let Some(shift) = self.key_match(x) else {
            return;
        };
        let d = &mut self.decks[x];
        if !d.key_lock {
            d.reanchor(t);
            d.key_lock = true;
        }
        d.key_shift = shift;
        d.key_synced = true;
    }

    /// Keep the key-synced decks in their targets' keys, after every event:
    /// whatever changed the key a target sounds in (a new master, a new
    /// track, its key shift, key lock or tempo), they match it again.
    ///
    /// - The master has nothing to follow: made the master, a deck's key
    ///   sync ends, and it keeps its key.
    /// - A deck whose target goes away keeps its key, and stays synced
    ///   until there's one to match again.
    /// - Each deck is matched after the deck it follows, so a chain settles
    ///   at once. Decks that follow each other round in a ring keep their
    ///   keys (each matched the next when its key sync went on), so nothing
    ///   goes round and round; a deck that follows one of them matches it.
    fn settle_keys(&mut self) {
        let master = self.master_deck();
        for (x, d) in self.decks.iter_mut().enumerate() {
            d.key_synced &= d.key_lock && d.track.is_some() && master != Some(x);
        }
        let targets: [Option<usize>; DECKS] = std::array::from_fn(|x| {
            if self.decks[x].key_synced {
                self.key_target(x)
            } else {
                None
            }
        });
        let mut left: Vec<usize> = (0..DECKS).filter(|&x| targets[x].is_some()).collect();
        while !left.is_empty() {
            let ready = left
                .iter()
                .position(|&x| targets[x].is_none_or(|y| !left.contains(&y)));
            match ready {
                Some(i) => {
                    let x = left.remove(i);
                    if let Some(shift) = self.key_match(x) {
                        self.decks[x].key_shift = shift;
                    }
                }
                None => {
                    // Every deck left follows another one left: the rings
                    // keep their keys.
                    let ring = |x: usize| {
                        let mut y = x;
                        (0..DECKS).any(|_| {
                            y = targets[y].unwrap_or(y);
                            y == x
                        })
                    };
                    left.retain(|&x| !ring(x));
                }
            }
        }
    }

    /// Put synced deck `x` back on the beat of the group: the master's, or
    /// another synced deck's that's playing. With none playing there's no
    /// beat to be on.
    fn rephase(&mut self, x: usize, t: i64) {
        let master = self
            .master_deck()
            .filter(|&m| m != x && self.decks[m].live_at(t));
        if let Some(y) = master.or_else(|| self.longest_playing(t, true, Some(x))) {
            self.sync_deck(x, y, t, false);
        }
    }

    /// Match deck `x` to deck `y`: tempo (if `match_tempo`) and beat phase
    /// (unless `x` plays and `y` stands still: that's no beat to be on).
    /// Uses half/double time when that's the smaller change (e.g. an 87 BPM
    /// track against 174). Returns false if either deck lacks a grid.
    fn sync_deck(&mut self, x: usize, y: usize, t: i64, match_tempo: bool) -> bool {
        let (Some(bx), Some(by)) = (self.decks[x].bpm_at(t), self.decks[y].bpm_at(t)) else {
            return false;
        };
        let phase_y = self.decks[y].beat_phase(1.0, t);
        let on_beat = self.decks[y].playing || !self.decks[x].playing;
        let target = by * self.decks[y].tempo;
        // (A master its tempo has stopped is 0 BPM: every choice is as far.)
        let k = [1.0, 0.5, 2.0]
            .into_iter()
            .min_by(|a, b| {
                let ca = (target / (bx * a)).ln().abs();
                let cb = (target / (bx * b)).ln().abs();
                ca.total_cmp(&cb)
            })
            .unwrap_or(1.0);
        let beat_bpm = bx * k;
        let d = &mut self.decks[x];
        d.reanchor(t);
        if match_tempo {
            d.tempo = (target / beat_bpm).clamp(TEMPO_MIN, TEMPO_MAX);
        }
        let mut diff = phase_y - d.beat_phase(k, t);
        if diff >= 0.5 {
            diff -= 1.0;
        } else if diff < -0.5 {
            diff += 1.0;
        }
        let shift = diff * 60.0 / beat_bpm;
        if on_beat && shift.abs() > 0.0005 {
            d.anchor_pos = (d.anchor_pos + shift).clamp(0.0, d.duration);
            // Under a roll, the phase is the track's underneath: both move.
            if let Some(r) = &mut d.roll {
                r.slip_pos = (r.slip_pos + shift).clamp(0.0, d.duration);
            }
            d.gen += 1;
        }
        true
    }

    /// A tempo change on a synced deck, or the master while others follow
    /// it, carries the rest of them (see [`RoomState::in_sync_group`]).
    fn follow_tempo(&mut self, moved: usize, t: i64) {
        if !self.in_sync_group(moved) {
            return;
        }
        for d in 0..DECKS {
            if d != moved && self.in_sync_group(d) {
                self.lock_tempo(d, moved, t);
            }
        }
    }

    /// Deck `c`'s own BPM just changed (its grid was edited, or it reached
    /// or jumped to a section with another tempo). The synced decks follow
    /// it if it's the master; if it's synced, it keeps matching the master.
    fn relock(&mut self, c: usize, t: i64) {
        if self.master_deck() == Some(c) {
            for d in 0..DECKS {
                if d != c && self.decks[d].synced {
                    self.lock_tempo(d, c, t);
                }
            }
        } else if self.decks[c].synced {
            if let Some(y) = self.sync_target(c) {
                self.lock_tempo(c, y, t);
            }
        }
    }

    /// Set deck `x`'s tempo so its BPM matches deck `y`'s, keeping whatever
    /// half/double relation is the smallest change. Beat phase is left alone.
    fn lock_tempo(&mut self, x: usize, y: usize, t: i64) {
        let (Some(bx), Some(target)) = (self.decks[x].bpm_at(t), self.decks[y].effective_bpm_at(t))
        else {
            return;
        };
        let tempo = self.decks[x].tempo;
        // (Either deck stopped by its tempo makes every choice as far: 0 / 0
        // is NaN, so the comparison has to take one.)
        let k = [1.0, 0.5, 2.0]
            .into_iter()
            .min_by(|a, b| {
                let ca = (bx * a * tempo / target).ln().abs();
                let cb = (bx * b * tempo / target).ln().abs();
                ca.total_cmp(&cb)
            })
            .unwrap_or(1.0);
        let d = &mut self.decks[x];
        d.reanchor(t);
        d.tempo = (target / (bx * k)).clamp(TEMPO_MIN, TEMPO_MAX);
    }

    fn apply_deck(&mut self, deck: usize, ev: &Event) {
        let t = ev.time;
        let d = &mut self.decks[deck];
        d.last_touch = ev.origin;
        match ev.action {
            Action::Load {
                track,
                duration,
                cue,
                ref grid,
                key,
                ref hot_cues,
                ..
            } => {
                d.key = if (0..24).contains(&key) { key } else { -1 };
                d.key_shift = 0;
                d.key_synced = false;
                d.track = Some(track);
                d.grid = grid.as_deref().copied();
                // SYNC stays as it is: the deck takes the master's tempo
                // (see `apply`).
                d.duration = duration.max(0.0);
                d.playing = false;
                d.cue_preview = false;
                d.preview_slot = None;
                d.anchor_time = t;
                d.spin = None;
                d.anchor_pos = cue.clamp(0.0, d.duration);
                d.cue_point = d.anchor_pos;
                let dur = d.duration;
                d.hot_cues = hot_cues.as_deref().map_or([None; HOT_CUES], |h| {
                    h.map(|c| c.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, dur)))
                });
                d.clear_loop();
                // Already let go (see `lets_go_of_roll`).
                d.roll = None;
                d.bend = 0.0;
                d.scratching = false;
                d.gen += 1;
            }
            Action::Eject { .. } => {
                // A new, empty deck, but for what a load leaves alone too:
                // the mixer channel, where the tempo fader is, SYNC and key
                // lock.
                *d = DeckState {
                    anchor_time: t,
                    tempo: d.tempo,
                    tempo_set: d.tempo_set,
                    synced: d.synced,
                    key_lock: d.key_lock,
                    volume: d.volume,
                    eq: d.eq,
                    trim: d.trim,
                    filter: d.filter,
                    fx: d.fx,
                    gen: d.gen + 1,
                    last_touch: d.last_touch,
                    ..DeckState::default()
                };
            }
            Action::SetGrid {
                track, ref grid, ..
            } => {
                if d.track == Some(track) {
                    d.grid = grid.as_deref().copied();
                }
            }
            Action::Play { .. } => {
                if d.track.is_some() {
                    if !d.playing || d.cue_preview {
                        d.started = t;
                    }
                    if !d.playing {
                        d.reanchor(t);
                        d.playing = true;
                        d.gen += 1;
                    }
                    // Play during a preview: keep playing after the release.
                    d.cue_preview = false;
                    d.preview_slot = None;
                }
            }
            Action::Pause { .. } => {
                if d.playing {
                    d.reanchor(t);
                    d.playing = false;
                    d.gen += 1;
                }
                d.cue_preview = false;
                d.preview_slot = None;
            }
            Action::CueDown { .. } => {
                if d.track.is_none() {
                    return;
                }
                if d.playing && !d.cue_preview {
                    // Playing: back to the cue point and stop.
                    d.playing = false;
                    d.anchor_pos = d.cue_point;
                    d.anchor_time = t;
                    d.spin = None;
                    d.gen += 1;
                } else if !d.playing {
                    let pos = d.position_at(t);
                    if (pos - d.cue_point).abs() < 0.01 {
                        // Paused on the cue point: preview while held.
                        d.playing = true;
                        d.cue_preview = true;
                        d.anchor_pos = d.cue_point;
                        d.anchor_time = t;
                        d.spin = None;
                        d.gen += 1;
                    } else {
                        // Paused elsewhere: set a new cue point here.
                        d.cue_point = pos;
                        d.anchor_pos = pos;
                        d.anchor_time = t;
                        d.spin = None;
                    }
                }
            }
            Action::CueUp { .. } => {
                if d.cue_preview && d.preview_slot.is_none() {
                    d.cue_preview = false;
                    d.playing = false;
                    d.anchor_pos = d.cue_point;
                    d.anchor_time = t;
                    d.spin = None;
                    d.gen += 1;
                }
            }
            Action::HotCue { slot, .. } => {
                let s = slot as usize;
                if s >= HOT_CUES || d.track.is_none() {
                    return;
                }
                match d.hot_cues[s] {
                    Some(p) => {
                        // Paused (or only previewing): play while held.
                        // Playing: jump and keep playing.
                        let preview = !d.playing || d.cue_preview;
                        d.anchor_pos = p;
                        d.anchor_time = t;
                        d.spin = None;
                        d.playing = true;
                        d.cue_preview = preview;
                        d.preview_slot = preview.then_some(slot);
                        d.gen += 1;
                    }
                    None => d.hot_cues[s] = Some(d.position_at(t)),
                }
            }
            Action::HotCueUp { slot, .. } => {
                if d.cue_preview && d.preview_slot == Some(slot) {
                    let held = d.hot_cues.get(slot as usize).copied().flatten();
                    let back = held.unwrap_or(d.position_at(t));
                    d.cue_preview = false;
                    d.preview_slot = None;
                    d.playing = false;
                    d.anchor_pos = back;
                    d.anchor_time = t;
                    d.spin = None;
                    d.gen += 1;
                }
            }
            Action::ClearHotCue { slot, .. } => {
                if let Some(h) = d.hot_cues.get_mut(slot as usize) {
                    *h = None;
                }
            }
            Action::SetHotCue {
                track, slot, pos, ..
            } => {
                if d.track == Some(track) && pos.is_finite() {
                    if let Some(h) = d.hot_cues.get_mut(slot as usize) {
                        *h = Some(pos.clamp(0.0, d.duration.max(0.0)));
                    }
                }
            }
            Action::LoopIn { quantize, .. } => {
                if d.track.is_none() {
                    return;
                }
                let p = d.position_at(t);
                // Quantized, it can land a little after the playhead, which
                // then walks into the loop.
                let a = if quantize { d.snap_to_beat(p) } else { p };
                match d.active_loop() {
                    Some((_, b)) => {
                        if a < b - MIN_LOOP {
                            d.reanchor(t);
                            d.loop_in = Some(a);
                            d.loop_beats = None;
                        }
                    }
                    None => {
                        d.loop_in = Some(a);
                        d.loop_out = None;
                        d.looping = false;
                        d.loop_beats = None;
                    }
                }
            }
            Action::LoopOut { quantize, .. } => {
                let (Some(a), Some(_)) = (d.loop_in, d.track) else {
                    return;
                };
                let p = d.position_at(t);
                if p < a + MIN_LOOP {
                    return;
                }
                let (end, beats) = match d.grid.filter(|_| quantize) {
                    Some(_) => {
                        // The nearest musical length, timed with the tempo
                        // at the in point (as beat loops are).
                        let len = d.beat_len_at(a);
                        let n = quantized_loop_beats((p - a) / len);
                        let want = a + n * len;
                        let end = want.min(d.duration);
                        (end, (end == want).then_some(n))
                    }
                    None => (p, None),
                };
                if end - a < MIN_LOOP {
                    return;
                }
                // A playhead at or past the new out point has gone round:
                // settling the loop takes it back to the in point (plus how
                // far past it was, so a quantized loop stays on the beat).
                // No `gen` bump: the renderer follows loops itself and wraps
                // seamlessly.
                d.reanchor(t);
                d.loop_out = Some(end);
                d.looping = true;
                d.loop_beats = beats;
            }
            Action::Reloop { .. } => {
                if d.track.is_none() {
                    return;
                }
                if d.looping {
                    d.reanchor(t);
                    d.looping = false;
                } else if let Some((a, _)) = d.loop_span() {
                    d.anchor_pos = a;
                    d.anchor_time = t;
                    d.spin = None;
                    d.looping = true;
                    d.gen += 1;
                }
            }
            Action::BeatLoop { beats, .. } => {
                if d.track.is_none() || !(beats > 0.0 && beats <= MAX_LOOP_BEATS) {
                    return;
                }
                let same = d.loop_beats.is_some_and(|b| (b - beats).abs() < 1e-9);
                match d.active_loop() {
                    Some(_) if same => {
                        d.reanchor(t);
                        d.looping = false;
                    }
                    Some((a, _)) => {
                        let want = a + beats * d.beat_len_at(a);
                        let end = want.min(d.duration);
                        if end - a >= MIN_LOOP {
                            d.reanchor(t);
                            d.loop_out = Some(end);
                            d.loop_beats = (end == want).then_some(beats);
                        }
                    }
                    None => {
                        if let Some((a, end, whole)) = d.grid_loop(d.position_at(t), beats) {
                            d.reanchor(t);
                            d.loop_in = Some(a);
                            d.loop_out = Some(end);
                            d.looping = true;
                            d.loop_beats = whole.then_some(beats);
                        }
                    }
                }
            }
            Action::Roll { beats, on, .. } => {
                let same = d.roll.is_some_and(|r| (r.beats - beats).abs() < 1e-9);
                if !on {
                    if same {
                        d.end_roll(t);
                    }
                    return;
                }
                if same
                    || d.track.is_none()
                    || !d.playing
                    || !(beats > 0.0 && beats <= MAX_LOOP_BEATS)
                {
                    return;
                }
                // A new roll starts on the grid at the playhead; another
                // size from the held roll's in point.
                let from = d.roll.map_or_else(|| d.position_at(t), |r| r.loop_in);
                let Some((a, b, _)) = d.grid_loop(from, beats) else {
                    return;
                };
                d.reanchor(t);
                let heard = d.anchor_pos;
                let (slip_pos, now) = match d.roll {
                    // Switching: the same point in the roll as the track
                    // underneath, so it stays in step with it.
                    Some(r) => (r.slip_pos, a + (r.slip_pos - a).rem_euclid(b - a)),
                    None => (heard, heard),
                };
                d.roll = Some(Roll {
                    beats,
                    loop_in: a,
                    loop_out: b,
                    slip_time: t,
                    slip_pos,
                });
                if (now - heard).abs() > 1e-6 {
                    d.anchor_pos = now;
                    d.spin = None;
                    d.gen += 1;
                }
            }
            Action::LoopHalve { .. } | Action::LoopDouble { .. } => {
                let Some((a, b)) = d.loop_span() else { return };
                let double = matches!(ev.action, Action::LoopDouble { .. });
                let factor = if double { 2.0 } else { 0.5 };
                let want = a + (b - a) * factor;
                let end = want.min(d.duration);
                if end - a < MIN_LOOP || end == b {
                    return;
                }
                d.reanchor(t);
                d.loop_out = Some(end);
                d.loop_beats = d.loop_beats.map(|x| x * factor).filter(|_| end == want);
            }
            Action::Seek { pos, .. } => {
                if d.track.is_some() {
                    d.anchor_pos = pos.clamp(0.0, d.duration);
                    d.anchor_time = t;
                    d.spin = None;
                    d.gen += 1;
                }
            }
            // (A tempo that isn't a number changes nothing.)
            Action::Tempo { tempo, .. } => {
                if tempo.is_finite() {
                    d.reanchor(t);
                    d.tempo = tempo.clamp(TEMPO_MIN, TEMPO_MAX);
                    d.tempo_set = true;
                }
            }
            Action::Bend { bend, .. } => {
                d.reanchor(t);
                d.bend = bend.clamp(-0.5, 0.5);
            }
            // Under a roll, only what's heard moves: the track runs on.
            Action::Nudge { delta, .. } => {
                if d.track.is_some() {
                    d.reanchor(t);
                    d.anchor_pos = (d.anchor_pos + delta).clamp(0.0, d.duration);
                }
            }
            Action::Volume { v, .. } => d.volume = v.clamp(0.0, 1.0),
            Action::Trim { v, .. } => d.trim = v.clamp(0.0, 1.0),
            Action::Filter { v, .. } => d.filter = v.clamp(0.0, 1.0),
            Action::JogTouch { down, spin, .. } => {
                if d.track.is_some() && d.scratching != down {
                    // Re-anchor so the playhead is continuous either way.
                    // Touching a spinning record catches it.
                    d.reanchor(t);
                    d.scratching = down;
                    d.spin = None;
                    if !down {
                        // Let go mid-spin: the record runs on by itself.
                        d.spin = spin::let_go(spin as f64, d.rest_speed(), d.anchor_pos);
                    }
                }
            }
            Action::Eq { band, v, .. } => {
                if let Some(e) = d.eq.get_mut(band as usize) {
                    *e = v.clamp(0.0, 1.0);
                }
            }
            Action::KeyLock { on, .. } => {
                d.reanchor(t);
                d.key_lock = on;
                // Key sync needs key lock: off, it ends, and the key stays.
                d.key_synced &= on;
            }
            // The hand wins over key sync: it ends, and the key stays here.
            Action::KeyShift { semitones, .. } => {
                d.key_shift = semitones.clamp(-12, 12);
                d.key_synced = false;
            }
            // The effects aren't the track's: none of them moves the
            // playhead or lets go of a roll.
            Action::FxOn { slot, on, .. } => {
                if let Some(s) = d.fx.slots.get_mut(slot as usize) {
                    if on && !s.on {
                        s.since = t;
                    }
                    s.on = on;
                }
            }
            Action::FxDepth { slot, v, .. } => {
                if let Some(s) = d.fx.slots.get_mut(slot as usize) {
                    // NaN would stick (clamp passes it through).
                    s.depth = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
                }
            }
            Action::FxSelect { slot, kind, .. } => {
                if let Some(s) = d.fx.slots.get_mut(slot as usize) {
                    if s.kind != kind {
                        s.kind = kind;
                        s.since = t;
                    }
                }
            }
            Action::FxBeats { beats, .. } => {
                d.fx.beats = beats.min(FX_BEATS.len() as u8 - 1);
            }
            Action::SweepFx { .. }
            | Action::Crossfader { .. }
            | Action::CrossfaderCurve { .. }
            | Action::XfAssign { .. }
            | Action::Sync { .. }
            | Action::Master { .. }
            | Action::KeySync { .. }
            | Action::Relock { .. } => {}
        }
    }

    /// Hash of every field, used to check two booths agree.
    pub fn digest(&self) -> u64 {
        let mut h = Fnv::new();
        for d in &self.decks {
            match d.track {
                Some(id) => h.bytes(&id.0),
                None => h.u64(0),
            }
            h.f64(d.duration);
            h.u64(d.playing as u64);
            h.u64(d.started as u64);
            h.u64(d.anchor_time as u64);
            h.f64(d.anchor_pos);
            h.f64(d.tempo);
            h.u64(d.tempo_set as u64);
            h.f64(d.bend);
            h.f64(d.cue_point);
            h.u64(d.cue_preview as u64);
            h.u64(d.preview_slot.map_or(u64::MAX, u64::from));
            for c in &d.hot_cues {
                h.f64(c.unwrap_or(-1.0));
            }
            h.u64(d.volume.to_bits() as u64);
            for e in &d.eq {
                h.u64(e.to_bits() as u64);
            }
            h.u64(d.trim.to_bits() as u64);
            h.u64(d.filter.to_bits() as u64);
            h.u64(d.scratching as u64);
            match d.spin {
                Some(v) => {
                    h.u64(1);
                    h.f64(v);
                }
                None => h.u64(0),
            }
            match &d.grid {
                Some(g) => {
                    h.u64(g.markers().len() as u64);
                    for m in g.markers() {
                        h.f64(m.pos);
                        h.f64(m.bpm);
                    }
                    h.u64(g.edited as u64);
                }
                None => h.u64(0),
            }
            h.u64(d.synced as u64);
            h.u64(d.key as u64);
            h.u64(d.key_shift as u64);
            h.u64(d.key_lock as u64);
            h.u64(d.key_synced as u64);
            h.f64(d.loop_in.unwrap_or(-1.0));
            h.f64(d.loop_out.unwrap_or(-1.0));
            h.u64(d.looping as u64);
            h.f64(d.loop_beats.unwrap_or(-1.0));
            match d.roll {
                Some(r) => {
                    h.u64(1);
                    h.f64(r.beats);
                    h.f64(r.loop_in);
                    h.f64(r.loop_out);
                    h.u64(r.slip_time as u64);
                    h.f64(r.slip_pos);
                }
                None => h.u64(0),
            }
            for s in &d.fx.slots {
                h.u64(s.kind as u64);
                h.u64(s.on as u64);
                h.u64(s.depth.to_bits() as u64);
                h.u64(s.since as u64);
            }
            h.u64(d.fx.beats as u64);
            h.u64(d.gen);
        }
        h.u64(self.crossfader.to_bits() as u64);
        h.u64(self.xf_curve as u64);
        for side in &self.xf_assign {
            h.u64(*side as u64);
        }
        h.u64(self.master.map_or(u64::MAX, u64::from));
        h.u64(self.master_picked as u64);
        h.u64(self.sweep_fx.map_or(u64::MAX, |k| k as u64));
        h.0
    }
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 ^= x as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes())
    }
    fn f64(&mut self, v: f64) {
        self.u64(v.to_bits())
    }
}

fn no_key() -> i8 {
    -1
}

/// Whether `action` lets go of a loop roll held on deck `d` before it
/// applies: anything that jumps (a seek, a hot cue, CUE, the end of a
/// preview, loading), PAUSE, and every loop control. What's left (tempo,
/// bend, sync, scratching, the mixer) carries on under the roll.
fn lets_go_of_roll(action: &Action, d: &DeckState) -> bool {
    if d.roll.is_none() {
        return false;
    }
    match *action {
        Action::Load { .. }
        | Action::Eject { .. }
        | Action::Pause { .. }
        | Action::CueDown { .. }
        | Action::Seek { .. }
        | Action::LoopIn { .. }
        | Action::LoopOut { .. }
        | Action::Reloop { .. }
        | Action::BeatLoop { .. }
        | Action::LoopHalve { .. }
        | Action::LoopDouble { .. } => true,
        // Jumping to a hot cue; setting one (`SetHotCue` too) doesn't jump.
        Action::HotCue { slot, .. } => d.hot_cues.get(slot as usize).is_some_and(|h| h.is_some()),
        // Ending a preview from a pause jumps back.
        Action::CueUp { .. } => d.cue_preview && d.preview_slot.is_none(),
        Action::HotCueUp { slot, .. } => d.cue_preview && d.preview_slot == Some(slot),
        _ => false,
    }
}

/// Has a track with a beatgrid, so it can sync or be synced to.
fn has_beat(d: &DeckState) -> bool {
    d.track.is_some() && d.grid.is_some()
}

/// A base state plus the recent events after it, kept sorted.
///
/// `state_at(t)` folds the events up to `t` onto the base. Old events are
/// periodically folded into the base (`compact`) so the list stays short.
/// A late event is simply inserted at its timestamp, and every later query
/// reflects it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Timeline {
    base_time: i64,
    base: RoomState,
    events: Vec<Event>,
}

impl Timeline {
    pub fn new(base_time: i64) -> Self {
        Self {
            base_time,
            base: RoomState::default(),
            events: Vec::new(),
        }
    }

    pub fn base_time(&self) -> i64 {
        self.base_time
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Insert an event; returns false if we already had it. Events older than
    /// the base are clamped to the base time (they arrived very late).
    pub fn insert(&mut self, mut ev: Event) -> bool {
        if ev.time < self.base_time {
            log::warn!(
                "event arrived {} ms too late; applying it now",
                (self.base_time - ev.time) / 1000
            );
            ev.time = self.base_time;
        }
        if self.has(ev.origin, ev.seq) {
            return false;
        }
        self.insert_new(ev);
        true
    }

    /// Insert an event this booth has just made. Its sequence number is new,
    /// so there's no looking for it among the others, which matters on a
    /// timeline that keeps minutes of history (see `Session`'s held room).
    pub fn insert_new(&mut self, ev: Event) {
        let idx = self.events.partition_point(|e| e.key() <= ev.key());
        self.events.insert(idx, ev);
    }

    /// Put many events in at once, each at its own time, as `insert` would
    /// one by one, but without clamping: one older than the base may already
    /// be folded into it, so it's left out. So is one already here. Returns
    /// the events that went in.
    pub fn merge(&mut self, events: Vec<Event>) -> Vec<Event> {
        let mut have: std::collections::HashSet<(u64, u64)> =
            self.events.iter().map(|e| (e.origin, e.seq)).collect();
        let added: Vec<Event> = events
            .into_iter()
            .filter(|e| e.time >= self.base_time && have.insert((e.origin, e.seq)))
            .collect();
        if !added.is_empty() {
            self.events.extend(added.iter().cloned());
            // Keys are unique, so this is the order `insert` gives.
            self.events.sort_by_key(Event::key);
        }
        added
    }

    /// Is the event (origin, seq) among the recent ones?
    pub fn has(&self, origin: u64, seq: u64) -> bool {
        self.events
            .iter()
            .any(|e| e.origin == origin && e.seq == seq)
    }

    pub fn state_at(&self, t: i64) -> RoomState {
        self.cursor(t).0
    }

    pub fn latest(&self) -> RoomState {
        self.state_at(i64::MAX)
    }

    /// State at `t` plus the index of the first event after `t`, for
    /// incremental advancing with [`Timeline::advance`].
    pub fn cursor(&self, t: i64) -> (RoomState, usize) {
        let mut s = self.base;
        let mut i = 0;
        self.advance(&mut s, &mut i, t);
        (s, i)
    }

    pub fn advance(&self, s: &mut RoomState, i: &mut usize, t: i64) {
        while *i < self.events.len() && self.events[*i].time <= t {
            s.apply(&self.events[*i]);
            *i += 1;
        }
    }

    /// Fold every event before `before` into the base.
    pub fn compact(&mut self, before: i64) {
        if before <= self.base_time {
            return;
        }
        let n = self.events.partition_point(|e| e.time < before);
        for e in self.events.drain(..n) {
            self.base.apply(&e);
        }
        self.base_time = before;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn ev(time: i64, origin: u64, seq: u64, action: Action) -> Event {
        Event {
            time,
            origin,
            seq,
            action,
        }
    }

    fn tid(n: u8) -> TrackId {
        TrackId([n; 32])
    }

    #[test]
    fn crossfader_curve_is_room_state() {
        let mut tl = Timeline::new(0);
        tl.insert(ev(1_000, 1, 1, Action::Crossfader { v: 0.3 }));
        let before = tl.latest();
        assert_eq!(before.xf_curve, XfCurve::ConstantPower);
        tl.insert(ev(
            2_000,
            2,
            1,
            Action::CrossfaderCurve {
                curve: XfCurve::FullCentre,
            },
        ));
        let after = tl.latest();
        assert_eq!(after.xf_curve, XfCurve::FullCentre);
        assert_eq!(tl.state_at(1_500).xf_curve, XfCurve::ConstantPower);
        // The fader itself, and who last moved it, are untouched.
        assert_eq!((after.crossfader, after.xf_touch), (0.3, 1));
        assert_ne!(before.digest(), after.digest());
        // Sent over the wire as part of a timeline.
        let json = serde_json::to_string(&tl).unwrap();
        let back: Timeline = serde_json::from_str(&json).unwrap();
        assert_eq!(back.latest(), after);
    }

    /// The sweep FX are one choice for the whole mixer, part of the room: the
    /// filter to start with, a value every booth reaches whatever order the
    /// moves arrive in, in the digest, and loaded as the filter from state
    /// saved before there were sweep FX.
    #[test]
    fn sweep_fx_are_room_state() {
        let mut tl = Timeline::new(0);
        tl.insert(ev(1_000, 1, 1, Action::Filter { deck: 2, v: 0.1 }));
        let before = tl.latest();
        assert_eq!(before.sweep_fx, Some(SweepFx::Filter));
        let pick = |kind| Action::SweepFx { kind };
        tl.insert(ev(2_000, 2, 1, pick(Some(SweepFx::Echo))));
        let after = tl.latest();
        assert_eq!(after.sweep_fx, Some(SweepFx::Echo));
        assert_eq!(tl.state_at(1_500).sweep_fx, Some(SweepFx::Filter));
        // Nothing else changes, not even who touched a deck.
        let mut same = after;
        same.sweep_fx = before.sweep_fx;
        assert_eq!(same, before);
        assert_ne!(before.digest(), after.digest());
        // Off is a state of its own.
        tl.insert(ev(3_000, 1, 2, pick(None)));
        let off = tl.latest();
        assert_eq!(off.sweep_fx, None);
        let digests: HashSet<u64> = [before, after, off].iter().map(|s| s.digest()).collect();
        assert_eq!(digests.len(), 3);
        // A move that arrives late lands at its own time: the latest wins
        // on every booth.
        let mut late = Timeline::new(0);
        late.insert(ev(3_000, 1, 2, pick(None)));
        late.insert(ev(1_000, 1, 1, Action::Filter { deck: 2, v: 0.1 }));
        late.insert(ev(2_000, 2, 1, pick(Some(SweepFx::Echo))));
        assert_eq!(late.latest().digest(), off.digest());
        // Over the wire, and from before there were sweep FX.
        let json = serde_json::to_string(&tl).unwrap();
        let back: Timeline = serde_json::from_str(&json).unwrap();
        assert_eq!(back.latest(), off);
        let mut old = serde_json::to_value(RoomState::default()).unwrap();
        old.as_object_mut().unwrap().remove("sweep_fx");
        let old: RoomState = serde_json::from_value(old).unwrap();
        assert_eq!(old, RoomState::default());
        assert_eq!(old.sweep_fx, Some(SweepFx::Filter));
        assert_eq!(pick(None).deck(), None);
    }

    /// The load and eject rule counts the filter knob only while it's the
    /// filter: an echo, noise or a wash out leaves the deck heard.
    #[test]
    fn only_the_filter_makes_a_deck_silent_for_loading() {
        let t = 5_000_000;
        for (kind, refused) in [
            (Some(SweepFx::Filter), false),
            (Some(SweepFx::Echo), true),
            (Some(SweepFx::Noise), true),
            (Some(SweepFx::WashOut), true),
            (None, true),
        ] {
            let mut s = a_playing();
            s.apply(&ev(1_000_000, 1, 10, Action::Filter { deck: 0, v: 0.0 }));
            s.apply(&ev(1_000_000, 1, 11, Action::SweepFx { kind }));
            assert_eq!(s.audible_in_master(0, t), refused, "{kind:?}");
            assert_eq!(s.load_refusal(0, t).is_some(), refused);
            // The model drops a load onto it in the same cases.
            let track = s.decks[0].track;
            s.apply(&ev(
                t,
                2,
                1,
                Action::Load {
                    deck: 0,
                    track: tid(9),
                    duration: 60.0,
                    cue: 0.0,
                    grid: None,
                    key: -1,
                    hot_cues: None,
                },
            ));
            assert_eq!(s.decks[0].track == track, refused, "{kind:?}");
        }
    }

    #[test]
    fn track_id_hex_roundtrip() {
        let id = TrackId::of_bytes(b"hello");
        assert_eq!(TrackId::from_hex(&id.to_hex()), Some(id));
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(serde_json::from_str::<TrackId>(&json).unwrap(), id);
    }

    #[test]
    fn playhead_is_analytic() {
        let mut tl = Timeline::new(0);
        tl.insert(ev(
            1_000_000,
            1,
            1,
            Action::Load {
                deck: 0,
                track: tid(1),
                duration: 300.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        ));
        tl.insert(ev(2_000_000, 1, 2, Action::Play { deck: 0 }));
        tl.insert(ev(
            4_000_000,
            1,
            3,
            Action::Tempo {
                deck: 0,
                tempo: 1.1,
            },
        ));
        let s = tl.state_at(6_000_000);
        // 2 s at 1.0 then 2 s at 1.1
        assert!((s.decks[0].position_at(6_000_000) - 4.2).abs() < 1e-9);
    }

    #[test]
    fn late_events_converge_regardless_of_arrival_order() {
        let events = vec![
            ev(
                1_000,
                1,
                1,
                Action::Load {
                    deck: 0,
                    track: tid(1),
                    duration: 200.0,
                    cue: 0.0,
                    grid: None,
                    key: -1,
                    hot_cues: None,
                },
            ),
            ev(
                2_000,
                2,
                1,
                Action::Load {
                    deck: 1,
                    track: tid(2),
                    duration: 180.0,
                    cue: 5.0,
                    grid: None,
                    key: -1,
                    hot_cues: None,
                },
            ),
            ev(500_000, 1, 2, Action::Play { deck: 0 }),
            ev(700_000, 2, 2, Action::Crossfader { v: 0.2 }),
            ev(900_000, 2, 3, Action::Play { deck: 1 }),
            ev(
                900_000,
                1,
                3,
                Action::Tempo {
                    deck: 0,
                    tempo: 1.02,
                },
            ),
            ev(1_300_000, 1, 4, Action::HotCue { deck: 0, slot: 0 }),
            ev(
                1_700_000,
                2,
                4,
                Action::Nudge {
                    deck: 1,
                    delta: 0.003,
                },
            ),
            ev(2_000_000, 1, 5, Action::HotCue { deck: 0, slot: 0 }),
        ];
        let mut a = Timeline::new(0);
        for e in &events {
            a.insert(e.clone());
        }
        let mut b = Timeline::new(0);
        let mut shuffled = events.clone();
        fastrand::Rng::with_seed(3).shuffle(&mut shuffled);
        for e in &shuffled {
            b.insert(e.clone());
            b.insert(e.clone()); // duplicates are ignored
        }
        for t in [0, 600_000, 1_000_000, 1_800_000, 5_000_000] {
            assert_eq!(
                a.state_at(t).digest(),
                b.state_at(t).digest(),
                "diverged at {t}"
            );
        }
        // Compacting doesn't change answers after the base.
        let mut c = a.clone();
        c.compact(1_000_000);
        assert_eq!(c.state_at(3_000_000), a.state_at(3_000_000));
    }

    /// Merging a booth's moves in one go puts each at its own time, exactly
    /// as inserting them one by one would, skips any already there, and
    /// leaves out any older than the base (the timeline may already have
    /// folded them in, and applying one twice would move a deck twice).
    #[test]
    fn merging_moves_places_them_like_inserting_them() {
        let mut room = Timeline::new(1_000_000);
        room.insert(ev(
            1_500_000,
            1,
            1,
            Action::Load {
                deck: 0,
                track: tid(1),
                duration: 200.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        ));
        room.insert(ev(2_000_000, 1, 2, Action::Crossfader { v: 0.9 }));
        room.insert(ev(
            2_600_000,
            2,
            1,
            Action::Nudge {
                deck: 0,
                delta: 0.5,
            },
        ));
        room.insert(ev(4_000_000, 1, 3, Action::Volume { deck: 0, v: 0.2 }));
        let moves = vec![
            // Already folded into the base: left out.
            ev(
                900_000,
                2,
                0,
                Action::Nudge {
                    deck: 0,
                    delta: 9.0,
                },
            ),
            ev(1_800_000, 2, 2, Action::Play { deck: 0 }),
            ev(
                2_600_000,
                2,
                1,
                Action::Nudge {
                    deck: 0,
                    delta: 0.5,
                },
            ), // already here
            ev(3_000_000, 2, 3, Action::Crossfader { v: 0.1 }),
            ev(3_500_000, 2, 4, Action::Volume { deck: 0, v: 0.7 }),
        ];
        let mut one_by_one = room.clone();
        for m in moves.iter().skip(1) {
            one_by_one.insert(m.clone());
        }
        let added = room.merge(moves);
        assert_eq!(
            added.iter().map(|e| e.seq).collect::<Vec<_>>(),
            [2, 3, 4],
            "only new moves at or after the base"
        );
        assert_eq!(room.events(), one_by_one.events());
        let s = room.latest();
        // The later move on each control wins, whoever made it.
        assert_eq!(s.crossfader, 0.1);
        assert_eq!(s.decks[0].volume, 0.2);
        // Played from 1.8 s, nudged once.
        assert!(s.decks[0].playing);
        assert!((s.decks[0].position_at(5_000_000) - 3.7).abs() < 1e-9);
        assert!(room.merge(Vec::new()).is_empty());
    }

    #[test]
    fn cdj_cue_behaviour() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(
            &mut s,
            0,
            Action::Load {
                deck: 0,
                track: tid(1),
                duration: 100.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        );
        go(&mut s, 1_000_000, Action::Play { deck: 0 });
        // CUE while playing: back to cue point, paused.
        go(&mut s, 3_000_000, Action::CueDown { deck: 0 });
        assert!(!s.decks[0].playing);
        assert_eq!(s.decks[0].position_at(3_000_000), 0.0);
        go(&mut s, 3_100_000, Action::CueUp { deck: 0 });
        // CUE held on the cue point: preview, release returns.
        go(&mut s, 4_000_000, Action::CueDown { deck: 0 });
        assert!(s.decks[0].playing && s.decks[0].cue_preview);
        go(&mut s, 5_000_000, Action::CueUp { deck: 0 });
        assert!(!s.decks[0].playing);
        assert_eq!(s.decks[0].position_at(5_000_000), 0.0);
        // Seek away while paused, then CUE sets a new cue point.
        go(&mut s, 6_000_000, Action::Seek { deck: 0, pos: 42.0 });
        go(&mut s, 6_100_000, Action::CueDown { deck: 0 });
        assert_eq!(s.decks[0].cue_point, 42.0);
    }

    #[test]
    fn scratching_holds_the_record_and_moves_with_the_jog() {
        let mut s = RoomState::default();
        s.apply(&ev(
            0,
            1,
            1,
            Action::Load {
                deck: 0,
                track: tid(3),
                duration: 100.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        ));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 0 }));
        s.apply(&ev(
            10_000_000,
            1,
            3,
            Action::JogTouch {
                deck: 0,
                down: true,
                spin: 0.0,
            },
        ));
        // Hand on the platter: the record stops where it was.
        assert!((s.decks[0].position_at(12_000_000) - 10.0).abs() < 1e-9);
        s.apply(&ev(
            12_000_000,
            1,
            4,
            Action::Nudge {
                deck: 0,
                delta: -0.5,
            },
        ));
        assert!((s.decks[0].position_at(12_500_000) - 9.5).abs() < 1e-9);
        // Let go: it plays on from there.
        s.apply(&ev(
            13_000_000,
            1,
            5,
            Action::JogTouch {
                deck: 0,
                down: false,
                spin: 0.0,
            },
        ));
        assert!((s.decks[0].position_at(14_000_000) - 10.5).abs() < 1e-9);
    }

    /// A room with deck A playing (or paused at) 20 s of a 100 s track, a
    /// hand on its platter at 10 s, let go at 10 s at `spin` x normal speed.
    fn let_go_at(spin: f32, playing: bool) -> RoomState {
        let mut s = RoomState::default();
        let load = Action::Load {
            deck: 0,
            track: tid(3),
            duration: 100.0,
            cue: 20.0,
            grid: None,
            key: -1,
            hot_cues: None,
        };
        s.apply(&ev(0, 1, 1, load));
        if playing {
            s.apply(&ev(0, 1, 2, Action::Seek { deck: 0, pos: 10.0 }));
            s.apply(&ev(0, 1, 3, Action::Play { deck: 0 }));
        }
        let touch = |down, spin| Action::JogTouch {
            deck: 0,
            down,
            spin,
        };
        s.apply(&ev(10_000_000, 1, 4, touch(true, 0.0)));
        s.apply(&ev(10_000_000, 1, 5, touch(false, spin)));
        s
    }

    #[test]
    fn a_backspin_let_go_runs_on_then_the_deck_plays_on() {
        let s = let_go_at(-5.5, true);
        let d = &s.decks[0];
        assert!((d.position_at(10_000_000) - 20.0).abs() < 1e-9);
        // It carries on backwards at the hand's speed, slowing down...
        assert!((d.speed_at(10_000_000) + 5.5).abs() < 1e-9);
        assert!(d.spinning_at(11_000_000) && d.speed_at(11_000_000) < 0.0);
        assert!(d.position_at(11_000_000) < 20.0 - 2.0);
        // ...then the deck plays on at its own speed.
        assert!(!d.spinning_at(12_000_000));
        assert_eq!(d.speed_at(12_000_000), 1.0);
        let p = d.position_at(12_000_000);
        assert!((d.position_at(13_000_000) - p - 1.0).abs() < 1e-9);
        assert_eq!(d.next_tempo_change(11_000_000, 10_000_000), None);
    }

    #[test]
    fn a_paused_record_flicked_and_let_go_coasts_to_a_stop() {
        let s = let_go_at(3.0, false);
        let d = &s.decks[0];
        assert!(d.spinning_at(10_300_000));
        let a = d.position_at(10_300_000);
        assert!(a > 20.3);
        let stop = d.position_at(15_000_000);
        assert!(stop > a && !d.spinning_at(15_000_000));
        assert_eq!(d.position_at(20_000_000), stop);
        // Let go gently (or held still): it stays where the hand left it.
        let s = let_go_at(0.3, false);
        assert_eq!(s.decks[0].spin, None);
        assert_eq!(s.decks[0].position_at(15_000_000), 20.0);
    }

    #[test]
    fn a_spinning_record_keeps_its_path_through_other_changes() {
        let plain = let_go_at(-5.5, true);
        let mut s = let_go_at(-5.5, true);
        // Re-anchoring mid-spin (here: key lock off and on) changes nothing.
        let same = |s: &RoomState, times: &[i64]| {
            for &t in times {
                let (a, b) = (at(&plain, 0, t), at(s, 0, t));
                assert!((a - b).abs() < 1e-9, "at {t}: {a} vs {b}");
            }
        };
        s.apply(&ev(
            10_400_000,
            1,
            6,
            Action::KeyLock { deck: 0, on: false },
        ));
        same(&s, &[10_500_000, 10_900_000]);
        s.apply(&ev(10_900_000, 1, 7, Action::KeyLock { deck: 0, on: true }));
        same(&s, &[11_000_000, 11_500_000, 13_000_000]);
        // Pausing mid-spin: the record still runs down, then stays stopped.
        s.apply(&ev(11_000_000, 1, 8, Action::Pause { deck: 0 }));
        assert!(s.decks[0].spinning_at(11_100_000));
        assert_eq!(at(&s, 0, 14_000_000), at(&s, 0, 20_000_000));
    }

    #[test]
    fn catching_or_jumping_stops_a_spinning_record() {
        let mut s = let_go_at(4.0, false);
        let caught = at(&s, 0, 10_200_000);
        s.apply(&ev(
            10_200_000,
            1,
            6,
            Action::JogTouch {
                deck: 0,
                down: true,
                spin: 0.0,
            },
        ));
        assert_eq!(at(&s, 0, 12_000_000), caught);
        let mut s = let_go_at(4.0, false);
        s.apply(&ev(10_200_000, 1, 6, Action::Seek { deck: 0, pos: 50.0 }));
        assert_eq!(s.decks[0].spin, None);
        assert_eq!(at(&s, 0, 12_000_000), 50.0);
    }

    #[test]
    fn a_backspin_stops_at_the_start_of_the_track() {
        let mut s = RoomState::default();
        let load = Action::Load {
            deck: 0,
            track: tid(3),
            duration: 100.0,
            cue: 0.4,
            grid: None,
            key: -1,
            hot_cues: None,
        };
        s.apply(&ev(0, 1, 1, load));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 0 }));
        let touch = |down, spin| Action::JogTouch {
            deck: 0,
            down,
            spin,
        };
        s.apply(&ev(100_000, 1, 3, touch(true, 0.0)));
        s.apply(&ev(100_000, 1, 4, touch(false, -6.0)));
        // Runs back to 0:00 and no further, then plays from there.
        let d = &s.decks[0];
        let mut lowest = f64::MAX;
        let mut t = 100_000;
        while d.spinning_at(t) {
            lowest = lowest.min(d.position_at(t));
            t += 1_000;
        }
        assert!(lowest.abs() < 1e-6, "lowest {lowest}");
        assert!(d.position_at(t + 1_000_000) > 0.9);
    }

    #[test]
    fn jog_touch_on_the_wire() {
        let a = Action::JogTouch {
            deck: 1,
            down: false,
            spin: -5.37,
        };
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), a);
        // The release speed survives the trip exactly (it's an f32).
        let old = json.replace(",\"spin\":-5.37", "");
        assert_ne!(old, json);
        assert_eq!(
            serde_json::from_str::<Action>(&old).unwrap(),
            Action::JogTouch {
                deck: 1,
                down: false,
                spin: 0.0
            }
        );
    }

    fn grid_load(deck: u8, n: u8, bpm: f64, first_beat: f64) -> Action {
        Action::Load {
            deck,
            track: tid(n),
            duration: 300.0,
            cue: 0.0,
            grid: BeatGrid::new(first_beat, bpm).map(Box::new),
            key: -1,
            hot_cues: None,
        }
    }

    /// Phase difference (in beats, -0.5..0.5) between the decks' beats at t.
    fn beat_offset(s: &RoomState, t: i64, beat_mult_b: f64) -> f64 {
        let (a, b) = (&s.decks[0], &s.decks[1]);
        let pa = a.beat_phase(1.0, t);
        let pb = b.beat_phase(beat_mult_b, t);
        let mut d = pa - pb;
        if d >= 0.5 {
            d -= 1.0
        } else if d < -0.5 {
            d += 1.0
        }
        d
    }

    #[test]
    fn sync_matches_tempo_and_beats_and_stays_locked() {
        let mut tl = Timeline::new(0);
        let mut seq = 0;
        let mut go = |tl: &mut Timeline, t: i64, a: Action| {
            seq += 1;
            tl.insert(ev(t, 1, seq, a));
        };
        go(&mut tl, 0, grid_load(0, 1, 128.0, 0.10));
        go(&mut tl, 0, grid_load(1, 2, 124.0, 0.37));
        go(&mut tl, 0, Action::Play { deck: 0 });
        go(&mut tl, 3_123_000, Action::Play { deck: 1 });
        go(&mut tl, 5_000_000, Action::Sync { deck: 1, on: true });
        let s = tl.state_at(5_000_000);
        assert!(s.decks[1].synced);
        assert!((s.decks[1].effective_bpm_at(0).unwrap() - 128.0).abs() < 1e-9);
        for t in [5_000_000, 65_000_000] {
            assert!(
                beat_offset(&tl.state_at(t), t, 1.0).abs() < 1e-6,
                "beats drift at {t}"
            );
        }
        // Moving deck A's tempo carries deck B; beats stay aligned.
        go(
            &mut tl,
            70_000_000,
            Action::Tempo {
                deck: 0,
                tempo: 1.03,
            },
        );
        let s = tl.state_at(100_000_000);
        assert!((s.decks[1].effective_bpm_at(0).unwrap() - 128.0 * 1.03).abs() < 1e-9);
        assert!(beat_offset(&s, 100_000_000, 1.0).abs() < 1e-6);
        // SYNC off: B goes back to its own BPM and no longer follows, or
        // carries anybody.
        go(&mut tl, 101_000_000, Action::Sync { deck: 1, on: false });
        go(
            &mut tl,
            102_000_000,
            Action::Tempo {
                deck: 0,
                tempo: 1.05,
            },
        );
        let s = tl.state_at(103_000_000);
        assert_eq!(s.decks[1].tempo, 1.0);
        assert_eq!(s.decks[0].tempo, 1.05);
    }

    /// Phase difference (in beats, -0.5..0.5) between decks `x` and `y`.
    fn phase_gap(s: &RoomState, x: usize, y: usize, t: i64) -> f64 {
        let d = s.decks[x].beat_phase(1.0, t) - s.decks[y].beat_phase(1.0, t);
        d - d.round()
    }

    fn bpm(s: &RoomState, d: usize, t: i64) -> f64 {
        s.decks[d].effective_bpm_at(t).unwrap()
    }

    /// The decks whose SYNC is lit.
    fn synced(s: &RoomState) -> Vec<usize> {
        (0..DECKS).filter(|&d| s.decks[d].synced).collect()
    }

    #[test]
    fn four_decks_sync_to_the_master() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        for (d, bpm) in [(0, 128.0), (1, 124.0), (2, 126.0), (3, 140.0)] {
            go(&mut s, 0, grid_load(d, d + 1, bpm, 0.05 * d as f64));
        }
        assert_eq!(s.master, None);
        // A plays first: it's the master. D playing too changes nothing.
        go(&mut s, 0, Action::Play { deck: 0 });
        go(&mut s, 0, Action::Play { deck: 3 });
        assert_eq!(s.master, Some(0));
        assert!(s.decks.iter().all(|d| !d.synced));
        // B syncs to A: both SYNC lights come on.
        go(&mut s, 1_000_000, Action::Sync { deck: 1, on: true });
        assert_eq!(synced(&s), [0, 1]);
        // C syncs to the master too, not to B or the playing deck D.
        go(&mut s, 2_000_000, Action::Sync { deck: 2, on: true });
        assert_eq!(s.sync_target(2), Some(0));
        assert!((bpm(&s, 2, 2_000_000) - 128.0).abs() < 1e-9);
        go(&mut s, 2_500_000, Action::Play { deck: 2 });
        go(&mut s, 2_500_000, Action::Play { deck: 1 });
        for d in [1, 2] {
            assert!(
                phase_gap(&s, d, 0, 9_000_000).abs() < 1e-6,
                "deck {d} on A's beat"
            );
        }
        // A tempo change on any deck in the group carries the whole group,
        // and nothing else.
        go(
            &mut s,
            10_000_000,
            Action::Tempo {
                deck: 2,
                tempo: 1.0,
            },
        );
        let t = 11_000_000;
        for d in [0, 1, 2] {
            assert!((bpm(&s, d, t) - 126.0).abs() < 1e-9, "deck {d}");
        }
        assert_eq!(bpm(&s, 3, t), 140.0);
        go(
            &mut s,
            12_000_000,
            Action::Tempo {
                deck: 3,
                tempo: 0.95,
            },
        );
        assert!((bpm(&s, 0, t) - 126.0).abs() < 1e-9);
        // D joins: it syncs to the master like the rest.
        go(&mut s, 13_000_000, Action::Sync { deck: 3, on: true });
        assert!((bpm(&s, 3, 14_000_000) - 126.0).abs() < 1e-9);
        assert!(phase_gap(&s, 3, 0, 14_000_000).abs() < 1e-6);
        // Everyone off, one at a time: only that deck's SYNC goes out, the
        // master's too, which stays lit until it's turned off itself.
        for (deck, left) in [(1, vec![0, 2, 3]), (2, vec![0, 3]), (3, vec![0])] {
            go(&mut s, 15_000_000, Action::Sync { deck, on: false });
            assert_eq!(synced(&s), left);
        }
        assert_eq!(s.master, Some(0));
        assert!((bpm(&s, 0, 15_000_000) - 126.0).abs() < 1e-9);
        assert!((1..4).all(|d| s.decks[d].tempo == 1.0));
        go(&mut s, 16_000_000, Action::Sync { deck: 0, on: false });
        assert_eq!((s.master, synced(&s)), (Some(0), vec![]));
    }

    #[test]
    fn the_master_hands_over_when_it_stops_or_changes_track() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 128.0, 0.0));
        go(&mut s, 0, grid_load(1, 2, 124.0, 0.0));
        go(&mut s, 0, Action::Play { deck: 0 });
        go(&mut s, 0, Action::Play { deck: 1 });
        go(&mut s, 0, Action::Sync { deck: 1, on: true });
        assert_eq!((s.master, synced(&s)), (Some(0), vec![0, 1]));
        // CUE stops the master: B is what's playing, so B leads. A stays
        // synced, and follows B from now on.
        go(&mut s, 1_000_000, Action::CueDown { deck: 0 });
        assert_eq!((s.master, synced(&s)), (Some(1), vec![0, 1]));
        // Holding CUE on A is only a preview: it doesn't take the master back.
        go(&mut s, 1_100_000, Action::CueDown { deck: 0 });
        assert!(s.decks[0].cue_preview);
        go(&mut s, 1_200_000, Action::CueUp { deck: 0 });
        assert_eq!(s.master, Some(1));
        // With SYNC off, A can be prepared without dragging B.
        go(&mut s, 1_500_000, Action::Sync { deck: 0, on: false });
        assert_eq!((s.master, synced(&s)), (Some(1), vec![1]));
        go(
            &mut s,
            2_000_000,
            Action::Tempo {
                deck: 0,
                tempo: 1.05,
            },
        );
        assert!((bpm(&s, 1, 2_000_000) - 128.0).abs() < 1e-9);
        // And synced to B again.
        go(&mut s, 3_000_000, Action::Sync { deck: 0, on: true });
        assert_eq!(s.sync_target(0), Some(1));
        assert!((bpm(&s, 0, 3_000_000) - 128.0).abs() < 1e-9);
        // A new track on the master: the synced deck that's playing takes over.
        go(&mut s, 4_000_000, Action::Play { deck: 0 });
        go(&mut s, 5_000_000, Action::Sync { deck: 0, on: false });
        assert_eq!((s.master, s.decks[0].tempo), (Some(1), 1.0));
        assert!((bpm(&s, 1, 5_000_000) - 128.0).abs() < 1e-9);
        go(&mut s, 6_000_000, Action::Sync { deck: 0, on: true });
        assert_eq!((s.master, synced(&s)), (Some(1), vec![0, 1]));
        // B can't be loaded while it can be heard: pull its fader down first.
        go(&mut s, 6_500_000, Action::Volume { deck: 1, v: 0.0 });
        go(&mut s, 7_000_000, grid_load(1, 3, 90.0, 0.0));
        assert_eq!(s.decks[1].track, Some(tid(3)));
        assert_eq!(
            (s.master, synced(&s)),
            (Some(0), vec![0, 1]),
            "A was synced and playing; B stays synced"
        );
        // B's new track (90 BPM) takes A's tempo, in half time: 64 BPM.
        assert!((bpm(&s, 1, 7_000_000) * 2.0 - 128.0).abs() < 1e-9);
        // With SYNC off, B no longer drags A.
        go(&mut s, 7_500_000, Action::Sync { deck: 1, on: false });
        go(
            &mut s,
            8_000_000,
            Action::Tempo {
                deck: 1,
                tempo: 1.2,
            },
        );
        assert!(
            (bpm(&s, 0, 8_000_000) - 128.0).abs() < 1e-9,
            "B no longer drags A"
        );
        // Nothing plays: the stopped master stays, until another deck starts.
        go(&mut s, 9_000_000, Action::Pause { deck: 0 });
        assert_eq!(s.master, Some(0));
        go(&mut s, 10_000_000, Action::Play { deck: 1 });
        assert_eq!(s.master, Some(1));
        // B isn't synced, A is: A takes B's tempo, where nobody hears it.
        assert_eq!(synced(&s), [0]);
        assert!((bpm(&s, 0, 10_000_000) - 90.0 * 1.2).abs() < 1e-9);
        // The master ejected, with nothing playing: the synced deck leads.
        go(&mut s, 11_000_000, Action::Pause { deck: 1 });
        go(&mut s, 11_000_000, Action::Eject { deck: 1 });
        assert_eq!(s.master, Some(0));
        // With nothing synced, an ejected master leaves no master, and the
        // next deck to start becomes it.
        go(&mut s, 11_500_000, grid_load(1, 4, 120.0, 0.0));
        go(&mut s, 11_500_000, Action::Sync { deck: 0, on: false });
        go(&mut s, 11_500_000, Action::Eject { deck: 0 });
        assert_eq!(s.master, None);
        go(&mut s, 12_000_000, Action::Play { deck: 1 });
        assert_eq!(s.master, Some(1));
    }

    /// A room to try things in: the decks that have a BPM are loaded with a
    /// 300 s track each, its first beat a little later on each.
    struct Booth {
        s: RoomState,
        t: i64,
        seq: u64,
    }

    impl Booth {
        fn new(bpms: [f64; DECKS]) -> Self {
            let mut b = Booth {
                s: RoomState::default(),
                t: 0,
                seq: 0,
            };
            for (d, bpm) in bpms.into_iter().enumerate().filter(|x| x.1 > 0.0) {
                b.go(0.0, grid_load(d as u8, d as u8 + 1, bpm, 0.11 * d as f64));
            }
            b
        }

        /// `secs` later, somebody does this.
        fn go(&mut self, secs: f64, action: Action) {
            self.t += (secs * 1e6) as i64;
            self.seq += 1;
            let before = self.s;
            self.s.apply(&ev(self.t, 1, self.seq, action.clone()));
            // Only a DJ turns a deck's SYNC off.
            for d in 0..DECKS {
                let off = action
                    == Action::Sync {
                        deck: d as u8,
                        on: false,
                    };
                assert!(off || !before.decks[d].synced || self.s.decks[d].synced);
            }
            match self.s.master {
                Some(m) => assert!(has_beat(&self.s.decks[m as usize])),
                None => assert!(synced(&self.s).iter().all(|&d| !has_beat(&self.s.decks[d]))),
            }
        }

        fn play(&mut self, deck: u8) {
            self.go(1.0, Action::Play { deck });
        }
        fn pause(&mut self, deck: u8) {
            self.go(1.0, Action::Pause { deck });
        }
        fn sync(&mut self, deck: u8, on: bool) {
            self.go(1.0, Action::Sync { deck, on });
        }
        fn master(&mut self, deck: u8) {
            self.go(1.0, Action::Master { deck });
        }
        fn tempo(&mut self, deck: u8, tempo: f64) {
            self.go(1.0, Action::Tempo { deck, tempo });
        }

        /// The master, and the decks whose SYNC is lit.
        fn lit(&self) -> (Option<u8>, Vec<usize>) {
            (self.s.master, synced(&self.s))
        }

        /// What can be heard of a deck, now and later.
        fn heard(&self, d: usize) -> (bool, f64, f64, f64) {
            let st = &self.s.decks[d];
            let at = |t| st.position_at(t);
            (st.playing, st.tempo, at(self.t), at(self.t + 7_654_321))
        }

        /// Decks `x` and `y` play the same BPM, on the same beats.
        fn locked(&self, x: usize, y: usize) -> bool {
            let t = self.t + 5_000_000;
            (bpm(&self.s, x, t) - bpm(&self.s, y, t)).abs() < 1e-9
                && phase_gap(&self.s, x, y, t).abs() < 1e-6
        }
    }

    /// A ±100% tempo fader reaches tempo 0 (stopped) and 2.0 (double
    /// speed): those are the room's limits, synced or not, and nothing
    /// divides by the tempo on the way.
    #[test]
    fn tempos_of_0_and_2_are_the_rooms_limits() {
        let mut b = Booth::new([128.0, 128.0, 120.0, 0.0]);
        b.play(0);
        b.play(1);
        b.play(2);
        // Past the limits, and not a number.
        b.tempo(0, 3.0);
        assert_eq!(b.s.decks[0].tempo, TEMPO_MAX);
        b.tempo(0, -1.0);
        assert_eq!(b.s.decks[0].tempo, TEMPO_MIN);
        b.tempo(0, f64::NAN);
        assert_eq!(b.s.decks[0].tempo, TEMPO_MIN);

        // Stopped by its tempo: still playing, and still the master, but it
        // doesn't move or make a sound, and with key lock off has no key.
        let (t, later) = (b.t, b.t + 5_000_000);
        let mut st = b.s.decks[0];
        assert!(st.playing && st.live_at(later));
        assert_eq!(b.s.master, Some(0));
        assert_eq!(st.position_at(t), st.position_at(later));
        assert!(!st.sounding_at(later));
        assert_eq!(st.effective_bpm_at(later), Some(0.0));
        assert_eq!(st.next_tempo_change(t, 60_000_000), None);
        st.key = 9;
        assert_eq!(st.sounding_key(), Some(9));
        st.key_lock = false;
        assert_eq!(st.sounding_key(), None);
        // At double speed it's an octave up: the same key.
        st.tempo = TEMPO_MAX;
        assert_eq!(st.sounding_key(), Some(9));

        // Synced to a master that's stopped by its tempo: stopped too, and
        // locked to it as it comes back (with both at 0, nothing to choose
        // half or double time by).
        b.sync(1, true);
        assert_eq!(b.lit(), (Some(0), vec![0, 1]));
        assert_eq!(b.s.decks[1].tempo, TEMPO_MIN);
        b.tempo(0, TEMPO_MIN);
        assert_eq!(b.s.decks[1].tempo, TEMPO_MIN);
        b.tempo(1, TEMPO_MIN);
        assert_eq!(b.s.decks[0].tempo, TEMPO_MIN);
        b.tempo(0, 1.5);
        assert_eq!(b.s.decks[1].tempo, 1.5);
        assert!(b.locked(0, 1));
        // Up to double speed, together.
        b.tempo(1, TEMPO_MAX);
        assert_eq!(b.s.decks[0].tempo, TEMPO_MAX);
        assert!(b.locked(0, 1));
        assert!((bpm(&b.s, 0, b.t) - 256.0).abs() < 1e-9);

        // A deck stopped by its tempo, synced: it takes the master's BPM.
        b.tempo(2, TEMPO_MIN);
        b.sync(2, true);
        assert!((b.s.decks[2].tempo - TEMPO_MAX * 128.0 / 120.0 / 2.0).abs() < 1e-9);
        assert!((bpm(&b.s, 2, b.t) * 2.0 - 256.0).abs() < 1e-9, "half time");
        for d in &b.s.decks {
            assert!(d.tempo.is_finite() && d.position_at(b.t + 1_000_000).is_finite());
        }
    }

    #[test]
    fn the_first_deck_to_play_becomes_the_master() {
        let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
        assert_eq!(b.lit(), (None, vec![]));
        // Holding CUE, or a hot cue, on a stopped deck isn't playing.
        b.go(1.0, Action::CueDown { deck: 1 });
        assert!(b.s.decks[1].cue_preview);
        assert_eq!(b.s.master, None);
        b.go(1.0, Action::CueUp { deck: 1 });
        b.go(1.0, Action::HotCue { deck: 1, slot: 0 });
        b.go(1.0, Action::HotCue { deck: 1, slot: 0 });
        assert!(b.s.decks[1].cue_preview);
        assert_eq!(b.s.master, None);
        // PLAY while holding it is.
        b.play(1);
        assert_eq!(b.lit(), (Some(1), vec![]));
        b.go(1.0, Action::HotCueUp { deck: 1, slot: 0 });
        assert!(b.s.decks[1].playing);
        // The second deck to play changes nothing.
        b.play(0);
        assert_eq!(b.lit(), (Some(1), vec![]));

        // A track with no beat can't lead; once its grid is set it does.
        let mut b = Booth::new([0.0, 124.0, 0.0, 0.0]);
        b.go(0.0, grid_load(0, 9, 0.0, 0.0));
        b.play(0);
        assert_eq!(b.s.master, None);
        b.go(1.0, set_grid(0, 9, two_tempo_grid()));
        assert_eq!(b.s.master, Some(0));
        // And if it's taken away again, it doesn't.
        b.go(
            1.0,
            Action::SetGrid {
                deck: 0,
                track: tid(9),
                grid: None,
            },
        );
        assert_eq!(b.s.master, None);
    }

    #[test]
    fn sync_lights_both_decks_and_never_syncs_the_master_to_another() {
        let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
        b.play(0);
        // SYNC on the master, which nobody follows: nothing at all.
        let before = b.s.digest();
        assert_eq!((b.s.sync_target(0), b.s.can_sync(0)), (None, false));
        b.sync(0, true);
        assert_eq!(b.s.digest(), before);
        // SYNC on the other deck: both light. Only that deck moved.
        assert_eq!((b.s.sync_target(1), b.s.can_sync(1)), (Some(0), true));
        let a = b.heard(0);
        b.sync(1, true);
        assert_eq!(b.lit(), (Some(0), vec![0, 1]));
        assert_eq!(b.s.decks[0].tempo, a.1);
        assert!((bpm(&b.s, 1, b.t) - 128.0).abs() < 1e-9);
        b.play(1);
        assert!(b.locked(1, 0));
        // SYNC on it again (the partner pressed it too): the same.
        b.sync(1, true);
        assert_eq!(b.lit(), (Some(0), vec![0, 1]));
        assert!(b.locked(1, 0));
        // Either deck's tempo moves both.
        b.tempo(0, 1.02);
        assert!(b.locked(1, 0));
        b.tempo(1, 1.0);
        assert!(b.locked(1, 0) && (bpm(&b.s, 0, b.t) - 124.0).abs() < 1e-9);
        // A master that nobody follows carries nobody.
        b.sync(1, false);
        b.tempo(0, 1.04);
        assert_eq!((b.s.decks[0].tempo, b.s.decks[1].tempo), (1.04, 1.0));
    }

    #[test]
    fn sync_off_goes_back_to_the_tracks_own_bpm_without_moving_the_playhead() {
        let start = || {
            let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
            for d in 0..3 {
                b.play(d);
            }
            b.tempo(0, 1.03);
            b.sync(1, true);
            b.sync(2, true);
            assert_eq!(b.lit(), (Some(0), vec![0, 1, 2]));
            b
        };
        // Off on a deck that isn't synced: nothing.
        let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
        b.play(0);
        b.tempo(1, 0.97);
        let before = b.s.digest();
        b.sync(1, false);
        assert_eq!(b.s.digest(), before);

        // Off on a follower: only it changes, to exactly its own BPM.
        for how in 0..3 {
            let mut b = start();
            match how {
                // Bent, or rolling, at that moment.
                1 => b.go(
                    1.0,
                    Action::Bend {
                        deck: 1,
                        bend: 0.04,
                    },
                ),
                2 => b.go(1.0, roll(1, 1.0, true)),
                _ => {}
            }
            let others = (b.heard(0), b.heard(2));
            let t = b.t + 1_000_000;
            let (was, under) = (
                b.s.decks[1].position_at(t),
                b.s.decks[1].slip_position_at(t),
            );
            let gen = b.s.decks[1].gen;
            b.sync(1, false);
            let d = b.s.decks[1];
            assert_eq!(d.tempo, 1.0);
            assert!((d.position_at(t) - was).abs() < 1e-9, "{how}");
            assert!((d.slip_position_at(t) - under).abs() < 1e-9, "{how}");
            assert_eq!(d.gen, gen, "no jump");
            assert_eq!(b.lit(), (Some(0), vec![0, 2]));
            let (a, c) = (b.heard(0), b.heard(2));
            assert!((a.1, c.1) == (others.0 .1, others.1 .1));
            assert!(b.locked(2, 0));
        }

        // Off on the master: a synced deck that's playing leads the rest,
        // which keep their tempo.
        let mut b = start();
        let tempo = b.s.decks[1].tempo;
        b.sync(0, false);
        assert_eq!(b.s.decks[0].tempo, 1.0);
        assert_eq!(b.lit(), (Some(1), vec![1, 2]));
        assert_eq!(b.s.decks[1].tempo, tempo);
        assert!(b.locked(2, 1));
        // A goes its own way now, and isn't dragged.
        b.tempo(1, 1.0);
        assert_eq!(b.s.decks[0].tempo, 1.0);
        assert!(b.locked(2, 1));
        // Off on one of the last two: the other stays synced, leads, and
        // keeps its tempo.
        b.tempo(1, 1.01);
        b.sync(1, false);
        assert_eq!(b.lit(), (Some(2), vec![2]));
        assert_eq!(b.s.decks[1].tempo, 1.0);
        assert!((bpm(&b.s, 2, b.t) - 124.0 * 1.01).abs() < 1e-9);
        assert!(b.s.decks.iter().all(|d| d.playing == d.track.is_some()));
    }

    #[test]
    fn sync_off_on_the_only_deck_playing_leaves_it_the_master() {
        // B and C are synced to A, stopped and waiting. SYNC off on A: it's
        // what the room hears, so it still leads, B and C stay synced, and
        // they take A's own BPM.
        let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
        b.play(0);
        b.sync(1, true);
        b.sync(2, true);
        b.tempo(0, 1.02);
        b.sync(0, false);
        assert_eq!(b.lit(), (Some(0), vec![1, 2]));
        for d in 0..3 {
            assert!((bpm(&b.s, d, b.t) - 128.0).abs() < 1e-9, "deck {d}");
        }
        // A's tempo still carries them, and theirs A.
        b.tempo(0, 1.01);
        assert!((bpm(&b.s, 2, b.t) - 128.0 * 1.01).abs() < 1e-9);
        b.tempo(1, 1.0);
        assert!((bpm(&b.s, 0, b.t) - 124.0).abs() < 1e-9);
        // SYNC on A: synced again, and nothing moves.
        let tempo = b.s.decks[0].tempo;
        b.sync(0, true);
        assert_eq!(b.lit(), (Some(0), vec![0, 1, 2]));
        assert_eq!(b.s.decks[0].tempo, tempo);
        // All stopped: the master passes to a deck that's still synced.
        let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
        b.sync(1, true);
        b.sync(2, true);
        let first = b.s.master.unwrap();
        b.sync(first, false);
        let left: Vec<usize> = (0..3).filter(|&d| d != first as usize).collect();
        assert_eq!(b.lit(), (Some(left[0] as u8), left));
    }

    #[test]
    fn the_master_button_moves_the_master() {
        let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
        for d in 0..3 {
            b.play(d);
        }
        // With nothing synced, it only moves: nothing changes tempo.
        let before: Vec<_> = (0..3).map(|d| b.s.decks[d]).collect();
        b.master(2);
        assert_eq!(b.lit(), (Some(2), vec![]));
        assert_eq!(b.s.decks[..3], before);
        // On the master: nothing. On a deck with no track or no beat: nothing.
        b.go(0.0, grid_load(3, 9, 0.0, 0.0));
        let before = b.s.digest();
        b.master(2);
        b.master(3);
        assert_eq!(b.s.digest(), before);
        assert!(!b.s.can_lead(3));

        // Between decks that are locked together, nothing can be heard: not
        // even a nudge the DJ had given one of them goes.
        b.sync(0, true);
        b.go(
            1.0,
            Action::Nudge {
                deck: 0,
                delta: 0.012,
            },
        );
        let before: Vec<_> = (0..3).map(|d| b.s.decks[d]).collect();
        b.master(0);
        assert_eq!(b.lit(), (Some(0), vec![0, 2]));
        assert_eq!(b.s.decks[..3], before);
        // To a deck that wasn't synced: it joins, keeping its tempo and its
        // place, and the others match it, on the beat. The old master follows.
        let one = b.s.decks[1];
        b.master(1);
        assert_eq!(b.lit(), (Some(1), vec![0, 1, 2]));
        assert_eq!(b.s.decks[1].tempo, one.tempo);
        assert_eq!(b.s.decks[1].position_at(b.t), one.position_at(b.t));
        assert!(b.locked(0, 1) && b.locked(2, 1));
        assert!((bpm(&b.s, 0, b.t) - 124.0).abs() < 1e-9);
        // The deck that gave it up can be unsynced on its own.
        b.sync(0, false);
        assert_eq!(b.lit(), (Some(1), vec![1, 2]));
        assert_eq!(b.s.decks[0].tempo, 1.0);
    }

    #[test]
    fn a_stopped_deck_can_be_made_the_master() {
        let mut b = Booth::new([128.0, 124.0, 126.0, 140.0]);
        b.play(0);
        b.master(1);
        assert_eq!(b.lit(), (Some(1), vec![]));
        // It's what the DJ asked for, so whatever else happens or starts it
        // stays, until it has played and stopped.
        b.play(2);
        b.go(1.0, Action::Crossfader { v: 0.3 });
        b.go(1.0, Action::CueDown { deck: 1 });
        b.go(1.0, Action::CueUp { deck: 1 });
        assert_eq!(b.s.master, Some(1));
        b.play(1);
        b.play(3);
        assert_eq!(b.s.master, Some(1));
        b.pause(1);
        assert_eq!(b.s.master, Some(0), "playing longest");
        b.play(1);
        assert_eq!(b.s.master, Some(0));

        // With decks synced, the stopped deck joins them. Playing decks take
        // its BPM, and don't jump: it has no beat to be on until it plays.
        let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
        b.play(0);
        b.sync(1, true);
        b.play(1);
        let at = b.s.decks[0].position_at(b.t + 1_000_000);
        b.go(1.0, Action::Seek { deck: 2, pos: 33.3 });
        b.go(0.0, Action::Master { deck: 2 });
        assert_eq!(b.lit(), (Some(2), vec![0, 1, 2]));
        assert_eq!(b.s.decks[0].position_at(b.t), at);
        for d in 0..2 {
            assert!((bpm(&b.s, d, b.t) - 126.0).abs() < 1e-9);
        }
        assert!(b.locked(1, 0));
        // Started, it starts on their beat.
        b.play(2);
        assert!(b.locked(2, 0) && b.locked(1, 2));
        // Ejected before it has played, it's gone, pick or no pick.
        let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
        b.play(0);
        b.master(1);
        b.go(1.0, Action::Eject { deck: 1 });
        assert_eq!(b.s.master, Some(0));
        b.play(0);
        assert!(!b.s.master_picked);
    }

    #[test]
    fn the_master_passes_to_the_deck_playing_longest() {
        // B, then D, then C play after A. A stops: B has played longest, but
        // D is synced.
        let mut b = Booth::new([128.0, 124.0, 126.0, 140.0]);
        for d in [0, 1, 3, 2] {
            b.play(d);
        }
        b.sync(3, true);
        b.pause(0);
        // The master that stopped stays synced, and follows D.
        assert_eq!(b.lit(), (Some(3), vec![0, 3]));
        assert!((bpm(&b.s, 3, b.t) - 128.0).abs() < 1e-9, "keeps its tempo");
        // None of the synced decks playing: the one that's been playing
        // longest, and they take its tempo. A pause and PLAY starts B's time
        // again.
        b.pause(1);
        b.play(1);
        b.pause(3);
        assert_eq!(b.lit(), (Some(2), vec![0, 3]));
        for d in [0, 3] {
            assert!((bpm(&b.s, d, b.t) - 126.0).abs() < 1e-9, "deck {d}");
        }
        b.pause(2);
        assert_eq!(b.s.master, Some(1));
        // Nothing else plays: it stays, and SYNC on another deck follows it.
        b.pause(1);
        assert_eq!(b.s.master, Some(1));
        assert_eq!(b.s.sync_target(0), Some(1));
        // A CUE preview elsewhere doesn't take it; a real start does.
        b.go(1.0, Action::Seek { deck: 0, pos: 0.0 });
        b.go(1.0, Action::CueDown { deck: 0 });
        assert!(b.s.decks[0].cue_preview);
        assert_eq!(b.s.master, Some(1));
        b.play(0);
        assert_eq!(b.s.master, Some(0));
        // A deck with no beat isn't a candidate.
        b.go(1.0, grid_load(3, 9, 0.0, 0.0));
        b.play(3);
        b.pause(0);
        assert_eq!(b.s.master, Some(0));
    }

    #[test]
    fn a_stopped_master_stays_synced_and_follows_the_next_one() {
        let mut b = Booth::new([128.0, 124.0, 126.0, 140.0]);
        for d in 0..3 {
            b.play(d);
        }
        b.sync(1, true);
        b.sync(2, true);
        b.pause(0);
        assert_eq!(b.lit(), (Some(1), vec![0, 1, 2]));
        // Still synced, its tempo carries the others, as on any synced deck.
        b.tempo(0, 1.07);
        assert!((bpm(&b.s, 1, b.t) - 128.0 * 1.07).abs() < 1e-9 && b.locked(2, 1));
        // A new track on it: still synced, at the master's tempo, and on its
        // beat when it starts.
        b.go(1.0, grid_load(0, 9, 120.0, 0.3));
        assert_eq!(b.lit(), (Some(1), vec![0, 1, 2]));
        assert!((bpm(&b.s, 0, b.t) - 128.0 * 1.07).abs() < 1e-9);
        b.go(1.0, Action::Seek { deck: 0, pos: 20.0 });
        b.play(0);
        assert_eq!(b.lit(), (Some(1), vec![0, 1, 2]));
        assert!(b.locked(0, 1));
        // With SYNC off, it can be prepared without dragging the others.
        b.pause(0);
        b.sync(0, false);
        b.tempo(0, 1.03);
        assert!((bpm(&b.s, 1, b.t) - 128.0 * 1.07).abs() < 1e-9);
        b.sync(0, true);
        b.play(0);
        assert!(b.locked(0, 1));
        // A new track on the master: pull its fader down, load it. C has
        // played longest; B stays synced and takes C's tempo, in double
        // time (90 BPM against 137).
        b.go(1.0, Action::Volume { deck: 1, v: 0.0 });
        b.go(1.0, grid_load(1, 10, 90.0, 0.0));
        assert_eq!(b.lit(), (Some(2), vec![0, 1, 2]));
        assert!(b.locked(0, 2));
        assert!((bpm(&b.s, 1, b.t) * 2.0 - bpm(&b.s, 2, b.t)).abs() < 1e-9);
        // None of the synced decks plays, and D, which isn't synced, starts:
        // it leads, and they stay synced and take its tempo.
        b.pause(0);
        b.pause(2);
        assert_eq!(b.lit(), (Some(2), vec![0, 1, 2]), "nothing plays");
        b.play(3);
        assert_eq!(b.lit(), (Some(3), vec![0, 1, 2]));
        for d in [0, 2] {
            assert!((bpm(&b.s, d, b.t) - 140.0).abs() < 1e-9, "deck {d}");
        }
        assert!((bpm(&b.s, 1, b.t) * 2.0 - 140.0).abs() < 1e-9);
        // D's tempo carries them, and theirs D, though its SYNC is off.
        b.tempo(3, 1.05);
        assert!((bpm(&b.s, 2, b.t) - 147.0).abs() < 1e-9);
        b.tempo(2, 1.0);
        assert!((bpm(&b.s, 3, b.t) - 126.0).abs() < 1e-9);
        // C starts on D's beat.
        b.play(2);
        assert!(b.locked(2, 3));
    }

    #[test]
    fn decks_synced_while_stopped_start_together_whichever_goes_first() {
        // Nothing has played: SYNC on B takes A, across from it.
        for first in [0u8, 1] {
            let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
            b.sync(1, true);
            assert_eq!(b.lit(), (Some(0), vec![0, 1]));
            // Cued somewhere else, off the beat.
            b.go(1.0, Action::Seek { deck: 0, pos: 8.2 });
            b.go(
                1.0,
                Action::Seek {
                    deck: 1,
                    pos: 12.71,
                },
            );
            // The first to start starts where it's cued, and leads.
            let cued = [8.2, 12.71][first as usize];
            b.play(first);
            assert_eq!(b.s.decks[first as usize].position_at(b.t), cued);
            assert_eq!(b.lit(), (Some(first), vec![0, 1]));
            // The other starts on its beat.
            b.go(1.234, Action::Play { deck: first ^ 1 });
            assert_eq!(b.lit(), (Some(first), vec![0, 1]));
            assert!(b.locked(0, 1));
        }
    }

    #[test]
    fn a_master_that_runs_out_hands_over() {
        let mut b = Booth::new([128.0, 124.0, 126.0, 0.0]);
        b.play(0);
        b.sync(1, true);
        b.play(1);
        b.play(2);
        b.go(
            1.0,
            Action::Seek {
                deck: 0,
                pos: 290.0,
            },
        );
        b.go(0.0, Action::Seek { deck: 1, pos: 10.0 });
        assert_eq!(b.lit(), (Some(0), vec![0, 1]));
        let end = b.t + 10_000_000;
        assert!(!b.s.master_due(end - 2_000_000));
        assert!(b.s.master_due(end + 100_000));
        // Nothing happens by itself; any event after that hands over, before
        // it does what it does (SYNC on C: C goes on B's beat, not on A's,
        // where it stands).
        b.go(11.0, Action::Sync { deck: 2, on: true });
        assert!(b.s.decks[0].playing);
        assert_eq!(b.lit(), (Some(1), vec![0, 1, 2]), "A stays synced");
        assert!(b.locked(2, 1));
        assert!(!b.s.master_due(b.t + 1_000_000));
        // So does the Relock the host sends for it, and nobody touched A.
        let touched = |s: &RoomState| s.decks[0].last_touch;
        let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
        b.play(0);
        b.play(1);
        b.go(
            1.0,
            Action::Seek {
                deck: 0,
                pos: 299.0,
            },
        );
        b.s.decks[0].last_touch = 7;
        b.go(3.0, Action::Relock { deck: 0 });
        assert_eq!((b.s.master, touched(&b.s)), (Some(1), 7));
        // Looping, rolling or held, it doesn't run out.
        for how in 0..3 {
            let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
            b.play(0);
            b.play(1);
            b.go(
                1.0,
                Action::Seek {
                    deck: 0,
                    pos: 299.0,
                },
            );
            b.go(
                0.0,
                match how {
                    0 => Action::BeatLoop {
                        deck: 0,
                        beats: 1.0,
                    },
                    1 => roll(0, 1.0, true),
                    _ => Action::JogTouch {
                        deck: 0,
                        down: true,
                        spin: 0.0,
                    },
                },
            );
            b.go(5.0, Action::Crossfader { v: 0.2 });
            assert_eq!(b.s.master, Some(0), "{how}");
        }
        // With nothing else playing it stays, and played again it still is.
        let mut b = Booth::new([128.0, 124.0, 0.0, 0.0]);
        b.play(0);
        b.go(
            1.0,
            Action::Seek {
                deck: 0,
                pos: 299.0,
            },
        );
        b.go(5.0, Action::Crossfader { v: 0.2 });
        assert_eq!(b.s.master, Some(0));
        // PLAY on a deck at its end doesn't take it.
        b.go(
            1.0,
            Action::Seek {
                deck: 1,
                pos: 300.0,
            },
        );
        b.play(1);
        assert_eq!(b.s.master, Some(0));
        b.go(1.0, Action::Seek { deck: 1, pos: 5.0 });
        assert_eq!(b.s.master, Some(1));
    }

    #[test]
    fn the_master_finds_the_beat_of_the_decks_that_follow_it() {
        // Half and double time, with the master changing hands.
        let mut b = Booth::new([174.0, 87.5, 0.0, 0.0]);
        b.play(0);
        b.sync(1, true);
        b.play(1);
        assert!((b.s.decks[1].tempo - 87.0 / 87.5).abs() < 1e-9);
        b.master(1);
        assert_eq!(b.lit(), (Some(1), vec![0, 1]));
        assert!(beat_offset(&b.s, b.t, 2.0).abs() < 1e-6);
        b.tempo(1, 1.0);
        assert!((bpm(&b.s, 0, b.t) - 175.0).abs() < 1e-9);
        assert!(beat_offset(&b.s, b.t, 2.0).abs() < 1e-6);
        // The master leaves a ¼-beat loop: back on the beat of the others.
        b.go(
            1.0,
            Action::BeatLoop {
                deck: 1,
                beats: 0.25,
            },
        );
        b.go(1.23, Action::Reloop { deck: 1 });
        let (x, y) = (&b.s.decks[0], &b.s.decks[1]);
        let t = b.t + 3_000_000;
        let gap = x.beat_phase(0.5, t) - y.beat_phase(1.0, t);
        assert!((gap * 2.0 - (gap * 2.0).round()).abs() < 1e-6, "{gap}");
    }

    #[test]
    fn a_master_tempo_change_carries_every_synced_deck() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        s.apply(&ev(0, 1, 2, set_grid(0, 1, two_tempo_grid())));
        s.apply(&ev(0, 1, 3, grid_load(1, 3, 128.0, 0.0)));
        s.apply(&ev(0, 1, 4, grid_load(3, 4, 64.0, 0.0)));
        for (i, deck) in [0u8, 1, 3].into_iter().enumerate() {
            s.apply(&ev(0, 1, 5 + i as u64, Action::Play { deck }));
        }
        // B syncs to A across the crossfader, so A is the master; D follows it.
        s.apply(&ev(0, 1, 9, Action::Sync { deck: 1, on: true }));
        s.apply(&ev(0, 1, 10, Action::Sync { deck: 3, on: true }));
        assert_eq!(s.master, Some(0));
        // A reaches its 125 BPM section: B follows, and D at half time.
        s.apply(&ev(20_500_000, 1, 11, Action::Relock { deck: 0 }));
        assert!((bpm(&s, 1, 21_000_000) - 125.0).abs() < 1e-9);
        assert!((bpm(&s, 3, 21_000_000) - 62.5).abs() < 1e-9);
    }

    #[test]
    fn keys_compare_with_the_deck_being_mixed_against() {
        let mut s = RoomState::default();
        assert_eq!(s.mix_partner(0), None);
        for d in 0..4 {
            s.apply(&ev(0, 1, 1 + d as u64, grid_load(d, d + 1, 120.0, 0.0)));
        }
        // Nothing playing: the deck across the crossfader.
        assert_eq!(s.mix_partner(0), Some(1));
        assert_eq!(s.mix_partner(3), Some(2));
        // A deck that's playing.
        s.apply(&ev(0, 1, 5, Action::Play { deck: 3 }));
        assert_eq!(s.mix_partner(0), Some(3));
        // It's the sync master, synced to or not.
        assert_eq!(s.master, Some(3));
        s.apply(&ev(0, 1, 6, Action::Sync { deck: 1, on: true }));
        assert_eq!(s.mix_partner(0), Some(3));
        // The master itself looks at what's playing, then across.
        assert_eq!(s.mix_partner(3), Some(2));
        s.apply(&ev(0, 1, 7, Action::Play { deck: 1 }));
        assert_eq!(s.mix_partner(3), Some(1));
        // Not across from a deck that's playing, but against the master.
        assert_eq!(s.mix_partner(0), Some(3));
    }

    #[test]
    fn match_key_matches_the_master() {
        // C minor, A minor and D major on A, B and C; D is in an unknown key.
        let mut b = Booth::new([0.0; 4]);
        for (deck, key) in [(0u8, 12), (1, 21), (2, 2), (3, -1)] {
            let load = Action::Load {
                deck,
                track: tid(deck + 1),
                duration: 300.0,
                cue: 0.0,
                grid: BeatGrid::new(0.0, 120.0 + deck as f64).map(Box::new),
                key,
                hot_cues: None,
            };
            b.go(0.0, load);
        }
        let targets =
            |b: &Booth| -> [Option<usize>; 4] { std::array::from_fn(|d| b.s.key_target(d)) };
        // Nothing has played: the deck each is mixed with.
        assert_eq!(targets(&b), [Some(1), Some(0), Some(3), Some(2)]);
        assert_eq!(b.s.key_match(1), Some(3), "A minor up to C minor");
        // The first track playing is the master: everybody matches it, synced
        // or not, whatever else plays. It matches nobody.
        b.play(1);
        b.play(2);
        assert_eq!(targets(&b), [Some(1), None, Some(1), Some(1)]);
        assert_eq!(b.s.key_match(0), Some(-3));
        assert_eq!(b.s.key_match(1), None);
        assert_eq!(
            b.s.key_match(2),
            Some(-2),
            "D major to C, A minor's relative"
        );
        assert_eq!(b.s.key_match(3), None, "its own key isn't known");
        // As the master sounds: its key shift, and its tempo off key lock.
        b.go(
            1.0,
            Action::KeyShift {
                deck: 1,
                semitones: 2,
            },
        );
        assert_eq!(b.s.key_match(0), Some(-1), "B minor");
        b.go(1.0, Action::KeyLock { deck: 1, on: false });
        b.tempo(1, 2f64.powf(1.0 / 12.0));
        assert_eq!(b.s.key_match(0), Some(0), "C minor");
        // A key shift by hand is a one-off: later changes don't follow, and
        // neither SYNC nor SYNC off touches it (key sync is what follows).
        b.go(
            1.0,
            Action::KeyShift {
                deck: 0,
                semitones: 5,
            },
        );
        b.go(
            1.0,
            Action::KeyShift {
                deck: 1,
                semitones: 0,
            },
        );
        b.sync(0, true);
        b.sync(0, false);
        assert_eq!(b.s.decks[0].key_shift, 5);
        // MASTER moves it.
        b.master(0);
        assert_eq!(targets(&b), [None, Some(0), Some(0), Some(0)]);
        assert_eq!(b.s.key_match(2), Some(6), "C minor up 5 is F minor");
        // The master's key isn't known: nothing to match, not another deck.
        b.master(3);
        assert_eq!(targets(&b), [Some(3), Some(3), Some(3), None]);
        assert!((0..4).all(|d| b.s.key_match(d).is_none()));
        // Ejected, it hands over to what's been playing longest.
        b.go(1.0, Action::Eject { deck: 3 });
        assert_eq!(targets(&b), [Some(1), None, Some(1), Some(1)]);
        b.pause(1);
        assert_eq!(b.s.key_target(1), Some(2));
        // The master's own readout still compares with what it's mixed with.
        assert_eq!(b.s.mix_partner(2), Some(0));
        // Nothing left to match.
        let mut b = Booth::new([0.0; 4]);
        b.go(0.0, grid_load(0, 1, 120.0, 0.0));
        assert_eq!((b.s.key_target(0), b.s.key_match(0)), (None, None));
    }

    /// A track in `key` on each deck, with a beatgrid if `grid`.
    fn keyed(b: &mut Booth, keys: [i8; DECKS], grid: bool) {
        for (deck, key) in (0u8..).zip(keys) {
            let load = Action::Load {
                deck,
                track: tid(deck + 1),
                duration: 300.0,
                cue: 0.0,
                grid: BeatGrid::new(0.0, 120.0 + deck as f64)
                    .filter(|_| grid)
                    .map(Box::new),
                key,
                hot_cues: None,
            };
            b.go(0.0, load);
        }
    }

    /// Deck `d`'s key shift, key lock and key sync.
    fn key_of(b: &Booth, d: usize) -> (i8, bool, bool) {
        let st = &b.s.decks[d];
        (st.key_shift, st.key_lock, st.key_synced)
    }

    #[test]
    fn key_sync_keeps_matching_the_master() {
        // C minor, A minor and D major on A, B and C; D is in an unknown key.
        let mut b = Booth::new([0.0; 4]);
        keyed(&mut b, [12, 21, 2, -1], true);
        b.play(0);
        let sync = |b: &mut Booth, deck: u8, on: bool| b.go(1.0, Action::KeySync { deck, on });
        // Key lock goes on with it.
        b.go(1.0, Action::KeyLock { deck: 1, on: false });
        sync(&mut b, 1, true);
        assert_eq!(key_of(&b, 1), (3, true, true), "A minor up to C minor");
        // The master's key shift: D minor.
        b.go(
            1.0,
            Action::KeyShift {
                deck: 0,
                semitones: 2,
            },
        );
        assert_eq!(key_of(&b, 1), (5, true, true));
        // Its tempo, with its key lock off: E flat minor.
        b.go(1.0, Action::KeyLock { deck: 0, on: false });
        assert_eq!(key_of(&b, 1).0, 5);
        b.tempo(0, 2f64.powf(1.0 / 12.0));
        assert_eq!(key_of(&b, 1).0, 6);
        // Not a pitch bend or a nudge, which would take it to E minor.
        b.go(
            1.0,
            Action::Bend {
                deck: 0,
                bend: 0.04,
            },
        );
        assert_eq!(b.s.decks[0].sounding_key(), Some(16));
        assert_eq!(key_of(&b, 1).0, 6);
        b.go(0.1, Action::Bend { deck: 0, bend: 0.0 });
        // Another master: D major, whose relative is B minor.
        b.master(2);
        assert_eq!(key_of(&b, 1), (2, true, true));
        // A new track on the master hands it back to A, and B follows.
        b.go(
            1.0,
            Action::Load {
                deck: 2,
                track: tid(9),
                duration: 300.0,
                cue: 0.0,
                grid: BeatGrid::new(0.0, 122.0).map(Box::new),
                key: 7,
                hot_cues: None,
            },
        );
        assert_eq!(b.s.master, Some(0));
        assert_eq!(key_of(&b, 1), (6, true, true));
        // Made the master itself, it has nothing to follow: key sync ends,
        // and it stays in its key.
        b.master(1);
        assert_eq!(key_of(&b, 1), (6, true, false));
        assert_eq!(key_of(&b, 0), (2, false, false), "the old master");
        b.master(0);
        // The hand wins: a key shift ends key sync, and stays.
        sync(&mut b, 1, true);
        assert!(key_of(&b, 1).2);
        b.go(
            1.0,
            Action::KeyShift {
                deck: 1,
                semitones: 1,
            },
        );
        assert_eq!(key_of(&b, 1), (1, true, false));
        b.go(
            1.0,
            Action::KeyShift {
                deck: 0,
                semitones: 0,
            },
        );
        assert_eq!(key_of(&b, 1).0, 1);
        // Released, it's back in its own key; key lock stays on.
        sync(&mut b, 1, true);
        assert_eq!(key_of(&b, 1), (4, true, true));
        sync(&mut b, 1, false);
        assert_eq!(key_of(&b, 1), (0, true, false));
        // Key lock off ends it, in the key it's in.
        sync(&mut b, 1, true);
        b.go(1.0, Action::KeyLock { deck: 1, on: false });
        assert_eq!(key_of(&b, 1), (4, false, false));
        // A new track, or none, ends it too.
        sync(&mut b, 1, true);
        b.go(1.0, grid_load(1, 7, 124.0, 0.0));
        assert_eq!(key_of(&b, 1), (0, true, false));
        b.go(
            1.0,
            Action::Load {
                deck: 1,
                track: tid(2),
                duration: 300.0,
                cue: 0.0,
                grid: BeatGrid::new(0.0, 121.0).map(Box::new),
                key: 21,
                hot_cues: None,
            },
        );
        sync(&mut b, 1, true);
        b.go(1.0, Action::Eject { deck: 1 });
        assert_eq!(key_of(&b, 1), (0, true, false));
        // Nothing to match: the master itself, a deck whose key isn't known,
        // or a master whose key isn't.
        for d in [0, 3] {
            let before = key_of(&b, d);
            sync(&mut b, d as u8, true);
            assert_eq!(key_of(&b, d), before, "deck {d}");
        }
        b.master(3);
        sync(&mut b, 0, true);
        assert_eq!(key_of(&b, 0), (0, false, false));
        // Every booth agrees on it.
        let mut on = b.s;
        on.decks[1].key_synced = true;
        assert_ne!(on.digest(), b.s.digest());
    }

    #[test]
    fn key_sync_waits_when_its_deck_goes_away() {
        // A minor on B follows C minor on A, the master; nothing else has a
        // track.
        let mut b = Booth::new([0.0; 4]);
        keyed(&mut b, [12, 21, -1, -1], true);
        b.go(0.0, Action::Eject { deck: 2 });
        b.go(0.0, Action::Eject { deck: 3 });
        b.play(0);
        b.go(1.0, Action::KeySync { deck: 1, on: true });
        assert_eq!(key_of(&b, 1), (3, true, true));
        // A ejected: nothing to follow, so B stays as it is, synced.
        b.pause(0);
        b.go(1.0, Action::Eject { deck: 0 });
        assert_eq!(b.s.key_target(1), None);
        assert_eq!(key_of(&b, 1), (3, true, true));
        // A track in E minor comes: B follows it.
        b.go(
            1.0,
            Action::Load {
                deck: 0,
                track: tid(5),
                duration: 300.0,
                cue: 0.0,
                grid: None,
                key: 16,
                hot_cues: None,
            },
        );
        assert_eq!(key_of(&b, 1), (-5, true, true));
    }

    #[test]
    fn key_sync_chains_settle_and_rings_hold() {
        // C, G and D major, without beatgrids so nothing is the master. B and
        // C play: A follows B, B follows C and C follows B.
        let mut b = Booth::new([0.0; 4]);
        keyed(&mut b, [0, 7, 2, -1], false);
        b.go(0.0, Action::Eject { deck: 3 });
        b.play(1);
        b.play(2);
        assert_eq!(b.s.master_deck(), None);
        let targets: [Option<usize>; 4] = std::array::from_fn(|d| b.s.key_target(d));
        assert_eq!(targets, [Some(1), Some(2), Some(1), Some(2)]);
        let shifts = |b: &Booth| -> [i8; 3] { std::array::from_fn(|d| b.s.decks[d].key_shift) };
        // B to D major, then A to B.
        b.go(1.0, Action::KeySync { deck: 1, on: true });
        b.go(1.0, Action::KeySync { deck: 0, on: true });
        assert_eq!(shifts(&b), [2, -5, 0]);
        // C moved: B and A follow it at once.
        b.go(
            1.0,
            Action::KeyShift {
                deck: 2,
                semitones: 1,
            },
        );
        assert_eq!(shifts(&b), [3, -4, 1]);
        // C follows B now, which follows C: neither has anything else to
        // follow, so they stay as they are, and so does A.
        b.go(1.0, Action::KeySync { deck: 2, on: true });
        assert!((0..3).all(|d| b.s.decks[d].key_synced));
        assert_eq!(shifts(&b), [3, -4, 1]);
        for i in 0..10 {
            b.go(
                0.5,
                Action::Volume {
                    deck: i % 3,
                    v: 0.8,
                },
            );
            assert_eq!(shifts(&b), [3, -4, 1]);
        }
        // B moved by hand: it leaves the ring, and C and A follow it.
        b.go(
            1.0,
            Action::KeyShift {
                deck: 1,
                semitones: -2,
            },
        );
        assert_eq!(shifts(&b), [5, -2, 3]);
        assert_eq!(
            (0..3).map(|d| b.s.decks[d].key_synced).collect::<Vec<_>>(),
            [true, false, true]
        );
        // A room state saved before key sync loads, without it.
        let mut old: serde_json::Value = serde_json::to_value(b.s).unwrap();
        for d in old["decks"].as_array_mut().unwrap() {
            d.as_object_mut().unwrap().remove("key_synced");
        }
        let s: RoomState = serde_json::from_value(old).unwrap();
        assert!(s.decks.iter().all(|d| !d.key_synced));
    }

    #[test]
    fn crossfader_assign_is_room_state() {
        let mut tl = Timeline::new(0);
        assert_eq!(
            tl.latest().xf_assign,
            [XfSide::A, XfSide::B, XfSide::A, XfSide::B]
        );
        let before = tl.latest();
        tl.insert(ev(
            1_000,
            2,
            1,
            Action::XfAssign {
                deck: 2,
                side: XfSide::Thru,
            },
        ));
        let after = tl.latest();
        assert_eq!(after.xf_assign[2], XfSide::Thru);
        assert_eq!(after.decks[2].last_touch, 2);
        assert_ne!(before.digest(), after.digest());
        let json = serde_json::to_string(&tl).unwrap();
        let back: Timeline = serde_json::from_str(&json).unwrap();
        assert_eq!(back.latest(), after);
    }

    #[test]
    fn sync_uses_double_time_when_closer() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 174.0, 0.0)));
        s.apply(&ev(0, 1, 2, grid_load(1, 2, 87.5, 0.2)));
        s.apply(&ev(0, 1, 3, Action::Play { deck: 0 }));
        s.apply(&ev(0, 1, 4, Action::Play { deck: 1 }));
        s.apply(&ev(1_000_000, 1, 5, Action::Sync { deck: 1, on: true }));
        // 87.5 -> 87 (half of 174), not 174.
        assert!((s.decks[1].tempo - 87.0 / 87.5).abs() < 1e-9);
        assert!(beat_offset(&s, 1_000_000, 2.0).abs() < 1e-6);
    }

    #[test]
    fn synced_deck_starts_on_the_beat() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        s.apply(&ev(0, 1, 2, grid_load(1, 2, 120.0, 0.0)));
        s.apply(&ev(0, 1, 3, Action::Play { deck: 0 }));
        s.apply(&ev(0, 1, 4, Action::Sync { deck: 1, on: true }));
        // B is paused somewhere off the beat, then started at a random moment.
        s.apply(&ev(
            1_000_000,
            1,
            5,
            Action::Seek {
                deck: 1,
                pos: 30.13,
            },
        ));
        s.apply(&ev(7_777_000, 1, 6, Action::Play { deck: 1 }));
        assert!(beat_offset(&s, 9_000_000, 1.0).abs() < 1e-6);
    }

    #[test]
    fn sync_without_a_grid_does_nothing() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        s.apply(&ev(0, 1, 2, grid_load(1, 2, 0.0, 0.0)));
        s.apply(&ev(0, 1, 3, Action::Sync { deck: 1, on: true }));
        assert!(!s.decks[1].synced);
        assert_eq!(s.decks[1].tempo, 1.0);
    }

    /// Deck A playing at full volume, the crossfader all the way to it.
    fn a_playing() -> RoomState {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 0 }));
        s.apply(&ev(0, 1, 3, Action::Crossfader { v: 0.0 }));
        s
    }

    #[test]
    fn a_playing_deck_is_audible_until_something_mutes_it() {
        let t = 5_000_000;
        let s = a_playing();
        assert!(s.audible_in_master(0, t));
        assert!(s
            .load_refusal(0, t)
            .unwrap()
            .starts_with("Deck A is playing"));
        assert!(!s.audible_in_master(1, t), "no track");
        assert!(!s.audible_in_master(DECKS, t));
        let with = |a: Action| {
            let mut s = s;
            s.apply(&ev(1_000_000, 1, 10, a));
            s
        };
        // Paused, or never started.
        assert!(!with(Action::Pause { deck: 0 }).audible_in_master(0, t));
        // Channel fader: about 10% is -40 dB, and below that is silent.
        for (v, audible) in [(0.0, false), (0.09, false), (0.11, true), (1.0, true)] {
            let s = with(Action::Volume { deck: 0, v });
            assert_eq!(s.audible_in_master(0, t), audible, "fader at {v}");
        }
        // Filter: silent within 1% of either end (low-pass or high-pass).
        for (v, audible) in [
            (0.0, false),
            (0.008, false),
            (0.02, true),
            (0.5, true),
            (0.98, true),
            (0.992, false),
            (1.0, false),
        ] {
            let s = with(Action::Filter { deck: 0, v });
            assert_eq!(s.audible_in_master(0, t), audible, "filter at {v}");
        }
        // Trim and EQ turned all the way down mute it too.
        assert!(!with(Action::Trim { deck: 0, v: 0.0 }).audible_in_master(0, t));
        let mut killed = s;
        for band in 0..3 {
            killed.apply(&ev(
                1_000_000,
                1,
                10 + band as u64,
                Action::Eq {
                    deck: 0,
                    band,
                    v: 0.0,
                },
            ));
        }
        assert!(!killed.audible_in_master(0, t));
        assert!(with(Action::Eq {
            deck: 0,
            band: 0,
            v: 0.0
        })
        .audible_in_master(0, t));
        // Cuts add up: the fader at 30% (-21 dB) and trim down 21 dB.
        let mut quiet = with(Action::Volume { deck: 0, v: 0.3 });
        assert!(quiet.audible_in_master(0, t));
        quiet.apply(&ev(1_000_000, 1, 11, Action::Trim { deck: 0, v: 0.15 }));
        assert!(!quiet.audible_in_master(0, t));
    }

    #[test]
    fn the_crossfader_mutes_a_deck_only_at_the_far_end() {
        let t = 5_000_000;
        for curve in XfCurve::ALL {
            for side in XfSide::ALL {
                let mut s = a_playing();
                s.apply(&ev(1_000_000, 1, 10, Action::CrossfaderCurve { curve }));
                s.apply(&ev(1_000_000, 1, 11, Action::XfAssign { deck: 0, side }));
                let at = |x: f32| {
                    let mut s = s;
                    s.apply(&ev(2_000_000, 1, 12, Action::Crossfader { v: x }));
                    s.audible_in_master(0, t)
                };
                // The end away from the deck's side cuts it; THRU never does.
                let (near, far) = match side {
                    XfSide::A => (0.0, 1.0),
                    XfSide::B => (1.0, 0.0),
                    XfSide::Thru => (0.0, 1.0),
                };
                assert!(at(near), "{curve:?} {side:?} near end");
                assert!(at(0.5), "{curve:?} {side:?} middle");
                assert_eq!(at(far), side == XfSide::Thru, "{curve:?} {side:?} far end");
                // Short of the far end, it's still heard on every curve.
                let short = near + (far - near) * 0.95;
                assert!(at(short), "{curve:?} {side:?} short of the far end");
            }
        }
    }

    #[test]
    fn a_deck_sounds_while_it_plays_previews_or_is_scratched() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        assert!(!s.decks[0].sounding_at(1_000_000), "loaded, paused");
        // Holding CUE from a pause previews it.
        go(&mut s, 1_000_000, Action::CueDown { deck: 0 });
        assert!(s.audible_in_master(0, 1_500_000));
        go(&mut s, 2_000_000, Action::CueUp { deck: 0 });
        assert!(!s.audible_in_master(0, 2_500_000));
        // A hand on the platter of a paused deck: scratching.
        go(
            &mut s,
            3_000_000,
            Action::JogTouch {
                deck: 0,
                down: true,
                spin: 0.0,
            },
        );
        assert!(s.audible_in_master(0, 3_500_000));
        // Let go mid-spin: it sounds until it coasts to a stop.
        go(
            &mut s,
            4_000_000,
            Action::JogTouch {
                deck: 0,
                down: false,
                spin: 2.0,
            },
        );
        assert!(s.audible_in_master(0, 4_100_000));
        assert!(!s.audible_in_master(0, 9_000_000));
        // Played off the end of the track: silent, though still "playing".
        go(&mut s, 10_000_000, Action::Play { deck: 0 });
        assert!(s.audible_in_master(0, 10_000_000));
        assert!(s.decks[0].playing);
        assert!(!s.audible_in_master(0, 400_000_000));
        // A roll held near the end keeps going round after the track
        // underneath has run out.
        go(
            &mut s,
            400_000_000,
            Action::Seek {
                deck: 0,
                pos: 298.0,
            },
        );
        go(&mut s, 400_000_000, roll(0, 2.0, true));
        assert!(s.decks[0].roll.is_some());
        assert!(s.decks[0].slip_position_at(405_000_000) >= 300.0);
        assert!(s.audible_in_master(0, 405_000_000));
    }

    #[test]
    fn a_track_cant_be_loaded_over_a_deck_the_room_can_hear() {
        let mut s = a_playing();
        let before = s;
        s.apply(&ev(3_000_000, 2, 1, grid_load(0, 2, 124.0, 0.0)));
        assert_eq!(
            s, before,
            "dropped: nothing changes, not even who touched it"
        );
        assert_eq!(s.digest(), before.digest());
        // Paused, it can be.
        s.apply(&ev(4_000_000, 1, 3, Action::Pause { deck: 0 }));
        s.apply(&ev(5_000_000, 2, 2, grid_load(0, 2, 124.0, 0.0)));
        assert_eq!(s.decks[0].track, Some(tid(2)));
    }

    #[test]
    fn a_load_onto_a_silent_playing_deck_starts_paused_at_the_cue() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, grid_load(1, 2, 124.0, 0.0));
        go(&mut s, 0, Action::Play { deck: 0 });
        go(&mut s, 0, Action::Play { deck: 1 });
        go(&mut s, 0, Action::Sync { deck: 1, on: true });
        go(
            &mut s,
            1_000_000,
            Action::BeatLoop {
                deck: 1,
                beats: 4.0,
            },
        );
        go(
            &mut s,
            1_500_000,
            Action::Bend {
                deck: 1,
                bend: 0.04,
            },
        );
        go(&mut s, 1_800_000, roll(1, 1.0, true));
        assert!(s.decks[1].synced && s.decks[1].looping && s.decks[1].roll.is_some());
        // B is cut by the crossfader (all the way to A), so it can be loaded.
        go(&mut s, 2_000_000, Action::Crossfader { v: 0.0 });
        assert!(s.decks[1].sounding_at(3_000_000));
        assert!(!s.audible_in_master(1, 3_000_000));
        let load = Action::Load {
            deck: 1,
            track: tid(3),
            duration: 200.0,
            cue: 12.5,
            grid: BeatGrid::new(0.2, 126.0).map(Box::new),
            key: 4,
            hot_cues: None,
        };
        go(&mut s, 3_000_000, load);
        let b = s.decks[1];
        assert_eq!(b.track, Some(tid(3)));
        assert!(!b.playing, "starts paused");
        assert_eq!((b.position_at(9_000_000), b.cue_point), (12.5, 12.5));
        assert!(!b.looping && b.loop_span().is_none() && b.roll.is_none());
        assert!(!b.cue_preview && !b.scratching && b.spin.is_none());
        assert_eq!(b.bend, 0.0);
        // Still synced, at A's tempo.
        assert_eq!(s.master, Some(0));
        assert!(b.synced && s.decks[0].synced);
        assert!((b.tempo - 120.0 / 126.0).abs() < 1e-12);
        // A plays on untouched.
        assert!(s.decks[0].playing);
        assert!(close(at(&s, 0, 9_000_000), 9.0));
    }

    /// One booth loads onto a muted deck just as the other brings its fader
    /// up. Whichever order the events arrive in, both booths end up with
    /// the same room: the fader came first, so the load is dropped.
    #[test]
    fn a_load_racing_a_fader_comes_out_the_same_on_both_booths() {
        let mut base = Timeline::new(0);
        base.insert(ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        base.insert(ev(0, 1, 2, Action::Volume { deck: 0, v: 0.0 }));
        base.insert(ev(0, 1, 3, Action::Play { deck: 0 }));
        let fader_up = ev(2_000_000, 1, 4, Action::Volume { deck: 0, v: 0.8 });
        let load = ev(2_000_100, 2, 1, grid_load(0, 2, 124.0, 0.0));
        // Booth 2 loaded first by its own reckoning; booth 1's fader arrives later.
        let mut two = base.clone();
        two.insert(load.clone());
        assert_eq!(two.latest().decks[0].track, Some(tid(2)));
        two.insert(fader_up.clone());
        let mut one = base.clone();
        one.insert(fader_up);
        one.insert(load);
        let (a, b) = (one.latest(), two.latest());
        assert_eq!(a.digest(), b.digest());
        assert_eq!(a.decks[0].track, Some(tid(1)), "the load was dropped");
        assert!(a.decks[0].playing);
        // A load just before the fader came up gets in, on both.
        let early = ev(1_999_900, 2, 1, grid_load(0, 2, 124.0, 0.0));
        let mut three = base.clone();
        three.insert(ev(2_000_000, 1, 4, Action::Volume { deck: 0, v: 0.8 }));
        three.insert(early);
        let c = three.latest().decks[0];
        assert_eq!(c.track, Some(tid(2)));
        assert!(!c.playing);
    }

    #[test]
    fn a_deck_the_room_can_hear_cant_be_ejected() {
        let mut s = a_playing();
        let before = s;
        s.apply(&ev(3_000_000, 2, 1, Action::Eject { deck: 0 }));
        assert_eq!(s, before, "dropped: nothing changes");
        assert_eq!(
            s.eject_refusal(0, 3_000_000).as_deref(),
            Some("Deck A is playing: pause it or pull its fader down to eject it.")
        );
        // Nor is the sync master given up.
        s.apply(&ev(3_000_000, 2, 2, grid_load(1, 2, 124.0, 0.0)));
        s.apply(&ev(3_000_000, 2, 3, Action::Sync { deck: 1, on: true }));
        assert_eq!(s.master, Some(0));
        s.apply(&ev(3_100_000, 2, 4, Action::Eject { deck: 0 }));
        assert_eq!((s.master, s.decks[1].synced), (Some(0), true));
        // Paused, it can be, and it's the master no more.
        s.apply(&ev(4_000_000, 1, 3, Action::Pause { deck: 0 }));
        assert_eq!(s.eject_refusal(0, 5_000_000), None);
        s.apply(&ev(5_000_000, 2, 5, Action::Eject { deck: 0 }));
        assert_eq!(s.decks[0].track, None);
        assert_ne!(s.master, Some(0));
    }

    /// Everything about a track goes with it, on a silent deck that's doing
    /// everything at once; the mixer channel stays, and so does the tempo.
    #[test]
    fn an_ejected_deck_is_empty_and_keeps_its_channel() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        let mut keyed = grid_load(1, 2, 124.0, 0.0);
        if let Action::Load { key, cue, .. } = &mut keyed {
            (*key, *cue) = (4, 10.0);
        }
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, keyed);
        // Its channel, all of it off where it starts, and quiet.
        go(&mut s, 0, Action::Volume { deck: 1, v: 0.05 });
        go(&mut s, 0, Action::Trim { deck: 1, v: 0.6 });
        go(&mut s, 0, Action::Filter { deck: 1, v: 0.3 });
        for band in 0..3 {
            let v = 0.2 + band as f32 * 0.1;
            go(&mut s, 0, Action::Eq { deck: 1, band, v });
        }
        let side = XfSide::Thru;
        go(&mut s, 0, Action::XfAssign { deck: 1, side });
        go(
            &mut s,
            0,
            Action::FxOn {
                deck: 1,
                slot: 0,
                on: true,
            },
        );
        go(&mut s, 0, Action::KeyLock { deck: 1, on: false });
        // Everything else a deck can be doing.
        go(&mut s, 0, Action::Play { deck: 0 });
        go(&mut s, 0, Action::Play { deck: 1 });
        go(&mut s, 0, Action::HotCue { deck: 1, slot: 5 });
        go(&mut s, 0, Action::Sync { deck: 1, on: true });
        let four = Action::BeatLoop {
            deck: 1,
            beats: 4.0,
        };
        go(&mut s, 1_000_000, four);
        let up = Action::KeyShift {
            deck: 1,
            semitones: 3,
        };
        go(&mut s, 1_000_000, up);
        let bend = Action::Bend {
            deck: 1,
            bend: 0.04,
        };
        go(&mut s, 1_000_000, bend);
        go(&mut s, 1_200_000, roll(1, 1.0, true));
        let touch = Action::JogTouch {
            deck: 1,
            down: true,
            spin: 0.0,
        };
        go(&mut s, 1_300_000, touch);
        let b = s.decks[1];
        assert!(b.synced && b.looping && b.roll.is_some() && b.scratching);
        assert!(b.sounding_at(2_000_000) && !s.audible_in_master(1, 2_000_000));
        let (tempo, gen) = (b.tempo, b.gen);
        assert_ne!(tempo, 1.0, "synced to 120 BPM");

        go(&mut s, 2_000_000, Action::Eject { deck: 1 });
        let want = DeckState {
            anchor_time: 2_000_000,
            tempo,
            tempo_set: true,
            synced: true,
            key_lock: false,
            volume: 0.05,
            eq: b.eq,
            trim: 0.6,
            filter: 0.3,
            fx: b.fx,
            gen: s.decks[1].gen,
            last_touch: 1,
            ..DeckState::default()
        };
        assert_eq!(s.decks[1], want);
        assert!(s.decks[1].gen > gen, "the renderer drops it at once");
        assert_eq!(s.xf_assign[1], XfSide::Thru);
        assert_eq!(s.decks[1].position_at(9_000_000), 0.0);
        assert!(!s.decks[1].sounding_at(9_000_000));
        assert_ne!(s.master, Some(1));
        assert!(s.decks[0].playing);
        // Nothing left to press does anything: what was held is let go, and
        // the rest needs a track.
        let empty = s.decks[1];
        for a in [
            roll(1, 1.0, false),
            Action::JogTouch {
                deck: 1,
                down: false,
                spin: 4.0,
            },
            Action::CueUp { deck: 1 },
            Action::HotCueUp { deck: 1, slot: 5 },
            Action::Play { deck: 1 },
            Action::CueDown { deck: 1 },
            Action::HotCue { deck: 1, slot: 5 },
            Action::Seek { deck: 1, pos: 9.0 },
            Action::LoopIn {
                deck: 1,
                quantize: false,
            },
            Action::Reloop { deck: 1 },
            Action::Relock { deck: 1 },
            Action::SetGrid {
                deck: 1,
                track: tid(2),
                grid: BeatGrid::new(0.0, 90.0).map(Box::new),
            },
        ] {
            go(&mut s, 3_000_000, a.clone());
            assert_eq!(s.decks[1], empty, "{a:?}");
        }
        // Loading onto it again is as onto a new deck, still synced: it
        // takes the master's tempo (A's 120 BPM).
        go(&mut s, 4_000_000, grid_load(1, 3, 100.0, 0.0));
        assert_eq!(s.decks[1].track, Some(tid(3)));
        assert_eq!((s.decks[1].volume, s.decks[1].tempo), (0.05, 1.2));
        assert!(s.decks[1].synced);
        go(&mut s, 4_000_000, Action::Play { deck: 1 });
        assert!(s.decks[1].playing);
    }

    #[test]
    fn ejecting_an_empty_deck_does_nothing() {
        let mut s = a_playing();
        let before = s;
        for deck in [1, 3, 9] {
            s.apply(&ev(3_000_000, 2, deck as u64, Action::Eject { deck }));
        }
        assert_eq!(s, before, "not even who touched it");
        // Ejected twice (two DJs at once): once.
        s.apply(&ev(4_000_000, 1, 3, Action::Pause { deck: 0 }));
        s.apply(&ev(5_000_000, 1, 4, Action::Eject { deck: 0 }));
        let once = s;
        s.apply(&ev(5_000_100, 2, 10, Action::Eject { deck: 0 }));
        assert_eq!(s, once);
    }

    /// One booth ejects a muted deck just as the other brings its fader up:
    /// the same on both, whatever order the events arrive in.
    #[test]
    fn an_eject_racing_a_fader_or_a_load_comes_out_the_same_on_both_booths() {
        let mut base = Timeline::new(0);
        base.insert(ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        base.insert(ev(0, 1, 2, Action::Volume { deck: 0, v: 0.0 }));
        base.insert(ev(0, 1, 3, Action::Play { deck: 0 }));
        let fader = ev(2_000_000, 1, 4, Action::Volume { deck: 0, v: 0.8 });
        let load = ev(2_000_050, 1, 5, grid_load(0, 2, 124.0, 0.0));
        let eject = |t: i64| ev(t, 2, 1, Action::Eject { deck: 0 });
        // Just after the fader: dropped. Just before it: ejected.
        for (t, track) in [(2_000_100, Some(tid(1))), (1_999_900, None)] {
            let mut one = base.clone();
            one.insert(fader.clone());
            one.insert(eject(t));
            let mut two = base.clone();
            two.insert(eject(t));
            assert_eq!(two.latest().decks[0].track, None);
            two.insert(fader.clone());
            assert_eq!(one.latest().digest(), two.latest().digest());
            let d = one.latest().decks[0];
            assert_eq!((d.track, d.playing), (track, track.is_some()));
        }
        // Against a load: whichever was later stands.
        for (t, track) in [(2_000_100, None), (1_999_900, Some(tid(2)))] {
            let mut one = base.clone();
            one.insert(load.clone());
            one.insert(eject(t));
            let mut two = base.clone();
            two.insert(eject(t));
            two.insert(load.clone());
            assert_eq!(one.latest().digest(), two.latest().digest());
            assert_eq!(one.latest().decks[0].track, track);
        }
        // Sent in a snapshot (joining, or a resync).
        let mut tl = base.clone();
        tl.insert(eject(1_000_000));
        let json = serde_json::to_string(&tl).unwrap();
        let back: Timeline = serde_json::from_str(&json).unwrap();
        assert_eq!(back.latest(), tl.latest());
        tl.compact(5_000_000);
        assert_eq!(back.latest(), tl.latest());
        assert_eq!(tl.latest().decks[0].track, None);
    }

    #[test]
    fn key_shift_and_lock() {
        let mut s = RoomState::default();
        s.apply(&ev(
            0,
            1,
            1,
            Action::Load {
                deck: 0,
                track: tid(1),
                duration: 100.0,
                cue: 0.0,
                grid: BeatGrid::new(0.0, 120.0).map(Box::new),
                key: 9 + 12,
                hot_cues: None,
            },
        ));
        assert!(s.decks[0].key_lock, "key lock is on by default");
        s.apply(&ev(
            0,
            1,
            2,
            Action::Tempo {
                deck: 0,
                tempo: 1.06,
            },
        ));
        assert_eq!(
            s.decks[0].sounding_key(),
            Some(9 + 12),
            "tempo doesn't move the key"
        );
        s.apply(&ev(
            0,
            1,
            3,
            Action::KeyShift {
                deck: 0,
                semitones: -2,
            },
        ));
        assert_eq!(s.decks[0].sounding_key(), Some(7 + 12));
        s.apply(&ev(
            0,
            1,
            4,
            Action::KeyShift {
                deck: 0,
                semitones: 0,
            },
        ));
        s.apply(&ev(0, 1, 5, Action::KeyLock { deck: 0, on: false }));
        // +6% ≈ +1 semitone.
        assert_eq!(s.decks[0].sounding_key(), Some(10 + 12));
    }

    fn two_tempo_grid() -> BeatGrid {
        // 120 BPM for 40 beats (20 s), then 125 BPM.
        BeatGrid::from_markers(
            &[
                crate::grid::Marker {
                    pos: 0.0,
                    bpm: 120.0,
                },
                crate::grid::Marker {
                    pos: 20.0,
                    bpm: 125.0,
                },
            ],
            true,
        )
        .unwrap()
    }

    fn set_grid(deck: u8, n: u8, g: BeatGrid) -> Action {
        Action::SetGrid {
            deck,
            track: tid(n),
            grid: Some(Box::new(g)),
        }
    }

    #[test]
    fn set_grid_only_applies_to_the_track_it_was_made_for() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        s.apply(&ev(1, 2, 1, set_grid(0, 1, two_tempo_grid())));
        assert_eq!(s.decks[0].grid, Some(two_tempo_grid()));
        assert_eq!(s.decks[0].bpm_at(1), Some(120.0));
        // An edit that arrives after another track was loaded is dropped.
        s.apply(&ev(2, 1, 2, grid_load(0, 2, 128.0, 0.0)));
        s.apply(&ev(3, 2, 2, set_grid(0, 1, two_tempo_grid())));
        assert_eq!(s.decks[0].bpm_at(3), Some(128.0));
    }

    #[test]
    fn synced_deck_stays_locked_through_a_tempo_change() {
        let mut tl = Timeline::new(0);
        let mut seq = 0;
        let mut go = |tl: &mut Timeline, t: i64, a: Action| {
            seq += 1;
            tl.insert(ev(t, 1, seq, a));
        };
        go(&mut tl, 0, grid_load(0, 1, 128.0, 0.0));
        go(&mut tl, 0, grid_load(1, 2, 120.0, 0.0));
        go(&mut tl, 0, set_grid(1, 2, two_tempo_grid()));
        go(&mut tl, 0, Action::Play { deck: 0 });
        go(&mut tl, 0, Action::Play { deck: 1 });
        go(&mut tl, 1_000_000, Action::Sync { deck: 1, on: true });
        let s = tl.state_at(1_000_000);
        assert!((s.decks[1].tempo - 128.0 / 120.0).abs() < 1e-9);
        // B reaches its 125 BPM section (20 s into the track) at about 18.75 s.
        let horizon = 400_000;
        let early = tl.state_at(18_000_000).decks[1].next_tempo_change(18_000_000, horizon);
        assert_eq!(early, None, "not within the horizon yet");
        let t = 18_500_000;
        let tc = tl.state_at(t).decks[1]
            .next_tempo_change(t, horizon)
            .unwrap();
        let at = tl.state_at(tc).decks[1].position_at(tc);
        assert!((at - 20.0).abs() < 2e-6, "reaches the marker at {at}");
        go(&mut tl, tc + 1_000, Action::Relock { deck: 1 });
        let later = 60_000_000;
        let s = tl.state_at(later);
        assert!((s.decks[1].effective_bpm_at(later).unwrap() - 128.0).abs() < 1e-9);
        assert!((s.decks[1].tempo - 128.0 / 125.0).abs() < 1e-9);
        assert!(
            beat_offset(&s, later, 1.0).abs() < 1e-3,
            "beats drifted by {}",
            beat_offset(&s, later, 1.0)
        );
        assert_eq!(s.decks[1].last_touch, 1, "a relock isn't a touch");
    }

    #[test]
    fn jumping_into_another_tempo_section_relocks_at_once() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 128.0, 0.0)));
        s.apply(&ev(0, 1, 2, grid_load(1, 2, 120.0, 0.0)));
        s.apply(&ev(0, 1, 3, set_grid(1, 2, two_tempo_grid())));
        s.apply(&ev(0, 1, 4, Action::Sync { deck: 1, on: true }));
        s.apply(&ev(1_000_000, 1, 5, Action::Seek { deck: 1, pos: 50.0 }));
        assert!((s.decks[1].tempo - 128.0 / 125.0).abs() < 1e-9);
        s.apply(&ev(2_000_000, 1, 6, Action::Seek { deck: 1, pos: 5.0 }));
        assert!((s.decks[1].tempo - 128.0 / 120.0).abs() < 1e-9);
        // A gated hot cue held across the marker, then released: back in
        // the 120 BPM section, so back to its tempo.
        s.apply(&ev(2_000_000, 1, 7, Action::Seek { deck: 1, pos: 19.0 }));
        s.apply(&ev(2_000_000, 1, 8, Action::HotCue { deck: 1, slot: 0 }));
        s.apply(&ev(3_000_000, 1, 9, Action::HotCue { deck: 1, slot: 0 }));
        assert!(s.decks[1].cue_preview);
        s.apply(&ev(4_500_000, 1, 10, Action::Relock { deck: 1 }));
        assert!((s.decks[1].tempo - 128.0 / 125.0).abs() < 1e-9);
        s.apply(&ev(5_000_000, 1, 11, Action::HotCueUp { deck: 1, slot: 0 }));
        assert_eq!(s.decks[1].position_at(5_000_000), 19.0);
        assert!((s.decks[1].tempo - 128.0 / 120.0).abs() < 1e-9);
    }

    #[test]
    fn editing_the_master_grid_carries_a_synced_deck() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 124.0, 0.0)));
        s.apply(&ev(0, 1, 2, grid_load(1, 2, 120.0, 0.0)));
        s.apply(&ev(0, 1, 3, Action::Sync { deck: 1, on: true }));
        assert!((s.decks[1].effective_bpm_at(0).unwrap() - 124.0).abs() < 1e-9);
        // Deck A's grid was a little slow: fix it, and synced B follows.
        let fixed = s.decks[0].grid.unwrap().adjust(0, 0.1);
        s.apply(&ev(1_000_000, 1, 4, set_grid(0, 1, fixed)));
        assert!((s.decks[1].effective_bpm_at(1_000_000).unwrap() - 124.1).abs() < 1e-9);
    }

    #[test]
    fn grid_edits_survive_the_wire() {
        let e = ev(5, 1, 1, set_grid(0, 1, two_tempo_grid()));
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), e);
        // Small events stay small: grids are boxed.
        assert!(
            std::mem::size_of::<Event>() <= 112,
            "{}",
            std::mem::size_of::<Event>()
        );
    }

    fn at(s: &RoomState, deck: usize, t: i64) -> f64 {
        s.decks[deck].position_at(t)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn loop_in_and_out_go_round_and_reloop_exits_and_returns() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        // LOOP OUT with no LOOP IN does nothing.
        go(&mut s, 0, loop_out(false));
        assert!(!s.decks[0].looping);
        go(&mut s, 0, Action::Play { deck: 0 });
        go(&mut s, 10_000_000, loop_in(false));
        assert!(!s.decks[0].looping, "waits for LOOP OUT");
        go(&mut s, 12_000_000, loop_out(false));
        let d = s.decks[0];
        assert_eq!(d.active_loop(), Some((10.0, 12.0)));
        assert_eq!(d.gen, s.decks[0].gen);
        // Straight back to the in point, then round and round.
        assert!(close(at(&s, 0, 12_000_000), 10.0));
        assert!(close(at(&s, 0, 13_000_000), 11.0));
        assert!(close(at(&s, 0, 14_500_000), 10.5));
        assert!(close(at(&s, 0, 101_250_000), 11.25));
        // EXIT: carries on from where it is, through the out point.
        go(&mut s, 15_000_000, Action::Reloop { deck: 0 });
        assert!(!s.decks[0].looping);
        assert!(close(at(&s, 0, 17_000_000), 13.0));
        // RELOOP: back to the in point, looping again.
        go(&mut s, 20_000_000, Action::Reloop { deck: 0 });
        assert!(s.decks[0].looping);
        assert!(close(at(&s, 0, 21_000_000), 11.0));
        assert!(close(at(&s, 0, 22_500_000), 10.5));
        // LOOP IN while looping moves the start to the playhead.
        go(&mut s, 23_000_000, loop_in(false));
        assert_eq!(s.decks[0].active_loop(), Some((11.0, 12.0)));
        assert!(close(at(&s, 0, 24_500_000), 11.5));
        // LOOP OUT while looping moves the end to the playhead.
        go(&mut s, 25_750_000, loop_out(false));
        assert_eq!(s.decks[0].active_loop(), Some((11.0, 11.75)));
        assert!(close(at(&s, 0, 26_000_000), 11.25));
        // Loading another track (fader down, so the deck can be loaded while
        // it loops) forgets the loop.
        go(&mut s, 26_500_000, Action::Volume { deck: 0, v: 0.0 });
        go(&mut s, 27_000_000, grid_load(0, 2, 120.0, 0.0));
        assert_eq!(s.decks[0].loop_span(), None);
        assert!(!s.decks[0].looping);
        assert!(!s.decks[0].playing);
    }

    fn loop_in(quantize: bool) -> Action {
        Action::LoopIn { deck: 0, quantize }
    }

    fn loop_out(quantize: bool) -> Action {
        Action::LoopOut { deck: 0, quantize }
    }

    /// Deck A playing from 0:00 at t = 0, at 120 BPM with its first beat at
    /// `first_beat`: a beat every 0.5 s, a bar every 2 s.
    fn playing_on_grid(first_beat: f64) -> RoomState {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, first_beat)));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 0 }));
        s
    }

    fn span_is(s: &RoomState, a: f64, b: f64) -> bool {
        s.decks[0]
            .loop_span()
            .is_some_and(|(x, y)| close(x, a) && close(y, b))
    }

    #[test]
    fn quantized_loop_in_snaps_to_the_beat_and_out_to_a_bar() {
        // Beats at 0.25 s, 0.75 s, 1.25 s …
        let mut s = playing_on_grid(0.25);
        // IN at 10.1 s: the nearest beat is 10.25 s, just ahead.
        s.apply(&ev(10_100_000, 1, 10, loop_in(true)));
        assert_eq!(s.decks[0].loop_in, Some(10.25));
        assert!(!s.decks[0].looping, "waits for LOOP OUT");
        // OUT 4.3 beats later: exactly 1 bar. The playhead was past the
        // end, so it has gone round, still on the beat.
        s.apply(&ev(12_400_000, 1, 11, loop_out(true)));
        assert_eq!(s.decks[0].active_loop(), Some((10.25, 12.25)));
        assert_eq!(s.decks[0].loop_beats, Some(4.0));
        assert!(close(at(&s, 0, 12_400_000), 10.4));
        assert!(close(at(&s, 0, 14_300_000), 10.3));
        // While looping, IN moves the start to the nearest beat (2.1 beats
        // into the loop: the beat before), and the end stays.
        s.apply(&ev(13_350_000, 1, 12, loop_in(true)));
        assert_eq!(s.decks[0].active_loop(), Some((11.25, 12.25)));
        // OUT while looping, 1.4 beats in: a 1-beat loop.
        s.apply(&ev(13_950_000, 1, 13, loop_out(true)));
        assert_eq!(s.decks[0].active_loop(), Some((11.25, 11.75)));
        assert_eq!(s.decks[0].loop_beats, Some(1.0));
        assert!(close(at(&s, 0, 13_950_000), 11.45));
        // ×2 carries on in beats.
        s.apply(&ev(14_000_000, 1, 14, Action::LoopDouble { deck: 0 }));
        assert_eq!(s.decks[0].active_loop(), Some((11.25, 12.25)));
        assert_eq!(s.decks[0].loop_beats, Some(2.0));
        // IN while looping can land just ahead of the playhead, which then
        // walks into the loop.
        assert!(close(at(&s, 0, 14_150_000), 11.65));
        s.apply(&ev(14_150_000, 1, 15, loop_in(true)));
        assert_eq!(s.decks[0].active_loop(), Some((11.75, 12.25)));
        assert!(close(at(&s, 0, 14_250_000), 11.75));
        assert!(close(at(&s, 0, 14_850_000), 11.85));
    }

    #[test]
    fn quantized_loop_out_takes_the_nearest_musical_length() {
        assert_eq!(quantized_loop_beats(0.0), 0.25);
        assert_eq!(quantized_loop_beats(5.9), 4.0);
        assert_eq!(quantized_loop_beats(6.0), 8.0);
        assert_eq!(quantized_loop_beats(1e9), MAX_LOOP_BEATS);
        // OUT pressed `gap` seconds after IN (on a beat; a beat is 0.5 s).
        for (gap, beats) in [
            (0.05, 0.25),
            (0.12, 0.25),
            (0.2, 0.5),
            (0.3, 0.5),
            (0.45, 1.0),
            (0.8, 2.0),
            (1.1, 2.0),
            (1.6, 4.0),
            (1.9, 4.0),
            (2.3, 4.0),
            (2.9, 4.0),
            (3.1, 8.0),
            (7.5, 16.0),
        ] {
            let mut s = playing_on_grid(0.25);
            s.apply(&ev(10_250_000, 1, 10, loop_in(true)));
            let t = 10_250_000 + (gap * 1e6) as i64;
            s.apply(&ev(t, 1, 11, loop_out(true)));
            assert!(span_is(&s, 10.25, 10.25 + beats * 0.5), "{gap} s");
            assert_eq!(s.decks[0].loop_beats, Some(beats), "{gap} s");
        }
    }

    #[test]
    fn loops_are_exact_with_quantize_off_or_no_grid() {
        // Quantize off: exactly at the playhead, even on a grid.
        let mut s = playing_on_grid(0.25);
        s.apply(&ev(10_100_000, 1, 10, loop_in(false)));
        s.apply(&ev(12_400_000, 1, 11, loop_out(false)));
        assert!(span_is(&s, 10.1, 12.4));
        assert_eq!(s.decks[0].loop_beats, None);
        // No grid: quantize has nothing to snap to.
        let mut s = RoomState::default();
        s.apply(&ev(
            0,
            1,
            1,
            Action::Load {
                deck: 0,
                track: tid(1),
                duration: 300.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        ));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 0 }));
        s.apply(&ev(10_100_000, 1, 3, loop_in(true)));
        s.apply(&ev(12_400_000, 1, 4, loop_out(true)));
        assert!(span_is(&s, 10.1, 12.4));
        assert_eq!(s.decks[0].loop_beats, None);
        // Old peers' events (no flag) are exact.
        let old: Action = serde_json::from_str(r#"{"a":"LoopIn","deck":0}"#).unwrap();
        assert_eq!(old, loop_in(false));
    }

    #[test]
    fn quantized_loops_stay_inside_the_track() {
        // Paused at 0:00, first beat at 0.4 s: the nearest beat (-0.1 s) is
        // before the track starts, so IN takes the next one.
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.4)));
        s.apply(&ev(0, 1, 2, loop_in(true)));
        assert!(close(s.decks[0].loop_in.unwrap(), 0.4));
        // A bar that would run past the end of the track (300 s) stops there.
        s.apply(&ev(
            0,
            1,
            3,
            Action::Seek {
                deck: 0,
                pos: 298.4,
            },
        ));
        s.apply(&ev(0, 1, 4, Action::Play { deck: 0 }));
        s.apply(&ev(0, 1, 5, loop_in(true)));
        s.apply(&ev(1_500_000, 1, 6, loop_out(true)));
        assert!(span_is(&s, 298.4, 300.0));
        assert_eq!(s.decks[0].loop_beats, None);
    }

    #[test]
    fn beat_loops_toggle_resize_halve_and_double() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        // 120 BPM, beats every 0.5 s from 0.
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, Action::Play { deck: 0 });
        go(
            &mut s,
            5_300_000,
            Action::BeatLoop {
                deck: 0,
                beats: 4.0,
            },
        );
        let d = s.decks[0];
        assert_eq!(d.active_loop(), Some((5.0, 7.0)), "from the beat before");
        assert_eq!(d.loop_beats, Some(4.0));
        assert!(close(at(&s, 0, 6_900_000), 6.9));
        assert!(close(at(&s, 0, 8_000_000), 6.0));
        // Another size resizes from the in point (and wraps if past it).
        go(
            &mut s,
            8_000_000,
            Action::BeatLoop {
                deck: 0,
                beats: 1.0,
            },
        );
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 5.5)));
        assert!(close(at(&s, 0, 8_000_000), 5.0));
        // Double and halve keep the in point.
        go(&mut s, 8_100_000, Action::LoopDouble { deck: 0 });
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 6.0)));
        assert_eq!(s.decks[0].loop_beats, Some(2.0));
        go(&mut s, 8_700_000, Action::LoopHalve { deck: 0 });
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 5.5)));
        assert_eq!(s.decks[0].loop_beats, Some(1.0));
        assert!(close(at(&s, 0, 8_700_000), 5.2), "{}", at(&s, 0, 8_700_000));
        // The same size again leaves the loop; playback carries on.
        go(
            &mut s,
            9_000_000,
            Action::BeatLoop {
                deck: 0,
                beats: 1.0,
            },
        );
        assert!(!s.decks[0].looping);
        assert!(close(at(&s, 0, 10_000_000), 6.5));
        // A quarter beat: the slice of the beat the playhead is in.
        go(
            &mut s,
            10_000_000,
            Action::BeatLoop {
                deck: 0,
                beats: 0.25,
            },
        );
        assert_eq!(s.decks[0].active_loop(), Some((6.5, 6.625)));
        // Halving stops at the shortest loop.
        for i in 0..8 {
            go(&mut s, 10_100_000 + i, Action::LoopHalve { deck: 0 });
        }
        let (a, b) = s.decks[0].active_loop().unwrap();
        assert!(b - a >= MIN_LOOP && b - a < 2.0 * MIN_LOOP, "{}", b - a);
    }

    #[test]
    fn beat_loops_without_a_grid_and_at_the_ends() {
        let mut s = RoomState::default();
        s.apply(&ev(
            0,
            1,
            1,
            Action::Load {
                deck: 0,
                track: tid(1),
                duration: 10.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        ));
        s.apply(&ev(0, 1, 2, Action::Seek { deck: 0, pos: 3.3 }));
        s.apply(&ev(
            0,
            1,
            3,
            Action::BeatLoop {
                deck: 0,
                beats: 2.0,
            },
        ));
        // No grid: from the playhead, at 120 BPM.
        assert_eq!(s.decks[0].active_loop(), Some((3.3, 4.3)));
        // Near the end, the loop stops at the end of the track.
        s.apply(&ev(1, 1, 4, Action::Reloop { deck: 0 }));
        s.apply(&ev(1, 1, 5, Action::Seek { deck: 0, pos: 9.5 }));
        s.apply(&ev(
            1,
            1,
            6,
            Action::BeatLoop {
                deck: 0,
                beats: 4.0,
            },
        ));
        assert_eq!(s.decks[0].active_loop(), Some((9.5, 10.0)));
        assert_eq!(s.decks[0].loop_beats, None);
    }

    #[test]
    fn jumping_out_of_a_loop_leaves_it() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, Action::Seek { deck: 0, pos: 30.0 });
        go(&mut s, 0, Action::HotCue { deck: 0, slot: 0 });
        go(&mut s, 0, Action::Seek { deck: 0, pos: 10.0 });
        go(&mut s, 0, Action::Play { deck: 0 });
        go(
            &mut s,
            0,
            Action::BeatLoop {
                deck: 0,
                beats: 8.0,
            },
        );
        assert_eq!(s.decks[0].active_loop(), Some((10.0, 14.0)));
        // A seek inside the loop keeps looping...
        go(&mut s, 1_000_000, Action::Seek { deck: 0, pos: 13.0 });
        assert!(s.decks[0].looping);
        assert!(close(at(&s, 0, 2_500_000), 10.5));
        // ...a hot cue outside it leaves the loop (RELOOP can go back).
        go(&mut s, 3_000_000, Action::HotCue { deck: 0, slot: 0 });
        assert!(!s.decks[0].looping);
        assert!(close(at(&s, 0, 8_000_000), 35.0));
        go(&mut s, 8_000_000, Action::Reloop { deck: 0 });
        assert!(close(at(&s, 0, 9_000_000), 11.0));
        // Scratching forwards past the out point goes round the loop.
        go(
            &mut s,
            9_000_000,
            Action::JogTouch {
                deck: 0,
                down: true,
                spin: 0.0,
            },
        );
        go(
            &mut s,
            9_100_000,
            Action::Nudge {
                deck: 0,
                delta: 3.5,
            },
        );
        assert!(s.decks[0].looping);
        assert!(close(at(&s, 0, 9_100_000), 10.5));
    }

    #[test]
    fn a_looping_deck_stays_in_sync() {
        let mut tl = Timeline::new(0);
        let mut seq = 0;
        let mut go = |tl: &mut Timeline, t: i64, a: Action| {
            seq += 1;
            tl.insert(ev(t, 1, seq, a));
        };
        go(&mut tl, 0, grid_load(0, 1, 128.0, 0.1));
        go(&mut tl, 0, grid_load(1, 2, 124.0, 0.37));
        go(&mut tl, 0, Action::Play { deck: 0 });
        go(&mut tl, 0, Action::Play { deck: 1 });
        go(&mut tl, 1_000_000, Action::Sync { deck: 1, on: true });
        // A 1-beat loop on the synced deck, then a ¼ beat, then out again.
        go(
            &mut tl,
            2_345_000,
            Action::BeatLoop {
                deck: 1,
                beats: 1.0,
            },
        );
        for t in [2_400_000, 5_000_000, 9_876_000] {
            assert!(beat_offset(&tl.state_at(t), t, 1.0).abs() < 1e-6, "at {t}");
        }
        // A ¼-beat loop stutters the first quarter of that beat...
        go(
            &mut tl,
            10_000_000,
            Action::BeatLoop {
                deck: 1,
                beats: 0.25,
            },
        );
        let t = 12_345_678;
        let b = tl.state_at(t).decks[1];
        assert!(b.beat_phase(1.0, t) < 0.25 + 1e-9);
        // ...and leaving it puts the synced deck back on the beat.
        go(&mut tl, 13_000_000, Action::Reloop { deck: 1 });
        let t = 20_000_000;
        assert!(beat_offset(&tl.state_at(t), t, 1.0).abs() < 1e-6);
    }

    #[test]
    fn loops_and_tempo_changes() {
        // 120 BPM up to 20 s, then 125.
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 2, 120.0, 0.0)));
        s.apply(&ev(0, 1, 2, set_grid(0, 2, two_tempo_grid())));
        s.apply(&ev(0, 1, 3, Action::Seek { deck: 0, pos: 16.0 }));
        s.apply(&ev(0, 1, 4, Action::Play { deck: 0 }));
        s.apply(&ev(
            0,
            1,
            5,
            Action::BeatLoop {
                deck: 0,
                beats: 4.0,
            },
        ));
        // A loop before the marker never reaches it.
        assert_eq!(s.decks[0].next_tempo_change(0, 60_000_000), None);
        // A loop across the marker reaches it, and changes back at the wrap.
        s.apply(&ev(0, 1, 6, Action::LoopDouble { deck: 0 }));
        assert_eq!(s.decks[0].active_loop(), Some((16.0, 20.0)));
        s.apply(&ev(0, 1, 7, Action::Reloop { deck: 0 }));
        s.apply(&ev(0, 1, 8, Action::Seek { deck: 0, pos: 18.0 }));
        s.apply(&ev(0, 1, 9, loop_in(false)));
        s.apply(&ev(4_000_000, 1, 10, loop_out(false)));
        assert_eq!(s.decks[0].active_loop(), Some((18.0, 22.0)));
        let t = 4_000_000;
        assert_eq!(
            s.decks[0].next_tempo_change(t, 60_000_000),
            Some(t + 2_000_000)
        );
        let t = 7_000_000; // at 21 s, in the 125 BPM section
        assert_eq!(
            s.decks[0].next_tempo_change(t, 60_000_000),
            Some(t + 1_000_000)
        );
    }

    #[test]
    fn loops_converge_regardless_of_arrival_order() {
        let mut events = vec![
            ev(0, 1, 1, grid_load(0, 1, 126.0, 0.2)),
            ev(0, 2, 1, grid_load(1, 2, 124.0, 0.1)),
            ev(100_000, 1, 2, Action::Play { deck: 0 }),
            ev(150_000, 2, 2, Action::Play { deck: 1 }),
            ev(
                900_000,
                1,
                3,
                Action::BeatLoop {
                    deck: 0,
                    beats: 2.0,
                },
            ),
            ev(
                1_500_000,
                2,
                3,
                Action::LoopIn {
                    deck: 1,
                    quantize: true,
                },
            ),
            ev(
                2_700_000,
                2,
                4,
                Action::LoopOut {
                    deck: 1,
                    quantize: true,
                },
            ),
            ev(3_100_000, 1, 4, Action::LoopHalve { deck: 0 }),
            ev(4_000_000, 2, 5, Action::Sync { deck: 1, on: true }),
            ev(5_200_000, 1, 5, Action::Reloop { deck: 0 }),
            ev(6_000_000, 2, 6, Action::LoopDouble { deck: 1 }),
        ];
        let mut a = Timeline::new(0);
        for e in &events {
            a.insert(e.clone());
        }
        fastrand::Rng::with_seed(9).shuffle(&mut events);
        let mut b = Timeline::new(0);
        for e in &events {
            b.insert(e.clone());
        }
        for t in [0, 1_000_000, 3_000_000, 5_500_000, 9_000_000] {
            assert_eq!(
                a.state_at(t).digest(),
                b.state_at(t).digest(),
                "diverged at {t}"
            );
        }
        let json = serde_json::to_string(&events[0]).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), events[0]);
    }

    #[test]
    fn four_deck_sync_converges_regardless_of_arrival_order() {
        // Two DJs on four decks: syncs, a master that stops and a new track
        // on the master, arriving in any order.
        let mut events = vec![
            ev(0, 1, 1, grid_load(0, 1, 126.0, 0.2)),
            ev(0, 2, 1, grid_load(1, 2, 124.0, 0.1)),
            ev(0, 1, 2, grid_load(2, 3, 128.0, 0.3)),
            ev(0, 2, 2, grid_load(3, 4, 87.0, 0.0)),
            ev(100_000, 1, 3, Action::Play { deck: 0 }),
            ev(150_000, 2, 3, Action::Play { deck: 3 }),
            ev(400_000, 2, 4, Action::Sync { deck: 1, on: true }),
            ev(500_000, 1, 4, Action::Sync { deck: 2, on: true }),
            ev(700_000, 2, 5, Action::Play { deck: 1 }),
            ev(900_000, 1, 5, Action::Play { deck: 2 }),
            ev(
                1_100_000,
                2,
                6,
                Action::Tempo {
                    deck: 3,
                    tempo: 1.02,
                },
            ),
            ev(
                1_300_000,
                1,
                6,
                Action::Tempo {
                    deck: 1,
                    tempo: 0.98,
                },
            ),
            ev(2_000_000, 1, 7, Action::Pause { deck: 0 }),
            ev(1_600_000, 2, 10, Action::Master { deck: 1 }),
            ev(1_600_000, 1, 12, Action::Master { deck: 3 }),
            ev(1_900_000, 1, 13, Action::Master { deck: 0 }),
            ev(2_400_000, 2, 7, Action::Sync { deck: 3, on: true }),
            ev(2_500_000, 1, 8, grid_load(0, 5, 140.0, 0.0)),
            ev(2_800_000, 1, 10, Action::Sync { deck: 0, on: true }),
            ev(2_900_000, 2, 11, Action::Master { deck: 0 }),
            ev(3_100_000, 1, 11, Action::Master { deck: 2 }),
            ev(
                3_000_000,
                2,
                8,
                Action::XfAssign {
                    deck: 3,
                    side: XfSide::Thru,
                },
            ),
            ev(3_500_000, 1, 9, Action::Sync { deck: 2, on: false }),
        ];
        let mut a = Timeline::new(0);
        for e in &events {
            a.insert(e.clone());
        }
        let end = a.latest();
        assert!(end.master.is_some() && end.decks[3].synced);
        // Sent whole (a resync), the master, sync and assign switches come
        // out the same, whatever the floats' last bits do on the way.
        let wire: Timeline = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        for t in [600_000, 2_200_000, 2_700_000, 9_000_000] {
            let (x, y) = (a.state_at(t), wire.state_at(t));
            assert_eq!((x.master, x.xf_assign), (y.master, y.xf_assign), "at {t}");
            for d in 0..DECKS {
                let flags = |s: &RoomState| (s.decks[d].synced, s.decks[d].playing);
                assert_eq!(flags(&x), flags(&y), "deck {d} at {t}");
            }
        }
        for seed in 0..8 {
            fastrand::Rng::with_seed(seed).shuffle(&mut events);
            let mut b = Timeline::new(0);
            for e in &events {
                b.insert(e.clone());
            }
            for t in [0, 600_000, 1_200_000, 2_200_000, 2_700_000, 9_000_000] {
                let (x, y) = (a.state_at(t), b.state_at(t));
                assert_eq!(x.master, y.master, "master at {t}");
                assert_eq!(x.digest(), y.digest(), "diverged at {t}");
            }
        }
    }

    /// A random move by one of the DJs, from what they'd do with sync.
    fn sync_move(rng: &mut fastrand::Rng, loaded: &mut u8) -> Action {
        let deck = rng.u8(0..DECKS as u8);
        let slot = rng.u8(0..2);
        match rng.u32(0..35) {
            0..=4 => Action::Sync { deck, on: true },
            5..=7 => Action::Sync { deck, on: false },
            8..=11 => Action::Master { deck },
            12..=16 => Action::Play { deck },
            17..=18 => Action::Pause { deck },
            19 => Action::CueDown { deck },
            20 => Action::CueUp { deck },
            21 => Action::HotCue { deck, slot },
            22 => Action::HotCueUp { deck, slot },
            23..=24 => Action::Tempo {
                deck,
                tempo: 0.92 + 0.16 * rng.f64(),
            },
            25 => Action::Seek {
                deck,
                // Often close enough to the end to run out.
                pos: if rng.bool() { 298.0 } else { 280.0 * rng.f64() },
            },
            26 => Action::Eject { deck },
            27..=28 => {
                *loaded += 1;
                let bpm = [0.0, 87.0, 120.0, 128.0, 174.0][rng.usize(0..5)];
                grid_load(deck, *loaded, bpm, rng.f64())
            }
            29 => set_grid(deck, deck + 1, two_tempo_grid()),
            30 => Action::SetGrid {
                deck,
                track: tid(deck + 1),
                grid: None,
            },
            31 => Action::Relock { deck },
            32 => roll(deck, 1.0, rng.bool()),
            33 => Action::SetHotCue {
                deck,
                // Often the track that's on it (see the loads above).
                track: tid(*loaded),
                slot,
                pos: 300.0 * rng.f64(),
            },
            _ => Action::Volume {
                deck,
                v: rng.u8(0..2) as f32,
            },
        }
    }

    /// Whatever two DJs do, in whatever order it arrives, every booth has
    /// the same master and the same decks synced, and the rules hold all the
    /// way: the synced decks and the master they follow play one BPM (or
    /// half or double), nothing but a DJ's SYNC off turns SYNC off, and a
    /// deck whose SYNC was turned off is at its own BPM.
    #[test]
    fn sync_converges_and_keeps_its_rules_whatever_the_djs_do() {
        for seed in 0..60 {
            let mut rng = fastrand::Rng::with_seed(seed);
            let mut events = Vec::new();
            for d in 0..DECKS as u8 {
                events.push(ev(0, 1, d as u64 + 1, grid_load(d, d + 1, 126.0, 0.1)));
            }
            let (mut t, mut seq, mut loaded) = (0, [DECKS as u64, 0], 9);
            for _ in 0..120 {
                // Often at the same moment as the last.
                t += [0, 300_000, 1_700_000, 4_000_000][rng.usize(0..4)];
                let dj = rng.usize(0..2);
                seq[dj] += 1;
                let a = sync_move(&mut rng, &mut loaded);
                events.push(ev(t, dj as u64 + 1, seq[dj], a));
            }
            let mut in_order = events.clone();
            in_order.sort_by_key(Event::key);

            // One at a time, the rules hold.
            let mut s = RoomState::default();
            for e in &in_order {
                let before = s;
                s.apply(e);
                let what = || format!("seed {seed}, {e:?}\n{:?}", (s.master, synced(&s)));
                for d in 0..DECKS {
                    let off = e.action
                        == Action::Sync {
                            deck: d as u8,
                            on: false,
                        };
                    assert!(
                        off || !before.decks[d].synced || s.decks[d].synced,
                        "{}",
                        what()
                    );
                }
                // The decks locked together: the synced ones with a beat, and
                // the master they follow.
                let on: Vec<usize> = (0..DECKS)
                    .filter(|&d| has_beat(&s.decks[d]) && s.in_sync_group(d))
                    .collect();
                match s.master_deck() {
                    Some(m) => {
                        assert!(on.is_empty() || on.contains(&m), "{}", what());
                        // Not while something else plays, unless a DJ picked it.
                        let live = |d: usize| has_beat(&s.decks[d]) && s.decks[d].live_at(e.time);
                        let other = (0..DECKS).any(|d| d != m && live(d));
                        assert!(live(m) || !other || s.master_picked, "{}", what());
                    }
                    None => {
                        let live =
                            (0..DECKS).any(|d| has_beat(&s.decks[d]) && s.decks[d].live_at(e.time));
                        assert!(on.is_empty() && !live, "{}", what());
                        assert!(s.master.is_none(), "{}", what());
                    }
                }
                let bpm = |d: usize| s.decks[d].effective_bpm_at(e.time).unwrap();
                for &d in &on {
                    // A tempo held at the room's limit can't follow, and a
                    // deck that crossed a tempo change waits for its Relock.
                    let free = |d: usize| {
                        (TEMPO_MIN + 0.001..TEMPO_MAX - 0.001).contains(&s.decks[d].tempo)
                            && s.decks[d].grid.is_some_and(|g| g.markers().len() == 1)
                    };
                    let k = bpm(d) / bpm(on[0]);
                    let near = [0.25, 0.5, 1.0, 2.0, 4.0]
                        .iter()
                        .any(|r| (k / r - 1.0).abs() < 1e-9);
                    if on.iter().all(|&d| free(d)) {
                        assert!(near, "{k} {}", what());
                    }
                }
                if let Action::Sync { deck, on: false } = e.action {
                    let d = deck as usize;
                    assert!(!s.decks[d].synced);
                    if before.decks[d].synced {
                        assert_eq!(s.decks[d].tempo, 1.0, "{}", what());
                        assert_eq!(
                            s.decks[d].position_at(e.time),
                            before.decks[d].position_at(e.time)
                        );
                    } else {
                        assert_eq!(s.decks[d].tempo, before.decks[d].tempo);
                    }
                }
                // Only the master's own deck is never moved by MASTER (a
                // handover due before it may have relocked it).
                if let Action::Master { deck } = e.action {
                    let d = deck as usize;
                    let mut settled = before;
                    settled.settle_master(e.time);
                    assert_eq!(s.decks[d].tempo, settled.decks[d].tempo, "{}", what());
                    assert_eq!(s.decks[d].gen, settled.decks[d].gen, "{}", what());
                }
            }

            // Shuffled, with some arriving twice, and folded into the base as
            // a booth does it as it goes.
            let mut a = Timeline::new(0);
            for e in &in_order {
                a.insert(e.clone());
            }
            let mut late = events.clone();
            rng.shuffle(&mut late);
            let mut b = Timeline::new(0);
            for e in &late {
                b.insert(e.clone());
                if rng.bool() {
                    b.insert(e.clone());
                }
            }
            let mut c = Timeline::new(0);
            for (i, e) in in_order.iter().enumerate() {
                c.insert(e.clone());
                if i % 7 == 0 {
                    c.compact(e.time - 2_000_000);
                }
            }
            // Merged in one go (a DJ getting back in), and sent whole (a
            // resync) with the rest of the moves after it.
            let mut d = Timeline::new(0);
            let (kept, cut_off): (Vec<_>, Vec<_>) =
                in_order.iter().cloned().partition(|e| e.origin == 1);
            for e in kept {
                d.insert(e);
            }
            d.merge(cut_off);
            // Each move on the wire as it happens, as a joiner gets them.
            let mut g = Timeline::new(0);
            for e in &late {
                g.insert(serde_json::from_str(&serde_json::to_string(e).unwrap()).unwrap());
            }
            let (first, rest) = in_order.split_at(60);
            let mut sent = Timeline::new(0);
            for e in first {
                sent.insert(e.clone());
            }
            sent.compact(first[40].time);
            let mut f: Timeline =
                serde_json::from_str(&serde_json::to_string(&sent).unwrap()).unwrap();
            for e in rest {
                f.insert(e.clone());
            }
            for at in [t / 3, t / 2, t, t + 60_000_000] {
                let want = a.state_at(at);
                assert_eq!(
                    want.digest(),
                    b.state_at(at).digest(),
                    "seed {seed} at {at}"
                );
                assert_eq!(
                    want.digest(),
                    d.state_at(at).digest(),
                    "seed {seed} at {at}"
                );
                // (Floats' last bits can change on the wire.)
                let flags = |s: &RoomState| (s.master, s.master_picked, synced(s));
                assert_eq!(flags(&want), flags(&g.state_at(at)), "seed {seed} at {at}");
                if at >= t / 2 {
                    assert_eq!(flags(&want), flags(&f.state_at(at)), "seed {seed} at {at}");
                }
                if at >= t {
                    assert_eq!(
                        want.digest(),
                        c.state_at(at).digest(),
                        "seed {seed} at {at}"
                    );
                }
            }
        }
    }

    #[test]
    fn hot_cue_sets_then_jumps() {
        let mut s = RoomState::default();
        s.apply(&ev(
            0,
            1,
            1,
            Action::Load {
                deck: 1,
                track: tid(9),
                duration: 100.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        ));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 1 }));
        s.apply(&ev(10_000_000, 1, 3, Action::HotCue { deck: 1, slot: 2 }));
        assert_eq!(s.decks[1].hot_cues[2], Some(10.0));
        s.apply(&ev(20_000_000, 1, 4, Action::HotCue { deck: 1, slot: 2 }));
        assert!((s.decks[1].position_at(21_000_000) - 11.0).abs() < 1e-9);
        // Playing: releasing the pad changes nothing.
        s.apply(&ev(21_000_000, 1, 5, Action::HotCueUp { deck: 1, slot: 2 }));
        assert!(s.decks[1].playing && !s.decks[1].cue_preview);
        assert!((s.decks[1].position_at(22_000_000) - 12.0).abs() < 1e-9);
    }

    #[test]
    fn set_hot_cue_places_a_cue_without_jumping() {
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, grid_load(0, 1, 120.0, 0.0)));
        s.apply(&ev(0, 1, 2, Action::Play { deck: 0 }));
        s.apply(&ev(1_000_000, 1, 3, Action::HotCue { deck: 0, slot: 2 }));
        assert_eq!(s.decks[0].hot_cues[2], Some(1.0));
        let set = |slot, pos| Action::SetHotCue {
            deck: 0,
            track: tid(1),
            slot,
            pos,
        };
        // An empty slot and a set one, both by another DJ: no jump.
        s.apply(&ev(2_000_000, 2, 1, set(0, 64.0)));
        s.apply(&ev(2_000_000, 2, 2, set(2, 32.5)));
        let d = s.decks[0];
        assert_eq!(d.hot_cues[0], Some(64.0));
        assert_eq!(d.hot_cues[2], Some(32.5));
        assert!(d.playing && (d.position_at(3_000_000) - 3.0).abs() < 1e-9);
        assert_eq!(d.last_touch, 2);
        // Clamped to the track; slots past the eighth and NaN do nothing.
        s.apply(&ev(2_100_000, 2, 3, set(1, 900.0)));
        s.apply(&ev(2_100_000, 2, 4, set(9, 5.0)));
        s.apply(&ev(2_100_000, 2, 5, set(3, f64::NAN)));
        assert_eq!(s.decks[0].hot_cues[1], Some(300.0));
        assert_eq!(s.decks[0].hot_cues[3], None);
        // Meant for a track that has gone: ignored.
        s.apply(&ev(2_200_000, 1, 4, Action::Pause { deck: 0 }));
        s.apply(&ev(2_300_000, 1, 5, grid_load(0, 2, 128.0, 0.0)));
        s.apply(&ev(2_400_000, 2, 6, set(0, 10.0)));
        assert_eq!(s.decks[0].hot_cues, [None; HOT_CUES]);
        // A held roll carries on: setting a hot cue isn't a jump.
        s.apply(&ev(3_000_000, 1, 6, Action::Play { deck: 0 }));
        s.apply(&ev(3_100_000, 1, 7, roll(0, 1.0, true)));
        let before = s.decks[0].roll;
        s.apply(&ev(
            3_200_000,
            2,
            7,
            Action::SetHotCue {
                deck: 0,
                track: tid(2),
                slot: 4,
                pos: 20.0,
            },
        ));
        assert!(before.is_some() && s.decks[0].roll == before);
        assert_eq!(s.decks[0].hot_cues[4], Some(20.0));
    }

    #[test]
    fn a_load_brings_its_hot_cues_and_old_loads_still_read() {
        let mut cues = [None; HOT_CUES];
        cues[1] = Some(12.5);
        cues[5] = Some(900.0);
        cues[6] = Some(f64::NAN);
        let load = Action::Load {
            deck: 1,
            track: tid(3),
            duration: 300.0,
            cue: 0.0,
            grid: None,
            key: -1,
            hot_cues: Some(Box::new(cues)),
        };
        let mut s = RoomState::default();
        s.apply(&ev(0, 1, 1, load));
        let d = s.decks[1];
        assert_eq!(d.hot_cues[1], Some(12.5));
        assert_eq!(d.hot_cues[5], Some(300.0), "clamped to the track");
        assert_eq!(d.hot_cues[6], None);
        // Recorded before hot cues travelled with a load: none.
        let old = r#"{"a":"Load","deck":0,"track":"0101010101010101010101010101010101010101010101010101010101010101","duration":200.0,"cue":0.0,"grid":null,"key":-1}"#;
        let a: Action = serde_json::from_str(old).unwrap();
        assert!(matches!(a, Action::Load { hot_cues: None, .. }));
        // And a load without any leaves the field out.
        let json = serde_json::to_string(&a).unwrap();
        assert!(!json.contains("hot_cues"), "{json}");
        s.apply(&ev(1, 1, 2, a));
        assert_eq!(s.decks[0].hot_cues, [None; HOT_CUES]);
    }

    #[test]
    fn hot_cue_from_pause_is_gated() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(
            &mut s,
            0,
            Action::Load {
                deck: 0,
                track: tid(3),
                duration: 100.0,
                cue: 0.0,
                grid: None,
                key: -1,
                hot_cues: None,
            },
        );
        go(&mut s, 0, Action::Seek { deck: 0, pos: 30.0 });
        go(&mut s, 0, Action::HotCue { deck: 0, slot: 1 });
        go(&mut s, 0, Action::Seek { deck: 0, pos: 50.0 });
        // Paused: hold plays from the hot cue...
        go(&mut s, 1_000_000, Action::HotCue { deck: 0, slot: 1 });
        let d = s.decks[0];
        assert!(d.playing && d.cue_preview && d.preview_slot == Some(1));
        assert!((d.position_at(3_000_000) - 32.0).abs() < 1e-9);
        // ...releasing another control doesn't end it...
        go(&mut s, 2_000_000, Action::CueUp { deck: 0 });
        go(&mut s, 2_000_000, Action::HotCueUp { deck: 0, slot: 0 });
        assert!(s.decks[0].playing);
        // ...and release snaps back to the hot cue, paused.
        go(&mut s, 3_000_000, Action::HotCueUp { deck: 0, slot: 1 });
        let d = s.decks[0];
        assert!(!d.playing && !d.cue_preview && d.preview_slot.is_none());
        assert_eq!(d.position_at(9_000_000), 30.0);
        assert_eq!(d.cue_point, 0.0);
        // PLAY while holding: keeps playing after the release.
        go(&mut s, 4_000_000, Action::HotCue { deck: 0, slot: 1 });
        go(&mut s, 5_000_000, Action::Play { deck: 0 });
        go(&mut s, 6_000_000, Action::HotCueUp { deck: 0, slot: 1 });
        let d = s.decks[0];
        assert!(d.playing && !d.cue_preview);
        assert!((d.position_at(7_000_000) - 33.0).abs() < 1e-9);
    }

    fn roll(deck: u8, beats: f64, on: bool) -> Action {
        Action::Roll { deck, beats, on }
    }

    fn slip(s: &RoomState, deck: usize, t: i64) -> f64 {
        s.decks[deck].slip_position_at(t)
    }

    #[test]
    fn a_roll_loops_while_held_and_lets_go_where_the_track_has_got_to() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        // 120 BPM, beats every 0.5 s from 0.
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, Action::Play { deck: 0 });
        // A ½-beat roll: the half of the beat the playhead is in.
        go(&mut s, 5_300_000, roll(0, 0.5, true));
        let d = s.decks[0];
        assert_eq!(d.active_loop(), Some((5.25, 5.5)));
        assert_eq!(d.loop_span(), None, "not an ordinary loop");
        assert!(close(at(&s, 0, 5_450_000), 5.45));
        assert!(close(at(&s, 0, 5_600_000), 5.35));
        assert!(close(at(&s, 0, 6_900_000), 5.4));
        // Underneath, the track runs on.
        assert!(close(slip(&s, 0, 6_900_000), 6.9));
        // Letting go: on from where the track has got to.
        let gen = s.decks[0].gen;
        go(&mut s, 7_100_000, roll(0, 0.5, false));
        let d = s.decks[0];
        assert!(d.roll.is_none() && d.playing && d.gen > gen);
        assert!(close(at(&s, 0, 7_100_000), 7.1));
        assert!(close(at(&s, 0, 9_000_000), 9.0));
        // Let go before it has gone round: seamless, not even a jump.
        go(&mut s, 10_100_000, roll(0, 4.0, true));
        assert_eq!(s.decks[0].active_loop(), Some((10.0, 12.0)));
        let gen = s.decks[0].gen;
        go(&mut s, 11_500_000, roll(0, 4.0, false));
        assert_eq!(s.decks[0].gen, gen);
        assert!(close(at(&s, 0, 12_500_000), 12.5));
        // A tempo change carries the track underneath too.
        go(&mut s, 20_100_000, roll(0, 1.0, true));
        go(
            &mut s,
            20_200_000,
            Action::Tempo {
                deck: 0,
                tempo: 1.1,
            },
        );
        assert_eq!(s.decks[0].active_loop(), Some((20.0, 20.5)));
        assert!(close(at(&s, 0, 21_200_000), 20.3));
        go(&mut s, 21_200_000, roll(0, 1.0, false));
        assert!(close(at(&s, 0, 21_200_000), 21.3));
        assert!(close(at(&s, 0, 22_200_000), 22.4));
    }

    #[test]
    fn switching_roll_sizes_keeps_the_track_running_underneath() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, Action::Play { deck: 0 });
        go(&mut s, 5_300_000, roll(0, 1.0, true));
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 5.5)));
        assert!(close(at(&s, 0, 5_900_000), 5.4));
        // A shorter size: from the same in point, at the point in it the
        // track underneath is at (0.9 s after the in point, 0.15 into ½).
        go(&mut s, 5_900_000, roll(0, 0.5, true));
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 5.25)));
        assert!(close(at(&s, 0, 5_900_000), 5.15));
        assert!(close(at(&s, 0, 6_050_000), 5.05));
        for t in [6_000_123, 6_040_000, 6_087_000] {
            let lag = (slip(&s, 0, t) - at(&s, 0, t)).rem_euclid(0.25);
            assert!(lag < 1e-6 || 0.25 - lag < 1e-6, "out of step at {t}: {lag}");
        }
        go(&mut s, 6_100_000, roll(0, 0.25, true));
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 5.125)));
        assert!(close(at(&s, 0, 6_100_000), 5.1));
        // Pressing it again changes nothing, nor does letting go of a size
        // that isn't rolling.
        let held = s.decks[0].roll;
        go(&mut s, 6_200_000, roll(0, 0.25, true));
        go(&mut s, 6_200_000, roll(0, 1.0, false));
        assert_eq!(s.decks[0].roll, held);
        // Back up to 2 beats: from the beat the roll starts on, in step.
        go(&mut s, 6_300_000, roll(0, 2.0, true));
        assert_eq!(s.decks[0].active_loop(), Some((5.0, 6.0)));
        assert!(close(at(&s, 0, 6_300_000), 5.3));
        // Let go: the track, as if it had never rolled.
        go(&mut s, 7_000_000, roll(0, 2.0, false));
        assert!(s.decks[0].roll.is_none());
        assert!(close(at(&s, 0, 7_000_000), 7.0));
        assert!(close(at(&s, 0, 8_000_000), 8.0));
    }

    #[test]
    fn a_roll_over_a_loop_comes_back_to_the_loop() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        go(&mut s, 0, Action::Play { deck: 0 });
        go(
            &mut s,
            5_300_000,
            Action::BeatLoop {
                deck: 0,
                beats: 4.0,
            },
        );
        assert!(close(at(&s, 0, 8_000_000), 6.0));
        // A 1-beat roll inside the 4-beat loop.
        go(&mut s, 8_000_000, roll(0, 1.0, true));
        let d = s.decks[0];
        assert_eq!(d.active_loop(), Some((6.0, 6.5)));
        assert_eq!(d.loop_span(), Some((5.0, 7.0)));
        assert!(d.looping && d.loop_beats == Some(4.0));
        assert!(close(at(&s, 0, 9_200_000), 6.2));
        // Underneath, the loop goes round as usual (7.2 is 5.2).
        assert!(close(slip(&s, 0, 9_200_000), 5.2));
        go(&mut s, 9_200_000, roll(0, 1.0, false));
        let d = s.decks[0];
        assert_eq!(d.active_loop(), Some((5.0, 7.0)));
        assert!(close(at(&s, 0, 9_200_000), 5.2));
        assert!(close(at(&s, 0, 10_000_000), 6.0));
        // A roll longer than the loop plays on past the loop's end, while
        // the track underneath goes round the loop.
        go(&mut s, 12_000_000, roll(0, 8.0, true));
        assert_eq!(s.decks[0].active_loop(), Some((6.0, 10.0)));
        assert!(close(at(&s, 0, 13_500_000), 7.5));
        go(&mut s, 13_500_000, roll(0, 8.0, false));
        assert!(s.decks[0].looping);
        assert!(close(at(&s, 0, 13_500_000), 5.5));
        // EXIT under a roll: back in the loop, then out of it.
        go(&mut s, 14_000_000, roll(0, 0.25, true));
        go(&mut s, 14_600_000, Action::Reloop { deck: 0 });
        let d = s.decks[0];
        assert!(d.roll.is_none() && !d.looping);
        assert!(close(at(&s, 0, 14_600_000), 6.6));
        assert!(close(at(&s, 0, 15_600_000), 7.6));
    }

    #[test]
    fn rolls_need_a_playing_deck_and_jumps_let_go_of_them() {
        let mut s = RoomState::default();
        let mut seq = 0;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        go(&mut s, 0, grid_load(0, 1, 120.0, 0.0));
        // Paused: nothing to roll.
        go(&mut s, 0, roll(0, 1.0, true));
        assert!(s.decks[0].roll.is_none());
        go(&mut s, 0, Action::Play { deck: 0 });
        // PAUSE lets go: the deck stops where the track has got to.
        go(&mut s, 2_100_000, roll(0, 0.5, true));
        go(&mut s, 2_600_000, Action::Pause { deck: 0 });
        let d = s.decks[0];
        assert!(!d.playing && d.roll.is_none());
        assert!(close(at(&s, 0, 9_000_000), 2.6));
        go(&mut s, 3_000_000, Action::Play { deck: 0 });
        // Scratching under a roll moves what's heard; the track runs on.
        go(&mut s, 4_000_000, roll(0, 1.0, true));
        assert_eq!(s.decks[0].active_loop(), Some((3.5, 4.0)));
        go(
            &mut s,
            4_100_000,
            Action::JogTouch {
                deck: 0,
                down: true,
                spin: 0.0,
            },
        );
        go(
            &mut s,
            4_200_000,
            Action::Nudge {
                deck: 0,
                delta: -0.3,
            },
        );
        assert!(s.decks[0].roll.is_some());
        assert!(close(at(&s, 0, 4_500_000), 3.4));
        assert!(close(slip(&s, 0, 4_500_000), 4.1));
        go(
            &mut s,
            4_600_000,
            Action::JogTouch {
                deck: 0,
                down: false,
                spin: 0.0,
            },
        );
        assert!(close(at(&s, 0, 4_700_000), 3.5));
        assert!(close(slip(&s, 0, 4_700_000), 4.3));
        go(&mut s, 4_800_000, roll(0, 1.0, false));
        assert!(close(at(&s, 0, 4_800_000), 4.4));
        // Setting a hot cue under a roll keeps rolling; jumping to one lets go.
        go(&mut s, 6_000_000, roll(0, 1.0, true));
        go(&mut s, 6_100_000, Action::HotCue { deck: 0, slot: 0 });
        assert!(s.decks[0].roll.is_some());
        assert!(close(s.decks[0].hot_cues[0].unwrap(), 5.7));
        go(&mut s, 6_300_000, Action::HotCue { deck: 0, slot: 0 });
        assert!(s.decks[0].roll.is_none());
        assert!(close(at(&s, 0, 6_300_000), 5.7));
        // A loop control lets go first: LOOP IN marks where the track is.
        go(&mut s, 7_000_000, roll(0, 0.25, true));
        go(&mut s, 7_500_000, loop_in(false));
        let d = s.decks[0];
        assert!(d.roll.is_none());
        assert!(close(d.loop_in.unwrap(), 6.9));
        assert!(close(at(&s, 0, 7_500_000), 6.9));
        // Loading another track (fader down, so it can be loaded while it
        // rolls) forgets the roll.
        go(&mut s, 8_000_000, roll(0, 0.25, true));
        go(&mut s, 8_050_000, Action::Volume { deck: 0, v: 0.0 });
        go(&mut s, 8_100_000, grid_load(0, 2, 120.0, 0.0));
        assert_eq!(s.decks[0].track, Some(tid(2)));
        assert!(s.decks[0].roll.is_none());
    }

    #[test]
    fn rolls_and_quantized_loops() {
        // Beats at 0.25 s, 0.75 s … (120 BPM), playing from 0:00.
        let mut s = playing_on_grid(0.25);
        let mut seq = 10;
        let mut go = |s: &mut RoomState, t: i64, a: Action| {
            seq += 1;
            s.apply(&ev(t, 1, seq, a));
        };
        // A quantized LOOP IN under a roll lets go first, and snaps where
        // the track has got to (10.9 s: the beat at 10.75), not where the
        // roll is (10.275 s, nearest 10.25).
        go(&mut s, 10_300_000, roll(0, 0.25, true));
        assert_eq!(s.decks[0].active_loop(), Some((10.25, 10.375)));
        assert!(close(at(&s, 0, 10_900_000), 10.275));
        go(&mut s, 10_900_000, loop_in(true));
        assert!(s.decks[0].roll.is_none());
        assert_eq!(s.decks[0].loop_in, Some(10.75));
        // OUT 4.4 beats later: a quantized 1-bar loop.
        go(&mut s, 12_950_000, loop_out(true));
        assert_eq!(s.decks[0].active_loop(), Some((10.75, 12.75)));
        assert_eq!(s.decks[0].loop_beats, Some(4.0));
        // A roll over it comes back into it, on the beat.
        go(&mut s, 13_000_000, roll(0, 1.0, true));
        assert_eq!(s.decks[0].active_loop(), Some((10.75, 11.25)));
        assert!(close(at(&s, 0, 14_600_000), 11.1));
        assert!(close(slip(&s, 0, 14_600_000), 12.6));
        go(&mut s, 14_600_000, roll(0, 1.0, false));
        let d = s.decks[0];
        assert_eq!(d.active_loop(), Some((10.75, 12.75)));
        assert_eq!(d.loop_beats, Some(4.0));
        assert!(close(at(&s, 0, 15_000_000), 11.0));
        // A quantized OUT under a roll lets go first too: the track is 2.5
        // beats into the loop, so the loop becomes 2 beats, and the track
        // (past its new end) has gone round it.
        go(&mut s, 15_500_000, roll(0, 0.5, true));
        assert_eq!(s.decks[0].active_loop(), Some((11.5, 11.75)));
        go(&mut s, 16_000_000, loop_out(true));
        let d = s.decks[0];
        assert!(d.roll.is_none());
        assert_eq!(d.active_loop(), Some((10.75, 11.75)));
        assert_eq!(d.loop_beats, Some(2.0));
        assert!(close(at(&s, 0, 16_000_000), 11.0));
    }

    /// Phase difference (beats, -0.5..0.5) between what decks A and B
    /// sound like at time t (under a roll, not the track underneath).
    fn heard_offset(s: &RoomState, t: i64) -> f64 {
        let phase = |d: &DeckState| d.grid.unwrap().phase(d.position_at(t), 1.0);
        let d = phase(&s.decks[0]) - phase(&s.decks[1]);
        d - d.round()
    }

    #[test]
    fn a_rolling_synced_deck_comes_back_on_the_beat() {
        let base = [
            grid_load(0, 1, 128.0, 0.1),
            grid_load(1, 2, 124.0, 0.37),
            Action::Play { deck: 0 },
            Action::Play { deck: 1 },
        ];
        let mut tl = Timeline::new(0);
        let mut plain = Timeline::new(0);
        let mut seq = 0;
        for a in base {
            seq += 1;
            tl.insert(ev(0, 1, seq, a.clone()));
            plain.insert(ev(0, 1, seq, a));
        }
        seq += 1;
        tl.insert(ev(1_000_000, 1, seq, Action::Sync { deck: 1, on: true }));
        plain.insert(ev(1_000_000, 1, seq, Action::Sync { deck: 1, on: true }));
        let mut go = |tl: &mut Timeline, t: i64, a: Action| {
            seq += 1;
            tl.insert(ev(t, 1, seq, a));
        };
        // A whole-beat roll sounds on the beat while it plays.
        go(&mut tl, 2_345_000, roll(1, 1.0, true));
        for t in [2_400_000, 3_000_000, 3_777_000] {
            assert!(heard_offset(&tl.state_at(t), t).abs() < 1e-6, "at {t}");
        }
        // Down to 1/16 (a stutter), then let go: back on the beat, exactly
        // where the deck would be if it had never rolled.
        go(&mut tl, 4_000_000, roll(1, 0.0625, true));
        let t = 4_321_000;
        let s = tl.state_at(t);
        let (a, b) = s.decks[1].roll_span().unwrap();
        assert!(a <= at(&s, 1, t) && at(&s, 1, t) < b && b - a < 0.031);
        go(&mut tl, 5_000_000, roll(1, 0.0625, false));
        for t in [5_000_000, 9_000_000] {
            let s = tl.state_at(t);
            assert!(heard_offset(&s, t).abs() < 1e-6, "at {t}");
            assert!((at(&s, 1, t) - at(&plain.state_at(t), 1, t)).abs() < 1e-9);
        }
        // SYNC pressed under a roll lines up the track underneath.
        go(&mut tl, 10_000_000, Action::Sync { deck: 1, on: false });
        go(
            &mut tl,
            10_000_000,
            Action::Tempo {
                deck: 1,
                tempo: 1.05,
            },
        );
        go(&mut tl, 11_000_000, roll(1, 0.25, true));
        go(&mut tl, 11_500_000, Action::Sync { deck: 1, on: true });
        assert!(tl.state_at(11_600_000).decks[1].roll.is_some());
        go(&mut tl, 12_400_000, roll(1, 0.25, false));
        let t = 14_000_000;
        assert!(heard_offset(&tl.state_at(t), t).abs() < 1e-6);
    }

    #[test]
    fn rolls_converge_regardless_of_arrival_order() {
        let mut events = vec![
            ev(0, 1, 1, grid_load(0, 1, 126.0, 0.2)),
            ev(0, 2, 1, grid_load(1, 2, 124.0, 0.1)),
            ev(100_000, 1, 2, Action::Play { deck: 0 }),
            ev(150_000, 2, 2, Action::Play { deck: 1 }),
            ev(400_000, 2, 3, Action::Sync { deck: 1, on: true }),
            ev(
                900_000,
                1,
                3,
                Action::BeatLoop {
                    deck: 0,
                    beats: 4.0,
                },
            ),
            ev(1_200_000, 1, 4, roll(0, 0.5, true)),
            ev(1_300_000, 2, 4, roll(1, 1.0, true)),
            ev(1_700_000, 1, 5, roll(0, 0.125, true)),
            ev(
                1_900_000,
                2,
                5,
                Action::Tempo {
                    deck: 1,
                    tempo: 1.02,
                },
            ),
            ev(2_100_000, 1, 6, roll(0, 0.5, false)),
            ev(2_300_000, 1, 7, roll(0, 0.125, false)),
            ev(2_600_000, 2, 6, roll(1, 1.0, false)),
            ev(3_000_000, 1, 8, roll(0, 2.0, true)),
            ev(3_400_000, 1, 9, Action::Pause { deck: 0 }),
        ];
        let mut a = Timeline::new(0);
        for e in &events {
            a.insert(e.clone());
        }
        let rolls = |s: &RoomState| s.decks.map(|d| d.roll.map(|r| r.beats));
        assert_eq!(rolls(&a.state_at(1_500_000))[..2], [Some(0.5), Some(1.0)]);
        assert_eq!(rolls(&a.state_at(2_200_000))[..2], [Some(0.125), Some(1.0)]);
        assert_eq!(rolls(&a.state_at(2_400_000))[..2], [None, Some(1.0)]);
        assert_eq!(rolls(&a.state_at(9_000_000))[..2], [None, None]);
        // Sent whole (a resync), the rolls come out the same.
        let wire: Timeline = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        for t in [1_500_000, 2_200_000, 3_200_000] {
            assert_eq!(rolls(&a.state_at(t)), rolls(&wire.state_at(t)), "at {t}");
        }
        for seed in 0..8 {
            fastrand::Rng::with_seed(seed).shuffle(&mut events);
            let mut b = Timeline::new(0);
            for e in &events {
                b.insert(e.clone());
            }
            for t in [
                0, 1_250_000, 1_800_000, 2_200_000, 2_700_000, 3_200_000, 9_000_000,
            ] {
                assert_eq!(a.state_at(t).digest(), b.state_at(t).digest(), "at {t}");
            }
        }
        let e = ev(1, 2, 3, roll(1, 0.0625, true));
        let json = serde_json::to_string(&e).unwrap();
        assert!(json.contains(r#""a":"Roll""#), "{json}");
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), e);
    }

    fn load(deck: u8, track: u8) -> Action {
        Action::Load {
            deck,
            track: tid(track),
            duration: 200.0,
            cue: 0.0,
            grid: None,
            key: -1,
            hot_cues: None,
        }
    }

    #[test]
    fn a_new_deck_has_echo_reverb_and_phaser_off() {
        let fx = DeckState::default().fx;
        let kinds = fx.slots.map(|s| s.kind);
        assert_eq!(kinds, [FxKind::Echo, FxKind::Reverb, FxKind::Phaser]);
        assert!(fx
            .slots
            .iter()
            .all(|s| !s.on && s.depth == 0.5 && s.since == 0));
        assert_eq!(fx.beats(), 1.0);
        assert!(!fx.any_on());
        assert_eq!(FX_BEATS[FX_BEATS_DEFAULT as usize], 1.0);
        assert_eq!(FxKind::Echo.next(), FxKind::Reverb);
        assert_eq!(FxKind::Phaser.next(), FxKind::Echo);
    }

    #[test]
    fn effects_apply_and_clamp() {
        let mut tl = Timeline::new(0);
        let fx = |a: Action| a;
        tl.insert(ev(
            1_000,
            7,
            1,
            fx(Action::FxOn {
                deck: 1,
                slot: 2,
                on: true,
            }),
        ));
        tl.insert(ev(
            2_000,
            7,
            2,
            Action::FxDepth {
                deck: 1,
                slot: 2,
                v: 1.7,
            },
        ));
        tl.insert(ev(
            3_000,
            7,
            3,
            Action::FxDepth {
                deck: 1,
                slot: 0,
                v: -0.3,
            },
        ));
        tl.insert(ev(
            4_000,
            7,
            4,
            Action::FxBeats {
                deck: 1,
                beats: 200,
            },
        ));
        tl.insert(ev(
            5_000,
            7,
            5,
            Action::FxSelect {
                deck: 1,
                slot: 1,
                kind: FxKind::Echo,
            },
        ));
        // Out of range: nothing happens (and nothing panics).
        tl.insert(ev(
            6_000,
            7,
            6,
            Action::FxOn {
                deck: 1,
                slot: 3,
                on: true,
            },
        ));
        tl.insert(ev(
            6_500,
            7,
            7,
            Action::FxOn {
                deck: 9,
                slot: 0,
                on: true,
            },
        ));
        tl.insert(ev(
            6_600,
            7,
            8,
            Action::FxDepth {
                deck: 1,
                slot: 1,
                v: f32::NAN,
            },
        ));
        let s = tl.latest();
        let b = s.decks[1].fx;
        assert!(b.slots[2].on);
        assert_eq!(b.slots[2].since, 1_000);
        assert_eq!(b.slots[2].depth, 1.0);
        assert_eq!(b.slots[0].depth, 0.0);
        assert_eq!(b.slots[1].depth, 0.0);
        assert_eq!(b.beats as usize, FX_BEATS.len() - 1);
        assert_eq!(b.beats(), 32.0);
        assert_eq!(b.slots[1].kind, FxKind::Echo);
        assert_eq!(b.slots[1].since, 5_000);
        assert!(!b.slots[0].on && !b.slots[1].on);
        assert_eq!(s.decks[1].last_touch, 7);
        // The other decks' banks are untouched.
        assert_eq!(s.decks[0].fx, FxBank::default());
        // Switching on again, or picking the same effect, keeps `since`.
        tl.insert(ev(
            7_000,
            7,
            9,
            Action::FxOn {
                deck: 1,
                slot: 2,
                on: true,
            },
        ));
        tl.insert(ev(
            7_500,
            7,
            10,
            Action::FxSelect {
                deck: 1,
                slot: 1,
                kind: FxKind::Echo,
            },
        ));
        let b = tl.latest().decks[1].fx;
        assert_eq!((b.slots[2].since, b.slots[1].since), (1_000, 5_000));
        // Off, then on: a new starting point.
        tl.insert(ev(
            8_000,
            7,
            11,
            Action::FxOn {
                deck: 1,
                slot: 2,
                on: false,
            },
        ));
        tl.insert(ev(
            9_000,
            7,
            12,
            Action::FxOn {
                deck: 1,
                slot: 2,
                on: true,
            },
        ));
        assert_eq!(tl.latest().decks[1].fx.slots[2].since, 9_000);
    }

    #[test]
    fn effects_dont_touch_the_track() {
        let mut tl = Timeline::new(0);
        tl.insert(ev(1_000, 1, 1, load(0, 1)));
        tl.insert(ev(2_000, 1, 2, Action::Play { deck: 0 }));
        tl.insert(ev(
            3_000_000,
            1,
            3,
            Action::Roll {
                deck: 0,
                beats: 1.0,
                on: true,
            },
        ));
        let before = tl.latest().decks[0];
        let moves = [
            Action::FxOn {
                deck: 0,
                slot: 0,
                on: true,
            },
            Action::FxDepth {
                deck: 0,
                slot: 0,
                v: 0.8,
            },
            Action::FxBeats { deck: 0, beats: 2 },
            Action::FxSelect {
                deck: 0,
                slot: 0,
                kind: FxKind::Phaser,
            },
        ];
        for (i, a) in moves.into_iter().enumerate() {
            tl.insert(ev(3_100_000 + i as i64 * 1_000, 2, 1 + i as u64, a));
        }
        let after = tl.latest().decks[0];
        assert_eq!(
            (after.anchor_time, after.anchor_pos, after.gen),
            (before.anchor_time, before.anchor_pos, before.gen)
        );
        assert_eq!(after.roll, before.roll);
        assert!(after.playing);
        assert_eq!(after.last_touch, 2);
    }

    #[test]
    fn loading_and_ejecting_keep_the_bank() {
        let mut tl = Timeline::new(0);
        tl.insert(ev(
            1_000,
            1,
            1,
            Action::FxOn {
                deck: 2,
                slot: 0,
                on: true,
            },
        ));
        tl.insert(ev(2_000, 1, 2, Action::FxBeats { deck: 2, beats: 7 }));
        tl.insert(ev(
            3_000,
            1,
            3,
            Action::FxDepth {
                deck: 2,
                slot: 1,
                v: 0.2,
            },
        ));
        let bank = tl.latest().decks[2].fx;
        tl.insert(ev(4_000, 1, 4, load(2, 5)));
        assert_eq!(tl.latest().decks[2].track, Some(tid(5)));
        assert_eq!(tl.latest().decks[2].fx, bank);
        tl.insert(ev(5_000, 1, 5, Action::Eject { deck: 2 }));
        assert_eq!(tl.latest().decks[2].track, None);
        assert_eq!(tl.latest().decks[2].fx, bank);
    }

    #[test]
    fn effect_moves_converge_whatever_order_they_arrive_in() {
        let mut events = vec![
            ev(1_000, 1, 1, load(0, 1)),
            ev(
                2_000,
                1,
                2,
                Action::FxOn {
                    deck: 0,
                    slot: 0,
                    on: true,
                },
            ),
            ev(
                2_500,
                2,
                1,
                Action::FxOn {
                    deck: 0,
                    slot: 0,
                    on: false,
                },
            ),
            ev(
                3_000,
                2,
                2,
                Action::FxDepth {
                    deck: 0,
                    slot: 0,
                    v: 0.25,
                },
            ),
            ev(
                3_000,
                1,
                3,
                Action::FxDepth {
                    deck: 0,
                    slot: 0,
                    v: 0.75,
                },
            ),
            ev(
                3_500,
                2,
                3,
                Action::FxSelect {
                    deck: 0,
                    slot: 1,
                    kind: FxKind::Phaser,
                },
            ),
            ev(
                4_000,
                1,
                4,
                Action::FxOn {
                    deck: 0,
                    slot: 1,
                    on: true,
                },
            ),
            ev(4_100, 2, 4, Action::FxBeats { deck: 0, beats: 3 }),
            ev(4_200, 1, 5, Action::FxBeats { deck: 0, beats: 8 }),
            ev(
                5_000,
                2,
                5,
                Action::FxOn {
                    deck: 1,
                    slot: 2,
                    on: true,
                },
            ),
        ];
        let mut a = Timeline::new(0);
        for e in &events {
            a.insert(e.clone());
        }
        let s = a.latest().decks[0].fx;
        assert!(!s.slots[0].on);
        // Same time: the higher origin is applied last.
        assert_eq!(s.slots[0].depth, 0.25);
        assert_eq!((s.slots[1].kind, s.slots[1].on), (FxKind::Phaser, true));
        assert_eq!((s.slots[1].since, s.beats), (4_000, 8));
        for seed in 0..8 {
            fastrand::Rng::with_seed(seed).shuffle(&mut events);
            let mut b = Timeline::new(0);
            for e in &events {
                b.insert(e.clone());
            }
            for t in [0, 2_200, 3_200, 4_150, 9_000] {
                assert_eq!(a.state_at(t), b.state_at(t), "at {t}");
                assert_eq!(a.state_at(t).digest(), b.state_at(t).digest(), "at {t}");
            }
        }
    }

    #[test]
    fn effects_survive_the_wire() {
        let moves = [
            Action::FxOn {
                deck: 3,
                slot: 1,
                on: true,
            },
            Action::FxDepth {
                deck: 3,
                slot: 1,
                v: 0.123_456_79,
            },
            Action::FxSelect {
                deck: 3,
                slot: 2,
                kind: FxKind::Reverb,
            },
            Action::FxBeats { deck: 3, beats: 4 },
        ];
        let mut tl = Timeline::new(0);
        for (i, a) in moves.iter().enumerate() {
            let e = ev(1_000 + i as i64, 4, i as u64 + 1, a.clone());
            let json = serde_json::to_string(&e).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), e, "{json}");
            tl.insert(e);
        }
        let json = serde_json::to_string(&tl).unwrap();
        assert!(json.contains(r#""a":"FxSelect""#) && json.contains(r#""kind":"Reverb""#));
        let back: Timeline = serde_json::from_str(&json).unwrap();
        assert_eq!(back.latest(), tl.latest());
        assert_eq!(back.latest().digest(), tl.latest().digest());
        // A room state saved before effects existed loads with the default bank.
        let mut old: serde_json::Value = serde_json::to_value(RoomState::default()).unwrap();
        for d in old["decks"].as_array_mut().unwrap() {
            d.as_object_mut().unwrap().remove("fx");
        }
        let s: RoomState = serde_json::from_value(old).unwrap();
        assert_eq!(s.decks[0].fx, FxBank::default());
    }

    #[test]
    fn the_digest_sees_every_effect_field() {
        let base = RoomState::default();
        let changes: [&dyn Fn(&mut FxBank); 5] = [
            &|b| b.slots[1].kind = FxKind::Phaser,
            &|b| b.slots[2].on = true,
            &|b| b.slots[0].depth = 0.51,
            &|b| b.slots[1].since = 12,
            &|b| b.beats = 6,
        ];
        for (i, change) in changes.iter().enumerate() {
            for d in 0..DECKS {
                let mut s = base;
                change(&mut s.decks[d].fx);
                assert_ne!(s.digest(), base.digest(), "change {i} on deck {d}");
            }
        }
    }
}
