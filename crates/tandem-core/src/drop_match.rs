//! The Drop Matcher: when to start one track so that a moment of it (a
//! drop, say) plays at exactly the same time as a moment of the track
//! that's playing.
//!
//! Everything is counted in beats on each deck's own beatgrid, so the
//! answer holds at any tempo as long as the incoming deck is beat-matched.
//! The lead-in is the same number of beats on both decks, except where SYNC
//! would pair them in half or double time: then the incoming deck's beats
//! count double or half, as SYNC would count them (see [`ratio`]).
//!
//! A pure function of the two decks' state ([`plan`]); the window that
//! shows it is `ui_drop_match.rs` in the app.

use crate::grid::{BeatGrid, BEATS_PER_BAR};
use crate::model::{DeckState, RoomState, DECKS};
use serde::{Deserialize, Serialize};

/// How far before the moment the incoming track starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lead {
    /// From the incoming deck's CUE point.
    #[default]
    Cue,
    /// This many bars of the playing track.
    Bars(u32),
}

/// The bar lengths offered.
pub const LEAD_BARS: [u32; 4] = [8, 16, 32, 64];

/// Why there's nothing to count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    /// The playing deck (`false`) or the incoming one (`true`) has no
    /// beatgrid.
    NoGrid { incoming: bool },
    /// The incoming deck's CUE point is at or after its moment: there's no
    /// lead-in from it.
    CueAfter,
}

/// Why the lead-in is shorter than asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Short {
    /// The incoming track hasn't that much before its moment: it starts
    /// from its first beat (in one-track mode, so does the only track).
    Incoming,
    /// The playing track hasn't that much before its moment: both start
    /// together, the playing one from its very beginning.
    Playing,
}

/// One deck's part: its state and the chosen moment, as a beat count on
/// its grid (see [`BeatGrid::beat_at`]).
#[derive(Clone, Copy, Debug)]
pub struct Side<'a> {
    pub deck: &'a DeckState,
    pub moment: f64,
}

/// What [`plan`] works out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// SYNC's half/double choice: the incoming deck counts `1 / k` of its
    /// beats for each of the playing deck's (0.5: half time, 2: double).
    /// 1 in one-track mode.
    pub k: f64,
    /// The lead-in in beats of the playing track (of the only track, in
    /// one-track mode).
    pub lead: f64,
    /// The same in the incoming track's beats.
    pub lead_incoming: f64,
    /// Where the playing deck is when the incoming one starts (None in
    /// one-track mode).
    pub playing_start: Option<f64>,
    /// Where the incoming deck starts from.
    pub start: f64,
    /// The moments, as track positions.
    pub playing_meet: Option<f64>,
    pub meet: f64,
    /// The incoming track starts from its CUE point.
    pub from_cue: bool,
    /// Shortened, and why.
    pub short: Option<Short>,
    /// The asked-for lead-in, in the playing track's beats (when shortened).
    pub wanted: f64,
    /// The lead-in in real time at the playing deck's tempo (the only
    /// deck's, in one-track mode).
    pub lead_secs: f64,
    /// How far into the playing track the incoming one starts, in real time
    /// at its tempo.
    pub into_secs: f64,
    /// The playing deck is playing and already past `playing_start`.
    pub past: bool,
}

impl Plan {
    /// Both decks start together, the playing one from its very beginning.
    pub fn together(&self) -> bool {
        self.lead > 0.0 && self.playing_start.is_some_and(|p| p <= 1e-6)
    }
}

/// How SYNC pairs deck `b` at beat position `b_pos` with deck `a` at `a_pos`
/// (`sync_deck` and `lock_tempo` in the model): ×1, ×0.5 or ×2 on b's BPM,
/// whichever is the smallest tempo change. 0.5 means b's beats count half
/// (two of b's beats to one of a's).
pub fn ratio(a: &DeckState, a_pos: f64, b: &DeckState, b_pos: f64) -> f64 {
    let (Some(ga), Some(gb)) = (a.grid, b.grid) else {
        return 1.0;
    };
    let target = ga.bpm_at(a_pos) * a.tempo;
    let bx = gb.bpm_at(b_pos);
    [1.0, 0.5, 2.0]
        .into_iter()
        .min_by(|x, y| {
            let cx = (target / (bx * x)).ln().abs();
            let cy = (target / (bx * y)).ln().abs();
            cx.total_cmp(&cy)
        })
        .unwrap_or(1.0)
}

