//! Sweep FX: what a channel's filter knob works when it isn't the filter
//! (see [`SweepFx`]): an echo, noise, or the track washed out into its own
//! echo. One choice for the whole mixer, like the Denon SC Live 4's Sweep
//! FX buttons; each channel's knob sets how much.
//!
//! They sit in the channel strip where the filter is, after the EQ and
//! before the fader, so the headphone cue hears them too (the filter itself
//! stays in `render.rs`, exactly as it was). Everything comes from the room
//! at the block being rendered: the choice, the knob and the deck's BPM. So
//! every lane works them out the same way. The noise is the same in every
//! lane too: each sample comes from the room clock's frame, not from a
//! running generator.
//!
//! Like the FX bank (`fx.rs`), they cost nothing while they're quiet: with
//! the knob in the middle and no echo left ringing, the channel's signal
//! doesn't go near them. Every buffer is allocated in [`Sweep::new`];
//! nothing here allocates, locks or does unbounded work.

use crate::fx::{deck_bpm, EchoLine, Smooth};
use crate::model::{DeckState, SweepFx};

/// Either side of the knob's middle, this much of its travel still counts
/// as the middle: a knob resting a step or two off adds nothing. (A 7-bit
/// controller has no exact middle: it sends 63 or 64, 0.4% either side.)
pub const SWEEP_CENTRE: f32 = 0.02;

/// Echo: how much of the channel goes into the echo with the knob all the
/// way (it comes back at full level, on top of the track at unity), and the
/// feedback just off the middle and all the way. Tuned by measurement (see
/// the tests): on loud noise all the way, the channel gets about 2.2 dB
/// louder (the filter in the loop takes some of each repeat). Mixxx's 0.8
/// and 0.9 measure 3.3 dB here, and build up more on a steady loop.
const ECHO_SEND: f32 = 0.7;
const ECHO_FEEDBACK: (f32, f32) = (0.3, 0.75);
/// The echo's time in beats, by thirds of the knob's turn: to the left
/// shorter, to the right longer (Mixxx's 0.5 · 2^±turn, on the beat).
const ECHO_BEATS_LEFT: [f64; 3] = [0.5, 0.375, 0.25];
const ECHO_BEATS_RIGHT: [f64; 3] = [0.5, 0.75, 1.0];
/// Wash Out: the echo's time to the left and to the right (in beats), its
/// feedback, and the level it comes back at. All the way, the track is
/// gone and its echo, at about the track's level on noise, carries on.
const WASH_BEATS: (f64, f64) = (1.0, 0.5);
const WASH_FEEDBACK: f32 = 0.6;
const WASH_RETURN: f32 = 0.8;
/// Noise all the way, RMS (−14 dBFS), pink or white alike: Mixxx's 0.35
/// in amplitude on white noise. It rises as the turn squared, like a
/// fader's taper, so it comes in gently.
const NOISE_RMS: f32 = 0.2;
/// White noise of RMS 1 is uniform over ±√3.
const WHITE_SCALE: f32 = 1.732_050_8;
/// Paul Kellet's pink filter, fed uniform noise of ±1, comes out at this
/// RMS (measured over 20 s at 44.1 and 48 kHz: see the tests).
const PINK_RMS: f32 = 1.7726;

/// How far knob `k` (0..1) is turned from its middle: 0 within
/// [`SWEEP_CENTRE`], up to 1 at either end; and whether it's to the left.
pub fn turn(k: f32) -> (f32, bool) {
    let off = (k - 0.5).abs();
    let t = ((off - SWEEP_CENTRE) / (0.5 - SWEEP_CENTRE)).clamp(0.0, 1.0);
    (if t.is_nan() { 0.0 } else { t }, k < 0.5)
}

/// An echo the knob sends the channel into. Its output is always heard, so
/// when the knob comes back to the middle, or another sweep FX is chosen,
/// what's in it rings out. It's idle (and forgets its line) once nothing
/// goes in and everything it could still play is silent.
struct SweepEcho {
    line: EchoLine,
    send: Smooth,
    feedback: Smooth,
    /// How loud what it plays is heard.
    ret: f32,
    /// The echo time in beats, kept while the knob is in the middle, so a
    /// tail rings out at its own time.
    beats: f64,
    idle: bool,
}

impl SweepEcho {
    fn new(sr: f64, feedback: f32, ret: f32) -> Self {
        Self {
            line: EchoLine::new(sr),
            send: Smooth::new(0.0, sr),
            feedback: Smooth::new(feedback, sr),
            ret,
            beats: 0.5,
            idle: true,
        }
    }

    /// `send`: how much of the channel goes in now (0 when it isn't
    /// chosen or the knob is in the middle). `beats`: its time, if the
    /// knob sets one now. `beat_s`: a beat, in seconds.
    fn prepare(&mut self, send: f32, feedback: f32, beats: Option<f64>, beat_s: f64, prime: bool) {
        if let Some(b) = beats {
            self.beats = b;
        }
        if self.idle {
            if send <= 0.0 {
                return;
            }
            self.idle = false;
            self.send.now = 0.0;
            self.feedback.now = feedback;
        }
        self.line.set_time(self.beats * beat_s);
        self.send.target = send;
        self.feedback.target = feedback;
        if prime {
            self.send.now = send;
            self.feedback.now = feedback;
        }
    }

    /// What it plays this frame, fed `x`.
    #[inline]
    fn run(&mut self, x: [f32; 2]) -> [f32; 2] {
        let s = self.send.next();
        let fb = self.feedback.next();
        let e = self.line.read();
        self.line.write([x[0] * s, x[1] * s], e, fb);
        [e[0] * self.ret, e[1] * self.ret]
    }

    fn settle(&mut self) {
        if !self.idle && self.send.now == 0.0 && self.send.target == 0.0 && self.line.rung_out() {
            self.idle = true;
            self.line.clear();
        }
    }
}