/// The whole beats a deck's track has: the first at or after its start and
/// the last at or before its end.
pub fn beat_range(grid: &BeatGrid, duration: f64) -> (f64, f64) {
    let lo = (grid.beat_at(0.0) - 1e-6).ceil();
    let hi = (grid.beat_at(duration.max(0.0)) + 1e-6).floor();
    (lo, hi.max(lo))
}

/// The beat nearest `pos`, within the track.
pub fn snap(grid: &BeatGrid, duration: f64, pos: f64) -> f64 {
    let (lo, hi) = beat_range(grid, duration);
    grid.beat_at(pos).round().clamp(lo, hi)
}

/// "97.1": the bar and beat at `pos`, as the decks show it.
pub fn bar_beat(grid: &BeatGrid, pos: f64) -> String {
    let (bar, beat) = grid.bar_beat_at(pos + 1e-6);
    format!("{bar}.{beat}")
}

/// "32 bars", "1 bar", "8 bars 2 beats", "3 beats": a count of beats in
/// bars, to the nearest beat.
pub fn fmt_beats(beats: f64) -> String {
    let n = beats.round().max(0.0) as i64;
    let (bars, rest) = (n / BEATS_PER_BAR, n % BEATS_PER_BAR);
    let bars_s = match bars {
        1 => "1 bar".to_string(),
        b => format!("{b} bars"),
    };
    let rest_s = match rest {
        1 => "1 beat".to_string(),
        r => format!("{r} beats"),
    };
    match (bars, rest) {
        (_, 0) => bars_s,
        (0, _) => rest_s,
        _ => format!("{bars_s} {rest_s}"),
    }
}

/// "1:01": seconds as minutes and seconds.
pub fn fmt_secs(s: f64) -> String {
    let s = s.max(0.0).round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The decks the matcher starts on: (playing, coming in). Playing is the
/// sync master if it has a track, otherwise a deck that's playing,
/// otherwise the first deck with a track. Coming in is another deck with a
/// track, the one across the crossfader first (A and B, C and D), as
/// [`RoomState::mix_partner`] looks. With one track only: (None, its deck).
/// None with no track at all.
pub fn pick_decks(room: &RoomState) -> Option<(Option<usize>, usize)> {
    let has = |d: usize| room.decks[d].track.is_some();
    let playing = room
        .master
        .map(usize::from)
        .filter(|&m| m < DECKS && has(m))
        .or_else(|| (0..DECKS).find(|&d| has(d) && room.decks[d].playing))
        .or_else(|| (0..DECKS).find(|&d| has(d)))?;
    let partner = playing ^ 1;
    let incoming = std::iter::once(partner)
        .chain((0..DECKS).filter(|&d| d != playing && d != partner))
        .find(|&d| has(d));
    Some(match incoming {
        Some(i) => (Some(playing), i),
        None => (None, playing),
    })
}

/// When to start `incoming` so its moment plays together with `playing`'s
/// (None: one track only, which then starts `lead` before its moment).
/// `now` is the shared time, to tell whether the playing deck is already
/// past the start.
pub fn plan(playing: Option<Side>, incoming: Side, lead: Lead, now: i64) -> Result<Plan, Problem> {
    let b = incoming.deck;
    let gb = b.grid.ok_or(Problem::NoGrid { incoming: true })?;
    let ga = match playing {
        Some(p) => Some(p.deck.grid.ok_or(Problem::NoGrid { incoming: false })?),
        None => None,
    };
    let b_m = incoming.moment;
    let meet = gb.pos_at_beat(b_m).clamp(0.0, b.duration.max(0.0));
    let playing_meet = playing
        .zip(ga)
        .map(|(p, g)| g.pos_at_beat(p.moment).clamp(0.0, p.deck.duration.max(0.0)));
    let k = match playing {
        Some(p) => ratio(p.deck, playing_meet.unwrap_or(0.0), b, meet),
        None => 1.0,
    };
    let from_cue = lead == Lead::Cue;
    // Asked for, in the playing track's beats.
    let wanted = match lead {
        Lead::Cue => {
            if b.cue_point >= meet - 1e-3 {
                return Err(Problem::CueAfter);
            }
            (b_m - gb.beat_at(b.cue_point)) * k
        }
        Lead::Bars(n) => (n as i64 * BEATS_PER_BAR) as f64,
    };
    // The most each track has before its moment.
    let max_b = (b_m - gb.beat_at(0.0)).max(0.0) * k;
    let max_a = playing
        .zip(ga)
        .map(|(p, g)| (p.moment - g.beat_at(0.0)).max(0.0));
    let limit = max_a.map_or(max_b, |a| a.min(max_b));
    let (lead_a, short) = if wanted <= limit + 1e-6 {
        (wanted, None)
    } else if max_a.is_some_and(|a| a < max_b) {
        // The playing track runs out first: it starts from its very
        // beginning, with the incoming one.
        (max_a.unwrap_or(0.0), Some(Short::Playing))
    } else {
        // The incoming track runs out: whole beats on both decks, so it
        // starts on a beat of the playing one.
        let step = if k < 1.0 { (1.0 / k).round() } else { 1.0 };
        let lb = ((max_b / k + 1e-6) / step).floor() * step;
        (lb * k, Some(Short::Incoming))
    };
    let lead_a = lead_a.max(0.0);
    let lead_b = lead_a / k;
    let start = if from_cue && short.is_none() {
        b.cue_point
    } else {
        gb.pos_at_beat(b_m - lead_b).clamp(0.0, b.duration.max(0.0))
    };
    let playing_start = playing.zip(ga).map(|(p, g)| {
        if short == Some(Short::Playing) {
            0.0
        } else {
            g.pos_at_beat(p.moment - lead_a)
                .clamp(0.0, p.deck.duration.max(0.0))
        }
    });
    let (lead_secs, into_secs, past) = match (playing, playing_start, playing_meet) {
        (Some(p), Some(s), Some(m)) => {
            let tempo = p.deck.tempo.max(0.01);
            let past = p.deck.playing && p.deck.position_at(now) > s + 0.05;
            ((m - s) / tempo, s / tempo, past)
        }
        _ => {
            let tempo = b.tempo.max(0.01);
            ((meet - start) / tempo, start / tempo, false)
        }
    };
    Ok(Plan {
        k,
        lead: lead_a,
        lead_incoming: lead_b,
        playing_start,
        start,
        playing_meet,
        meet,
        from_cue: from_cue && short.is_none(),
        short,
        wanted,
        lead_secs,
        into_secs,
        past,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Marker;
    use crate::model::TrackId;

    fn deck(grid: Option<BeatGrid>, duration: f64) -> DeckState {
        DeckState {
            track: Some(TrackId([1; 32])),
            duration,
            grid,
            ..DeckState::default()
        }
    }

    /// A deck at `bpm` whose bar 1 is at `first`.
    fn at(bpm: f64, first: f64, duration: f64) -> DeckState {
        deck(BeatGrid::new(first, bpm), duration)
    }

    /// The beat count of bar.beat `bar`.1 (bars from 1).
    fn bar(n: i64) -> f64 {
        ((n - 1) * 4) as f64
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn plain_case_counts_the_same_beats_on_both_decks() {
        // A at 126 BPM, bar 1 at 0.1 s; B at 128, bar 1 at 0.2 s. Meet at
        // A 97.1 and B 33.1, 32 bars before.
        let a = at(126.0, 0.1, 400.0);
        let b = at(128.0, 0.2, 300.0);
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(97),
            }),
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert_eq!(p.k, 1.0);
        assert_eq!(p.short, None);
        assert!(close(p.lead, 128.0) && close(p.lead_incoming, 128.0));
        let ga = a.grid.unwrap();
        let gb = b.grid.unwrap();
        assert_eq!(bar_beat(&ga, p.playing_start.unwrap()), "65.1");
        assert_eq!(bar_beat(&gb, p.start), "1.1");
        assert!(close(p.start, 0.2));
        // 32 bars of 126 BPM: 60.95 s, "1:01".
        assert!(close(p.lead_secs, 128.0 * 60.0 / 126.0));
        assert_eq!(fmt_secs(p.lead_secs), "1:01");
        assert_eq!(fmt_secs(p.into_secs), "2:02");
        assert_eq!(fmt_beats(p.lead), "32 bars");
        // At another tempo on A the beats are the same; the times follow it.
        let mut fast = a;
        fast.tempo = 1.05;
        let q = plan(
            Some(Side {
                deck: &fast,
                moment: bar(97),
            }),
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert!(close(q.playing_start.unwrap(), p.playing_start.unwrap()));
        assert!(close(q.lead_secs, p.lead_secs / 1.05));
    }

    #[test]
    fn from_the_cue_point() {
        let a = at(126.0, 0.0, 400.0);
        let mut b = at(128.0, 0.0, 300.0);
        // B's CUE on 9.1: 24 bars before its 33.1.
        b.cue_point = b.grid.unwrap().pos_at_beat(bar(9));
        let side_a = Side {
            deck: &a,
            moment: bar(97),
        };
        let p = plan(
            Some(side_a),
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Cue,
            0,
        )
        .unwrap();
        assert!(p.from_cue && p.start == b.cue_point);
        assert!(close(p.lead, 96.0));
        assert_eq!(bar_beat(&a.grid.unwrap(), p.playing_start.unwrap()), "73.1");
        // A CUE point at or after the moment: no lead-in from it.
        b.cue_point = b.grid.unwrap().pos_at_beat(bar(33));
        let err = plan(
            Some(side_a),
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Cue,
            0,
        );
        assert_eq!(err, Err(Problem::CueAfter));
    }

    #[test]
    fn half_and_double_time_count_as_sync_pairs_them() {
        // A at 87, B at 174: SYNC plays B at its own tempo, two of its beats
        // to one of A's. 16 bars of A are 32 bars of B.
        let a = at(87.0, 0.0, 600.0);
        let b = at(174.0, 0.0, 300.0);
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(41),
            }),
            Side {
                deck: &b,
                moment: bar(65),
            },
            Lead::Bars(16),
            0,
        )
        .unwrap();
        assert_eq!(p.k, 0.5);
        assert!(close(p.lead, 64.0) && close(p.lead_incoming, 128.0));
        assert_eq!(bar_beat(&b.grid.unwrap(), p.start), "33.1");
        assert_eq!(bar_beat(&a.grid.unwrap(), p.playing_start.unwrap()), "25.1");
        // The other way round: B at 64 against A at 128 counts B's beats
        // double: 16 bars of A are 8 of B.
        let a = at(128.0, 0.0, 600.0);
        let b = at(64.0, 0.0, 600.0);
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(41),
            }),
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Bars(16),
            0,
        )
        .unwrap();
        assert_eq!(p.k, 2.0);
        assert!(close(p.lead_incoming, 32.0));
        assert_eq!(bar_beat(&b.grid.unwrap(), p.start), "25.1");
        // 128 against 126 stays ×1.
        assert_eq!(
            ratio(&at(126.0, 0.0, 9.0), 1.0, &at(128.0, 0.0, 9.0), 1.0),
            1.0
        );
    }

    #[test]
    fn a_track_with_a_tempo_change_is_counted_in_its_own_beats() {
        // B: 120 BPM for 16 bars (32 s), then 128 BPM from 32 s (bar 17).
        let gb = BeatGrid::from_markers(
            &[
                Marker {
                    pos: 0.0,
                    bpm: 120.0,
                },
                Marker {
                    pos: 32.0,
                    bpm: 128.0,
                },
            ],
            true,
        )
        .unwrap();
        let b = deck(Some(gb), 300.0);
        let a = at(124.0, 0.0, 400.0);
        // Meet at B 25.1 (8 bars into the 128 section), 16 bars before:
        // B starts on 9.1, half way through its 120 section.
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(81),
            }),
            Side {
                deck: &b,
                moment: bar(25),
            },
            Lead::Bars(16),
            0,
        )
        .unwrap();
        assert_eq!(p.k, 1.0);
        assert!(close(p.start, 16.0));
        assert_eq!(bar_beat(&gb, p.start), "9.1");
        assert!(close(p.meet, 32.0 + 32.0 * 60.0 / 128.0));
        // A counts 64 beats of its own, whatever B's tempo does.
        assert_eq!(bar_beat(&a.grid.unwrap(), p.playing_start.unwrap()), "65.1");
    }

    #[test]
    fn shortened_when_the_incoming_track_runs_out() {
        // B's first beat is 0.3 s in, so its 17.1 has 16 bars and a bit.
        let a = at(126.0, 0.0, 400.0);
        let b = at(128.0, 0.3, 300.0);
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(97),
            }),
            Side {
                deck: &b,
                moment: bar(17),
            },
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert_eq!(p.short, Some(Short::Incoming));
        assert!(close(p.wanted, 128.0));
        // Whole beats: B starts on its first beat (the one before 1.1 is
        // before the track).
        assert!(close(p.lead, 64.0));
        assert_eq!(bar_beat(&b.grid.unwrap(), p.start), "1.1");
        assert_eq!(bar_beat(&a.grid.unwrap(), p.playing_start.unwrap()), "81.1");
        assert!(!p.together());
        // In half time the lead-in stays whole beats on A too.
        let a = at(87.0, 0.0, 600.0);
        let b = at(174.0, 0.0, 300.0);
        let gb = b.grid.unwrap();
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(41),
            }),
            Side {
                deck: &b,
                // 9 bars and 3 beats before it: 39 of B's beats.
                moment: bar(10) + 3.0,
            },
            Lead::Bars(16),
            0,
        )
        .unwrap();
        assert_eq!(p.short, Some(Short::Incoming));
        assert!(close(p.lead_incoming, 38.0) && close(p.lead, 19.0));
        assert_eq!(bar_beat(&gb, p.start), "1.2");
    }

    #[test]
    fn shortened_when_the_playing_track_runs_out() {
        // A's 9.1 has 8 bars before it (and 0.25 s before its first beat).
        let a = at(120.0, 0.25, 400.0);
        let b = at(128.0, 0.0, 300.0);
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(9),
            }),
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Bars(16),
            0,
        )
        .unwrap();
        assert_eq!(p.short, Some(Short::Playing));
        assert!(p.together());
        assert_eq!(p.playing_start, Some(0.0));
        // 32 beats and the half beat before A's first.
        assert!(close(p.lead, 32.5));
        assert_eq!(fmt_beats(p.lead), "8 bars 1 beat");
        assert!(close(p.start, b.grid.unwrap().pos_at_beat(bar(33) - 32.5)));
        assert_eq!(bar_beat(&b.grid.unwrap(), p.start), "24.4");
        // Both short: the one with less wins.
        let b = at(128.0, 0.0, 300.0);
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(9),
            }),
            Side {
                deck: &b,
                moment: bar(5),
            },
            Lead::Bars(16),
            0,
        )
        .unwrap();
        assert_eq!(p.short, Some(Short::Incoming));
        assert!(close(p.lead, 16.0));
    }

    #[test]
    fn a_playing_deck_already_past_the_start_says_so() {
        let mut a = at(120.0, 0.0, 400.0);
        a.playing = true;
        a.anchor_pos = 200.0;
        let b = at(120.0, 0.0, 300.0);
        let side_b = Side {
            deck: &b,
            moment: bar(33),
        };
        // A's 65.1 is at 128 s; A is at 200 s.
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(97),
            }),
            side_b,
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert!(p.past);
        a.playing = false;
        let p = plan(
            Some(Side {
                deck: &a,
                moment: bar(97),
            }),
            side_b,
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert!(!p.past);
    }

    #[test]
    fn one_track_only() {
        let b = at(126.0, 0.0, 300.0);
        let gb = b.grid.unwrap();
        let p = plan(
            None,
            Side {
                deck: &b,
                moment: bar(33),
            },
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert_eq!(p.playing_start, None);
        assert_eq!(bar_beat(&gb, p.start), "1.1");
        assert_eq!(fmt_secs(p.lead_secs), "1:01");
        // Not that much before: from its first beat.
        let p = plan(
            None,
            Side {
                deck: &b,
                moment: bar(17),
            },
            Lead::Bars(32),
            0,
        )
        .unwrap();
        assert_eq!(p.short, Some(Short::Incoming));
        assert!(close(p.lead, 64.0));
    }

    #[test]
    fn no_beatgrid_nothing_to_count() {
        let a = deck(None, 300.0);
        let b = at(128.0, 0.0, 300.0);
        let r = plan(
            Some(Side {
                deck: &a,
                moment: 0.0,
            }),
            Side {
                deck: &b,
                moment: 8.0,
            },
            Lead::Bars(8),
            0,
        );
        assert_eq!(r, Err(Problem::NoGrid { incoming: false }));
        let r = plan(
            Some(Side {
                deck: &b,
                moment: 8.0,
            }),
            Side {
                deck: &a,
                moment: 0.0,
            },
            Lead::Bars(8),
            0,
        );
        assert_eq!(r, Err(Problem::NoGrid { incoming: true }));
    }

    #[test]
    fn picks_the_master_then_its_partner() {
        let mut room = RoomState::default();
        assert_eq!(pick_decks(&room), None);
        let track = Some(TrackId([2; 32]));
        room.decks[2].track = track;
        assert_eq!(pick_decks(&room), Some((None, 2)));
        room.decks[0].track = track;
        room.decks[3].track = track;
        // Nothing playing: the first deck with a track, and its partner
        // across the crossfader comes first only if it has a track.
        assert_eq!(pick_decks(&room), Some((Some(0), 2)));
        room.decks[3].playing = true;
        assert_eq!(pick_decks(&room), Some((Some(3), 2)));
        room.master = Some(0);
        room.decks[1].track = track;
        assert_eq!(pick_decks(&room), Some((Some(0), 1)));
        // A master with no track doesn't count.
        room.decks[0].track = None;
        assert_eq!(pick_decks(&room), Some((Some(3), 2)));
    }

    #[test]
    fn snapping_and_labels() {
        let g = BeatGrid::new(0.3, 120.0).unwrap();
        // The track's first whole beat is beat 0 (at 0.3 s); -1 is before it.
        assert_eq!(beat_range(&g, 10.0), (0.0, 19.0));
        assert_eq!(snap(&g, 10.0, 0.0), 0.0);
        assert_eq!(snap(&g, 10.0, 2.4), 4.0);
        assert_eq!(snap(&g, 10.0, 99.0), 19.0);
        assert_eq!(bar_beat(&g, g.pos_at_beat(4.0)), "2.1");
        assert_eq!(bar_beat(&g, g.pos_at_beat(-1.0)), "-1.4");
        assert_eq!(fmt_beats(4.0), "1 bar");
        assert_eq!(fmt_beats(3.0), "3 beats");
        assert_eq!(fmt_beats(9.0), "2 bars 1 beat");
        assert_eq!(fmt_secs(61.0), "1:01");
    }
}