/// White noise from a frame number: the same frame gives the same sample
/// in every lane (SplitMix64, 24 bits, uniform over ±1).
#[inline]
fn white(seed: u64, frame: u64, c: usize) -> f32 {
    let mut z = seed
        ^ frame
            .wrapping_mul(2)
            .wrapping_add(c as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// Paul Kellet's pink noise filter (−3 dB an octave, within 0.05 dB from
/// 9 Hz up at 44.1 kHz), fed one white sample.
#[inline]
fn pink(b: &mut [f32; 7], w: f32) -> f32 {
    b[0] = 0.99886 * b[0] + w * 0.055_517_9;
    b[1] = 0.99332 * b[1] + w * 0.075_075_9;
    b[2] = 0.969 * b[2] + w * 0.153_852;
    b[3] = 0.8665 * b[3] + w * 0.310_485_6;
    b[4] = 0.55 * b[4] + w * 0.532_952_2;
    b[5] = -0.7616 * b[5] - w * 0.016_898;
    let out = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
    b[6] = w * 0.115_926;
    out
}

/// Noise added to the channel: pink and white, each with its own level, so
/// turning from one side to the other crossfades them.
struct Noise {
    pink: Smooth,
    white: Smooth,
    /// The pink filter's state, per channel.
    b: [[f32; 7]; 2],
    /// The room clock's frame this sample is for.
    frame: u64,
    /// Each deck its own noise: two decks' don't add up as one.
    seed: u64,
    idle: bool,
}

impl Noise {
    fn new(sr: f64, deck: usize) -> Self {
        Self {
            pink: Smooth::new(0.0, sr),
            white: Smooth::new(0.0, sr),
            b: [[0.0; 7]; 2],
            frame: 0,
            seed: 0x7A6E_D3C1_0000_0000 ^ (deck as u64).wrapping_mul(0xA24B_AED4_963E_E407),
            idle: true,
        }
    }

    /// `pink`, `white`: their RMS now. `frame`: the room clock's frame of
    /// the block's first sample.
    fn prepare(&mut self, pink: f32, white: f32, frame: u64, prime: bool) {
        if self.idle {
            if pink <= 0.0 && white <= 0.0 {
                return;
            }
            self.idle = false;
        }
        self.pink.target = pink;
        self.white.target = white;
        if prime {
            self.pink.now = pink;
            self.white.now = white;
        }
        self.frame = frame;
    }

    #[inline]
    fn run(&mut self) -> [f32; 2] {
        let gp = self.pink.next() / PINK_RMS;
        let gw = self.white.next() * WHITE_SCALE;
        let mut y = [0.0; 2];
        for (c, (y, b)) in y.iter_mut().zip(&mut self.b).enumerate() {
            let w = white(self.seed, self.frame, c);
            *y = pink(b, w) * gp + w * gw;
        }
        self.frame = self.frame.wrapping_add(1);
        y
    }

    fn settle(&mut self) {
        let silent = |s: &Smooth| s.now == 0.0 && s.target == 0.0;
        if !self.idle && silent(&self.pink) && silent(&self.white) {
            self.idle = true;
            self.b = [[0.0; 7]; 2];
        }
    }
}

/// A channel's sweep FX in one lane: Echo, Noise and Wash Out, each running
/// only while it's heard. (The filter is the lane's own.)
pub struct Sweep {
    echo: SweepEcho,
    wash: SweepEcho,
    noise: Noise,
    /// The track's own level: 1, but for Wash Out.
    dry: Smooth,
    sr: f64,
    /// Something is heard or still ringing: the channel goes through
    /// [`Sweep::run`].
    busy: bool,
}

impl Sweep {
    /// Allocates everything it will ever need (two 2-second echo lines).
    pub fn new(sample_rate: f64, deck: usize) -> Self {
        Self {
            echo: SweepEcho::new(sample_rate, ECHO_FEEDBACK.0, 1.0),
            wash: SweepEcho::new(sample_rate, WASH_FEEDBACK, WASH_RETURN),
            noise: Noise::new(sample_rate, deck),
            dry: Smooth::new(1.0, sample_rate),
            sr: sample_rate,
            busy: false,
        }
    }

    /// Whether the channel has to go through [`Sweep::run`] this block.
    /// When it doesn't, the sweep FX add nothing and take nothing away.
    #[inline]
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Ready it for a block whose first frame is heard at shared time `ts`,
    /// from the room then: the sweep FX chosen (`kind`) and the deck, whose
    /// filter knob sets how much. `prime`: the lane's first block, which
    /// starts where the room is. Costs nothing while nothing is turned and
    /// nothing rings.
    pub fn prepare(&mut self, kind: Option<SweepFx>, st: &DeckState, ts: i64, prime: bool) {
        let (t, left) = turn(st.filter);
        let on = |k: SweepFx| kind == Some(k) && t > 0.0;
        if !self.busy && !on(SweepFx::Echo) && !on(SweepFx::Noise) && !on(SweepFx::WashOut) {
            return;
        }
        let beat_s = 60.0 / deck_bpm(st, ts);
        let (send, feedback, beats) = if on(SweepFx::Echo) {
            let step = ((t * 3.0) as usize).min(2);
            let table = if left {
                ECHO_BEATS_LEFT
            } else {
                ECHO_BEATS_RIGHT
            };
            let fb = ECHO_FEEDBACK.0 + (ECHO_FEEDBACK.1 - ECHO_FEEDBACK.0) * t;
            (ECHO_SEND * t, fb, Some(table[step]))
        } else {
            (0.0, ECHO_FEEDBACK.0, None)
        };
        self.echo.prepare(send, feedback, beats, beat_s, prime);
        let (send, beats, dry) = if on(SweepFx::WashOut) {
            let beats = if left { WASH_BEATS.0 } else { WASH_BEATS.1 };
            (t, Some(beats), 1.0 - t)
        } else {
            (0.0, None, 1.0)
        };
        self.wash.prepare(send, WASH_FEEDBACK, beats, beat_s, prime);
        self.dry.target = dry;
        if prime {
            self.dry.now = dry;
        }
        // Noise only while the deck makes a sound: a stopped deck doesn't
        // hiss.
        let level = if on(SweepFx::Noise) && st.sounding_at(ts) {
            NOISE_RMS * t * t
        } else {
            0.0
        };
        let (pink, white) = if left { (level, 0.0) } else { (0.0, level) };
        let frame = (ts as f64 * self.sr * 1e-6).round() as i64;
        self.noise.prepare(pink, white, frame as u64, prime);
        self.update_busy();
    }

    /// One frame: the track's level, and what's added on top of it.
    #[inline]
    pub fn run(&mut self, x: [f32; 2]) -> (f32, [f32; 2]) {
        let dry = self.dry.next();
        let mut wet = [0.0f32; 2];
        if !self.echo.idle {
            let e = self.echo.run(x);
            wet = [wet[0] + e[0], wet[1] + e[1]];
        }
        if !self.wash.idle {
            let e = self.wash.run(x);
            wet = [wet[0] + e[0], wet[1] + e[1]];
        }
        if !self.noise.idle {
            let n = self.noise.run();
            wet = [wet[0] + n[0], wet[1] + n[1]];
        }
        (dry, wet)
    }

    /// After a block: whatever has rung out goes idle.
    pub fn settle(&mut self) {
        if !self.busy {
            return;
        }
        self.echo.settle();
        self.wash.settle();
        self.noise.settle();
        self.update_busy();
    }

    fn update_busy(&mut self) {
        self.busy = !self.echo.idle
            || !self.wash.idle
            || !self.noise.idle
            || self.dry.now != 1.0
            || self.dry.target != 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::BeatGrid;
    use crate::model::TrackId;

    const SR: f64 = 48_000.0;

    /// A deck playing at `bpm` (beatgrid from 0 s; no grid if None) with its
    /// filter knob at `k`.
    fn deck(bpm: Option<f64>, k: f32) -> DeckState {
        DeckState {
            track: Some(TrackId([1; 32])),
            duration: 600.0,
            playing: true,
            grid: bpm.and_then(|b| BeatGrid::new(0.0, b)),
            filter: k,
            ..DeckState::default()
        }
    }

    /// `input` through a sweep in 64-frame blocks from shared time `t0`, as
    /// the lane does with sweep FX on: the track at the sweep's level, and
    /// what it adds. `at` gives the choice and the deck at each block.
    fn render(
        s: &mut Sweep,
        t0: i64,
        input: &[[f32; 2]],
        at: impl Fn(i64) -> (Option<SweepFx>, DeckState),
    ) -> Vec<[f32; 2]> {
        let mut out = Vec::with_capacity(input.len());
        for (b, block) in input.chunks(64).enumerate() {
            let ts = t0 + ((b * 64) as f64 * 1e6 / SR) as i64;
            let (kind, st) = at(ts);
            s.prepare(kind, &st, ts, b == 0);
            for x in block {
                out.push(if s.busy() {
                    let (g, w) = s.run(*x);
                    [x[0] * g + w[0], x[1] * g + w[1]]
                } else {
                    *x
                });
            }
            s.settle();
        }
        out
    }

    fn steady(kind: SweepFx, k: f32, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let mut s = Sweep::new(SR, 0);
        render(&mut s, 0, input, |_| (Some(kind), deck(Some(120.0), k)))
    }

    fn impulse(frames: usize) -> Vec<[f32; 2]> {
        let mut v = vec![[0.0; 2]; frames];
        v[0] = [1.0, 1.0];
        v
    }

    fn sine(frames: usize, hz: f64, amp: f32) -> Vec<[f32; 2]> {
        (0..frames)
            .map(|i| {
                let v = (i as f64 * 2.0 * std::f64::consts::PI * hz / SR).sin() as f32 * amp;
                [v, v]
            })
            .collect()
    }

    fn noise(frames: usize, seed: u64) -> Vec<[f32; 2]> {
        let mut rng = fastrand::Rng::with_seed(seed);
        (0..frames)
            .map(|_| {
                let x = (rng.f32() - 0.5) * 0.5;
                [x, x]
            })
            .collect()
    }

    fn rms(x: &[[f32; 2]]) -> f64 {
        (x.iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn peak(x: &[[f32; 2]]) -> f32 {
        x.iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0, f32::max)
    }

    /// Where the loudest sample within `window` frames of `around` is, and
    /// its level.
    fn peak_near(out: &[[f32; 2]], around: usize, window: usize) -> (usize, f32) {
        let from = around.saturating_sub(window);
        out[from..(around + window).min(out.len())]
            .iter()
            .enumerate()
            .fold((0, 0.0f32), |best, (i, f)| {
                if f[0].abs() > best.1 {
                    (from + i, f[0].abs())
                } else {
                    best
                }
            })
    }

    #[test]
    fn the_middle_of_the_knob_is_a_little_wide() {
        assert_eq!(turn(0.5), (0.0, false));
        // A 7-bit knob at rest sends 63 or 64; a step or two either side
        // still counts as the middle.
        for v in [62u8, 63, 64, 65] {
            assert_eq!(turn(v as f32 / 127.0).0, 0.0, "{v}");
        }
        assert!(turn(60.0 / 127.0).0 > 0.0);
        assert_eq!(turn(0.0), (1.0, true));
        assert_eq!(turn(1.0), (1.0, false));
        assert_eq!(turn(f32::NAN).0, 0.0);
        let mut last = 0.0;
        for i in 64..=127 {
            let (t, left) = turn(i as f32 / 127.0);
            assert!(t >= last && !left);
            last = t;
        }
    }

    /// In the middle (or a step off it), and with sweep FX off whatever the
    /// knob, nothing runs: the sound goes through untouched, bit for bit.
    #[test]
    fn nothing_turned_costs_nothing_and_changes_nothing() {
        let x = noise(48_000, 1);
        for kind in [
            None,
            Some(SweepFx::Echo),
            Some(SweepFx::Noise),
            Some(SweepFx::WashOut),
        ] {
            for k in [0.5, 63.0 / 127.0, 64.0 / 127.0] {
                let mut s = Sweep::new(SR, 0);
                let mut ever = false;
                let mut out = Vec::new();
                for (b, block) in x.chunks(64).enumerate() {
                    let ts = (b * 64) as i64 * 1_000_000 / 48_000;
                    s.prepare(kind, &deck(Some(120.0), k), ts, b == 0);
                    ever |= s.busy();
                    out.extend_from_slice(block);
                    s.settle();
                }
                assert!(!ever, "{kind:?} at {k}");
            }
        }
        // Off, the knob does nothing at all.
        for k in [0.0, 0.3, 1.0] {
            let mut s = Sweep::new(SR, 0);
            let y = render(&mut s, 0, &x, |_| (None, deck(Some(120.0), k)));
            assert_eq!(y, x);
            assert!(!s.busy());
        }
    }

    /// Echo: shorter to the left, longer to the right, on the beat: by
    /// thirds of the turn ½, ⅜, ¼ and ½, ¾, 1 beat; 120 BPM without a grid.
    #[test]
    fn the_echo_is_shorter_to_the_left_and_longer_to_the_right() {
        let x = impulse(96_000);
        for (bpm, beat) in [(Some(120.0), 0.5), (Some(128.0), 60.0 / 128.0), (None, 0.5)] {
            for (k, beats) in [
                (0.0, 0.25),
                (0.1, 0.25),
                (0.25, 0.375),
                (0.4, 0.5),
                (0.6, 0.5),
                (0.75, 0.75),
                (0.9, 1.0),
                (1.0, 1.0),
            ] {
                let mut s = Sweep::new(SR, 0);
                let y = render(&mut s, 0, &x, |_| (Some(SweepFx::Echo), deck(bpm, k)));
                let want = (beats * beat * SR).round() as usize;
                let (at, level) = peak_near(&y, want, 2_000);
                assert!(
                    at.abs_diff(want) <= 1,
                    "{bpm:?} k {k}: echo at {at}, want {want}"
                );
                // The first repeat comes back at the send's level.
                let (t, _) = turn(k);
                assert!((level - ECHO_SEND * t).abs() < 1e-3, "k {k}: {level}");
                // And nothing before it.
                assert!(peak(&y[1..want - 1]) == 0.0, "k {k}");
            }
        }
    }

    /// The further it turns, the louder the echo and the more it repeats.
    #[test]
    fn the_echo_gets_louder_and_longer_the_further_it_turns() {
        let x = impulse(240_000);
        let repeats = |k: f32| {
            let y = steady(SweepFx::Echo, k, &x);
            // 1 beat (24 000 frames) apart all the way right.
            (1..9)
                .map(|n| peak_near(&y, n * 24_000, 50).1)
                .collect::<Vec<f32>>()
        };
        let (most, full) = (repeats(0.9), repeats(1.0));
        assert!(full[0] > most[0]);
        // Each repeat quieter, more so for a click like this one: the
        // filter in the loop takes its top off each time round.
        for w in full.windows(2) {
            assert!(w[1] < w[0] && w[1] > 0.4 * w[0], "{full:?}");
        }
        let decay = |r: &[f32]| r[4] / r[0];
        let half_beat = |k: f32| {
            let y = steady(SweepFx::Echo, k, &x);
            [peak_near(&y, 12_000, 50).1, peak_near(&y, 60_000, 50).1]
        };
        // ½ beat a third of the way: feedback lower, so it dies sooner.
        let near = half_beat(0.6);
        assert!(near[1] / near[0] < decay(&full), "{near:?} {full:?}");
    }

    /// Back in the middle, or when another sweep FX is chosen, what's in the
    /// echo rings out at its own time and dies away, and then the sweep
    /// goes idle.
    #[test]
    fn an_echo_rings_out_when_the_knob_comes_back_or_the_choice_changes() {
        let x = impulse(48_000 * 12);
        let back = 250_000; // before the first repeat, at 1 beat (0.5 s)
        type At = Box<dyn Fn(i64) -> (Option<SweepFx>, DeckState)>;
        let cases: [(&str, At); 3] = [
            (
                "knob back",
                Box::new(move |t| {
                    let k = if t < back { 1.0 } else { 0.5 };
                    (Some(SweepFx::Echo), deck(Some(120.0), k))
                }),
            ),
            (
                "filter chosen",
                Box::new(move |t| {
                    let kind = if t < back {
                        SweepFx::Echo
                    } else {
                        SweepFx::Filter
                    };
                    (Some(kind), deck(Some(120.0), 1.0))
                }),
            ),
            (
                "off",
                Box::new(move |t| {
                    let kind = (t < back).then_some(SweepFx::Echo);
                    (kind, deck(Some(120.0), 1.0))
                }),
            ),
        ];
        for (name, at) in cases {
            let mut s = Sweep::new(SR, 0);
            let mut out = Vec::new();
            let mut idle_at = None;
            for (b, block) in x.chunks(64).enumerate() {
                let ts = ((b * 64) as f64 * 1e6 / SR) as i64;
                let (kind, st) = at(ts);
                s.prepare(kind, &st, ts, b == 0);
                for v in block {
                    out.push(if s.busy() {
                        let (g, w) = s.run(*v);
                        [v[0] * g + w[0], v[1] * g + w[1]]
                    } else {
                        *v
                    });
                }
                s.settle();
                if !s.busy() && idle_at.is_none() && b > 0 {
                    idle_at = Some((b + 1) * 64);
                }
            }
            // It keeps the 1-beat time, and dies away at the middle's
            // feedback (0.3; this click loses its top through the filter
            // in the loop too), much faster than all the way (see above).
            let r: Vec<f32> = (1..5).map(|n| peak_near(&out, n * 24_000, 50).1).collect();
            assert!((r[0] - ECHO_SEND).abs() < 1e-3, "{name}: {r:?}");
            for (n, w) in r.windows(2).enumerate() {
                let ratio = w[1] / w[0];
                assert!((0.15..0.3).contains(&ratio), "{name}: {r:?}");
                // Nothing between the repeats louder than them.
                let between = peak(&out[(n + 1) * 24_000 + 2_000..(n + 2) * 24_000 - 2_000]);
                assert!(between < w[1], "{name}: {between} between repeats");
            }
            // Gone under −120 dB within a dozen repeats, and idle then.
            let idle = idle_at.unwrap_or_else(|| panic!("{name}: never idle"));
            assert!(idle < 14 * 24_000, "{name}: idle at {idle}");
            assert!(peak(&out[idle..]) == 0.0, "{name}");
        }
    }

    /// Wash Out all the way: the track is gone at once, and its echo, 1
    /// beat on the left and ½ on the right, carries on.
    #[test]
    fn wash_out_all_the_way_leaves_only_the_echo() {
        let x = sine(48_000 * 4, 220.0, 0.5);
        for (k, beats) in [(0.0, 1.0), (1.0, 0.5)] {
            let y = steady(SweepFx::WashOut, k, &x);
            let first = (beats * 0.5 * SR) as usize;
            // Nothing until the first echo.
            assert_eq!(peak(&y[..first]), 0.0, "k {k}");
            assert!(peak(&y[first..first + 200]) > 0.0, "k {k}");
            // Then the echo carries on, at about the track's level.
            let late = rms(&y[48_000 * 3..]) / rms(&x[48_000 * 3..]);
            assert!(late > 0.5, "k {k}: {late}");
        }
        // Half way, the track at half its level, and the echo on top.
        let y = steady(SweepFx::WashOut, 0.25, &x);
        let (t, _) = turn(0.25);
        let before = rms(&y[2_000..20_000]) / rms(&x[2_000..20_000]);
        assert!((before - (1.0 - t as f64)).abs() < 0.01, "{before}");
    }

    /// Echo and Wash Out stay well behaved on loud noise: the echo all the
    /// way makes the channel about 2 dB louder; Wash Out all the way, about
    /// as loud as the track.
    #[test]
    fn echoes_keep_their_levels_modest() {
        let x = noise(48_000 * 20, 3);
        let tail = 48_000 * 10;
        let db = |y: &[[f32; 2]]| 20.0 * (rms(&y[tail..]) / rms(&x[tail..])).log10();
        for k in [0.0, 1.0] {
            let echo = db(&steady(SweepFx::Echo, k, &x));
            assert!((1.5..3.0).contains(&echo), "echo at {k}: {echo:+.2} dB");
            let wash = db(&steady(SweepFx::WashOut, k, &x));
            assert!(
                (-2.0..0.5).contains(&wash),
                "wash out at {k}: {wash:+.2} dB"
            );
        }
    }

    /// One-pole low-pass of `x` at `hz`.
    fn lowpass(x: &[[f32; 2]], hz: f64) -> Vec<[f32; 2]> {
        let k = (1.0 - (-2.0 * std::f64::consts::PI * hz / SR).exp()) as f32;
        let mut s = 0.0f32;
        x.iter()
            .map(|f| {
                s += (f[0] - s) * k;
                [s, s]
            })
            .collect()
    }

    /// Noise: pink to the left, white to the right, at −14 dBFS RMS all the
    /// way (white peaks at Mixxx's 0.35), rising as the turn squared.
    #[test]
    fn noise_is_pink_to_the_left_and_white_to_the_right() {
        let quiet = vec![[0.0f32; 2]; 48_000 * 10];
        let from = 48_000;
        let (pink, white) = (
            steady(SweepFx::Noise, 0.0, &quiet),
            steady(SweepFx::Noise, 1.0, &quiet),
        );
        for (name, y) in [("pink", &pink), ("white", &white)] {
            let level = rms(&y[from..]);
            assert!((level - NOISE_RMS as f64).abs() < 0.005, "{name}: {level}");
            // Both channels, and not the same noise in each.
            let r = (y[from..].iter().map(|f| (f[1] as f64).powi(2)).sum::<f64>()
                / (y.len() - from) as f64)
                .sqrt();
            assert!((r - level).abs() < 0.005);
            assert!(y[from..from + 100].iter().any(|f| f[0] != f[1]));
        }
        assert!(peak(&white[from..]) <= 0.347);
        // Pink has far more of its sound low down than white.
        let low = |y: &[[f32; 2]]| rms(&lowpass(&y[from..], 200.0)) / rms(&y[from..]);
        assert!(
            low(&pink) > 3.0 * low(&white),
            "{} {}",
            low(&pink),
            low(&white)
        );
        // Half way, a quarter of the level.
        let k = 0.25;
        let (t, _) = turn(k);
        let half = rms(&steady(SweepFx::Noise, k, &quiet)[from..]);
        assert!(
            (half / (NOISE_RMS * t * t) as f64 - 1.0).abs() < 0.03,
            "{half}"
        );
        // Added to the track, not instead of it.
        let x = sine(48_000 * 2, 220.0, 0.5);
        let y = steady(SweepFx::Noise, 1.0, &x);
        let diff: Vec<[f32; 2]> = y
            .iter()
            .zip(&x)
            .map(|(a, b)| [a[0] - b[0], a[1] - b[1]])
            .collect();
        assert!((rms(&diff[from..]) - NOISE_RMS as f64).abs() < 0.01);
    }

    #[test]
    fn noise_only_while_the_deck_plays() {
        let quiet = vec![[0.0f32; 2]; 48_000];
        let mut s = Sweep::new(SR, 0);
        let paused = DeckState {
            playing: false,
            ..deck(Some(120.0), 1.0)
        };
        let y = render(&mut s, 0, &quiet, |_| (Some(SweepFx::Noise), paused));
        assert_eq!(peak(&y), 0.0);
        assert!(!s.busy());
        // Stopping fades it out, without a step.
        let mut s = Sweep::new(SR, 0);
        let y = render(&mut s, 0, &quiet, |t| {
            let st = deck(Some(120.0), 1.0);
            let playing = t < 500_000;
            (Some(SweepFx::Noise), DeckState { playing, ..st })
        });
        assert!(rms(&y[20_000..24_000]) > 0.15);
        let after = 24_000 + 64;
        assert!(rms(&y[after..after + 64]) > 0.05, "it fades, not cut");
        assert_eq!(peak(&y[after + 9_600..]), 0.0);
        assert!(!s.busy());
    }

    /// The noise is the same wherever it's played: two lanes that started
    /// at different times play the same samples at the same moment.
    #[test]
    fn noise_is_the_same_in_every_lane() {
        let quiet = vec![[0.0f32; 2]; 48_000];
        let at = |_| (Some(SweepFx::Noise), deck(Some(120.0), 1.0));
        let mut a = Sweep::new(SR, 2);
        let early = render(&mut a, 0, &quiet, at);
        // 300 blocks later (400 ms, exactly 19 200 frames).
        let mut b = Sweep::new(SR, 2);
        let late = render(&mut b, 400_000, &quiet[19_200..], at);
        assert_eq!(&early[19_200..], &late[..]);
        // Each deck its own noise.
        let mut c = Sweep::new(SR, 3);
        let other = render(&mut c, 0, &quiet, at);
        assert_ne!(other, early);
    }

    /// Whatever the knob and the choice do, nothing clicks: the sound only
    /// ever moves as fast as the sine it's made of.
    #[test]
    fn nothing_clicks() {
        let hz = 110.0;
        let x = sine(48_000 * 6, hz, 0.5);
        let w = 2.0 * std::f64::consts::PI * hz / SR;
        // Knob jumps, sweeps and new choices, each at a block's start.
        let at = |t: i64| {
            let s = t as f64 / 1e6;
            let (kind, k) = match s {
                s if s < 0.5 => (SweepFx::Echo, 0.5),
                s if s < 1.0 => (SweepFx::Echo, 0.5 + (s - 0.5) as f32),
                s if s < 1.5 => (SweepFx::Echo, 0.0),
                s if s < 2.0 => (SweepFx::WashOut, 0.0),
                s if s < 2.5 => (SweepFx::WashOut, 1.0),
                s if s < 3.0 => (SweepFx::Echo, 1.0),
                s if s < 3.5 => (SweepFx::WashOut, 0.5),
                _ => (SweepFx::Filter, 0.5),
            };
            (Some(kind), deck(Some(120.0), k))
        };
        let mut s = Sweep::new(SR, 0);
        let y = render(&mut s, 0, &x, at);
        let period = (SR / hz) as usize;
        for i in 1..y.len() {
            let from = i.saturating_sub(period);
            let local = peak(&y[from..(i + period).min(y.len())]) as f64;
            let step = (y[i][0] - y[i - 1][0]).abs() as f64;
            assert!(
                step <= 1.1 * w * local + 1e-4,
                "click at {i}: {step} (local {local})"
            );
        }
    }

    /// A minute of silence with the knobs turned: the echoes' feedback
    /// leaves no denormals (they can make the CPU crawl), and no NaN.
    #[test]
    fn a_minute_of_silence_leaves_no_denormals() {
        let mut x = noise(48_000, 5);
        x.extend(vec![[0.0f32; 2]; 48_000 * 60]);
        for (kind, k) in [(SweepFx::Echo, 1.0), (SweepFx::WashOut, 0.0)] {
            let mut s = Sweep::new(SR, 0);
            render(&mut s, 0, &x, |_| (Some(kind), deck(Some(120.0), k)));
            assert!(s.busy());
            for line in [&s.echo.line, &s.wash.line] {
                for v in line.state() {
                    assert!(
                        v.is_finite() && (*v == 0.0 || v.abs() > 1e-30),
                        "{kind:?}: {v}"
                    );
                }
            }
        }
    }
}
