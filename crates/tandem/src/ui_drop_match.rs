//! The Drop Matcher window: pick a moment on each of two decks (two drops,
//! say), and it says when to start the incoming one so they play together,
//! and offers to mark it with hot cues. A floating window, so the decks
//! stay usable behind it. The counting is `tandem_core::drop_match`.

use crate::app::TandemApp;
use crate::ui_decks::{AMBER, DECK_COLORS, GREEN, HOT_CUE_COLORS};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke,
};
use tandem_core::drop_match::{self as dm, Lead, Plan, Problem, Short, Side, LEAD_BARS};
use tandem_core::grid::BeatGrid;
use tandem_core::model::{Action, DeckState, TrackId, DECKS, HOT_CUES};
use tandem_core::session::{deck_letter, DeckView, SessionView};

/// A hot cue already this close to where one would go is "already there".
const SAME_POS: f64 = 0.005;
const CONTENT_W: f32 = 600.0;
const PAD: egui::Vec2 = vec2(20.0, 18.0);

/// The mark rows, in order.
const START_PLAYING: usize = 0;
const START_INCOMING: usize = 1;
const MEET_PLAYING: usize = 2;
const MEET_INCOMING: usize = 3;
const PARK: usize = 4;

/// The window's state while it's open.
pub struct DropMatchUi {
    /// The deck that's playing (None: only one deck has a track).
    playing: Option<usize>,
    /// The deck coming in (with one track, that track's deck).
    incoming: Option<usize>,
    /// Each deck's track, and whether it had a beatgrid, as last seen.
    seen: Option<[(Option<TrackId>, bool); DECKS]>,
    /// Each deck's chosen moment, as a beat count on its grid.
    moments: [f64; DECKS],
    lead: Lead,
    /// The tick boxes: the start on each deck, the meeting point on each
    /// (one box for both), and parking.
    marks: [bool; 5],
    /// Hot cue slots the DJ picked for each mark row (None: the first
    /// empty one).
    slots: [Option<u8>; 4],
    /// `--dev-drop-match`: moments to pick once the decks are known.
    dev_moments: Option<[f64; 2]>,
    /// `--dev-drop-match place`: click **Place hot cues** once.
    pub dev_place: bool,
    /// The content's height last frame.
    content_h: f32,
}

impl Default for DropMatchUi {
    fn default() -> Self {
        Self {
            playing: None,
            incoming: None,
            seen: None,
            moments: [0.0; DECKS],
            lead: Lead::Cue,
            marks: [true, true, false, false, true],
            slots: [None; 4],
            dev_moments: None,
            dev_place: false,
            content_h: 0.0,
        }
    }
}

/// "▶ B" on the playing deck's waveforms, at the hot cue placed to start
/// the other deck. This booth only, while both tracks are on their decks
/// and the hot cue is still there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropFlag {
    pub deck: usize,
    pub track: TrackId,
    pub slot: usize,
    pub pos: f64,
    pub other: usize,
    pub other_track: TrackId,
}

impl DropFlag {
    fn holds(&self, view: &SessionView) -> bool {
        let (d, o) = (&view.decks[self.deck].state, &view.decks[self.other].state);
        d.track == Some(self.track)
            && o.track == Some(self.other_track)
            && d.hot_cues[self.slot] == Some(self.pos)
    }
}

/// One hot cue the window could place.
#[derive(Clone, Copy, Debug)]
struct Mark {
    deck: usize,
    pos: f64,
    /// A hot cue already there.
    already: Option<usize>,
    /// The slot it goes in (None: every slot is set, and none picked).
    slot: Option<usize>,
    /// Where the hot cue it replaces is.
    replaces: Option<f64>,
}

impl Mark {
    fn placeable(&self) -> bool {
        self.already.is_none() && self.slot.is_some()
    }
}

fn grid_of(st: &DeckState) -> Option<BeatGrid> {
    st.track.and(st.grid)
}

/// Deck `d`'s playhead, on the nearest beat.
fn playhead(view: &SessionView, d: usize) -> f64 {
    let st = &view.decks[d].state;
    grid_of(st).map_or(0.0, |g| dm::snap(&g, st.duration, st.position_at(view.now)))
}

/// A deck's moment as a track position.
fn moment_pos(st: &DeckState, beats: f64) -> f64 {
    grid_of(st).map_or(0.0, |g| {
        g.pos_at_beat(beats).clamp(0.0, st.duration.max(0.0))
    })
}

/// "97.1" at a position on deck `st`.
fn bb(st: &DeckState, pos: f64) -> String {
    grid_of(st).map_or_else(|| "—".into(), |g| dm::bar_beat(&g, pos))
}

fn letter(d: usize) -> char {
    deck_letter(d)
}

impl DropMatchUi {
    /// `--dev-drop-match`: these moments (beat counts on the playing and
    /// the incoming deck), once both have a beatgrid, and this lead-in.
    pub fn dev(moments: [f64; 2], lead: Lead) -> Self {
        Self {
            dev_moments: Some(moments),
            lead,
            ..Self::default()
        }
    }

    /// Keep up with the decks: a track replaced, ejected or loaded picks
    /// the decks again, and a new track's moment comes from its playhead.
    fn refresh(&mut self, view: &SessionView) {
        let now: [(Option<TrackId>, bool); DECKS] = std::array::from_fn(|d| {
            let st = &view.decks[d].state;
            (st.track, grid_of(st).is_some())
        });
        let first = self.seen.is_none();
        let before = self.seen.unwrap_or([(None, false); DECKS]);
        if !first && before == now {
            return;
        }
        let changed = |d: usize| first || before[d] != now[d];
        for d in (0..DECKS).filter(|&d| changed(d)) {
            self.moments[d] = playhead(view, d);
        }
        let has = |d: usize| now[d].0.is_some();
        let roles_hold = !first
            && self.incoming.is_some_and(|d| has(d) && !changed(d))
            && self.playing.is_none_or(|d| has(d) && !changed(d))
            // One track, and now there's another to match it with.
            && (self.playing.is_some() || (0..DECKS).filter(|&d| has(d)).count() < 2);
        if !roles_hold {
            match dm::pick_decks(&view.room) {
                Some((p, i)) => {
                    self.playing = p;
                    self.incoming = Some(i);
                }
                None => {
                    self.playing = None;
                    self.incoming = None;
                }
            }
            self.slots = [None; 4];
        }
        self.seen = Some(now);
        if let (Some(m), Some(p), Some(i)) = (self.dev_moments, self.playing, self.incoming) {
            if now[p].1 && now[i].1 {
                self.dev_moments = None;
                self.moments[p] = m[0];
                self.moments[i] = m[1];
            }
        }
    }

    fn swap(&mut self) {
        if let (Some(p), Some(i)) = (self.playing, self.incoming) {
            self.playing = Some(i);
            self.incoming = Some(p);
            self.slots = [None; 4];
        }
    }

    /// Put deck `d` in role `incoming` (or playing); picking the deck the
    /// other role has swaps them.
    fn pick(&mut self, incoming: bool, d: usize) {
        let (mine, other) = if incoming {
            (self.incoming, self.playing)
        } else {
            (self.playing, self.incoming)
        };
        if mine == Some(d) {
            return;
        }
        if other == Some(d) {
            self.swap();
            return;
        }
        if incoming {
            self.incoming = Some(d);
        } else {
            self.playing = Some(d);
        }
        self.slots = [None; 4];
    }
}

impl TandemApp {
    /// The top bar's **Drop match** toggle.
    pub(crate) fn drop_match_toggle(&mut self, ui: &mut egui::Ui, label: &str) {
        let open = self.ui.drop_match.is_some();
        let r = ui
            .add(egui::SelectableLabel::new(open, label))
            .on_hover_text("The Drop Matcher: pick a moment on two tracks (two drops, say) and it works out when to start the incoming one so they play together, and can mark it with hot cues.");
        if r.clicked() {
            self.ui.drop_match = if open {
                None
            } else {
                Some(DropMatchUi::default())
            };
        }
    }

    /// The flags to draw on deck `d`'s waveforms: (hot cue position, deck
    /// it starts).
    pub(crate) fn drop_flags(&self, view: &SessionView, d: usize) -> Vec<(f64, usize)> {
        self.ui
            .drop_flags
            .iter()
            .filter(|f| f.deck == d && f.holds(view))
            .map(|f| (f.pos, f.other))
            .collect()
    }

    pub(crate) fn drop_match_window(&mut self, ctx: &egui::Context, view: &SessionView) {
        self.ui.drop_flags.retain(|f| f.holds(view));
        let Some(mut st) = self.ui.drop_match.take() else {
            return;
        };
        st.refresh(view);
        let mut open = true;
        let mut close = false;
        let max_h = (ctx.screen_rect().height() - 130.0).max(200.0);
        egui::Window::new("Drop Matcher")
            .open(&mut open)
            .collapsible(false)
            // Exactly as tall as last frame's content, up to the screen, so
            // it shrinks too (one track after two); a short screen scrolls.
            .fixed_size(vec2(CONTENT_W, st.content_h.clamp(40.0, max_h)))
            .default_pos(pos2(
                ctx.screen_rect().center().x - CONTENT_W / 2.0 - 8.0,
                ctx.screen_rect().top() + 44.0,
            ))
            .show(ctx, |ui| {
                ui.set_width(CONTENT_W);
                let h = egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(CONTENT_W);
                        close = self.drop_match_body(ui, &mut st, view);
                    })
                    .content_size
                    .y;
                st.content_h = h;
            });
        if open && !close {
            self.ui.drop_match = Some(st);
        }
    }

    /// The window's content. True when **Close** was clicked.
    fn drop_match_body(
        &mut self,
        ui: &mut egui::Ui,
        st: &mut DropMatchUi,
        view: &SessionView,
    ) -> bool {
        let Some(inc) = st.incoming else {
            ui.label("Load a track onto a deck, and pick the moment to match on it.");
            return footer(ui, false).0;
        };
        let play = st.playing;
        let side = |d: usize| Side {
            deck: &view.decks[d].state,
            moment: st.moments[d],
        };
        let plan = dm::plan(play.map(side), side(inc), st.lead, view.now);
        // SYNC's half/double choice, for the deck rows and the strip (also
        // when there's nothing else to count).
        let k = match (play, &plan) {
            (_, Ok(p)) => p.k,
            (Some(p), Err(Problem::CueAfter)) => {
                let (a, b) = (&view.decks[p].state, &view.decks[inc].state);
                dm::ratio(
                    a,
                    moment_pos(a, st.moments[p]),
                    b,
                    moment_pos(b, st.moments[inc]),
                )
            }
            _ => 1.0,
        };
        self.deck_rows(ui, st, view, k);
        ui.add_space(6.0);
        let grids = play.is_none_or(|p| grid_of(&view.decks[p].state).is_some())
            && grid_of(&view.decks[inc].state).is_some();
        if grids {
            strip(ui, st, view, plan.as_ref().ok(), k);
        }
        section(
            ui,
            "1",
            if play.is_some() {
                "These two moments play together"
            } else {
                "The moment to come in on"
            },
        );
        for d in play.into_iter().chain([inc]) {
            moment_row(ui, st, view, d);
        }
        section(ui, "2", &format!("Deck {} comes in", letter(inc)));
        lead_row(ui, st, inc);
        result_box(ui, st, view, &plan);
        let marks = marks(st, view, &plan);
        if let Ok(p) = &plan {
            section(ui, "3", "Mark it");
            self.mark_rows(ui, st, view, p, &marks);
        }
        let can_place = plan.is_ok() && !actions(st, view, &plan, &marks).0.is_empty();
        let (close, mut place) = footer(ui, can_place);
        if st.dev_place && st.dev_moments.is_none() && can_place {
            st.dev_place = false;
            place = true;
        }
        if place {
            self.place(st, view, &plan, &marks);
        }
        close
    }

    fn deck_rows(&mut self, ui: &mut egui::Ui, st: &mut DropMatchUi, view: &SessionView, k: f64) {
        let with_track: Vec<usize> = (0..DECKS)
            .filter(|&d| view.decks[d].state.track.is_some())
            .collect();
        let pickable = with_track.len() > 2;
        let two = st.playing.is_some();
        let roles: Vec<(bool, usize)> = st
            .playing
            .map(|p| (false, p))
            .into_iter()
            .chain(st.incoming.map(|i| (true, i)))
            .collect();
        let mut swap = false;
        let mut picked = None;
        ui.horizontal(|ui| {
            let w = ui.available_width() - if two { 78.0 } else { 0.0 };
            ui.vertical(|ui| {
                ui.set_width(w);
                for &(incoming, d) in &roles {
                    ui.allocate_ui_with_layout(
                        vec2(w, 20.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let r = chip(ui, d, pickable);
                            if pickable {
                                let id = ui.make_persistent_id(("dm-pick", incoming));
                                let r = r.on_hover_text("Pick another deck");
                                if r.clicked() {
                                    ui.memory_mut(|m| m.toggle_popup(id));
                                }
                                egui::popup_below_widget(
                                    ui,
                                    id,
                                    &r,
                                    egui::PopupCloseBehavior::CloseOnClickOutside,
                                    |ui| {
                                        ui.set_min_width(220.0);
                                        for &o in &with_track {
                                            let (title, _) = names(&view.decks[o]);
                                            let text =
                                                RichText::new(format!("{}  {}", letter(o), title))
                                                    .color(DECK_COLORS[o]);
                                            if ui.selectable_label(o == d, text).clicked() {
                                                picked = Some((incoming, o));
                                                ui.memory_mut(|m| m.close_popup());
                                            }
                                        }
                                    },
                                );
                            }
                            let role = match (two, incoming) {
                                (false, _) => "",
                                (true, false) => "playing",
                                (true, true) => "coming in",
                            };
                            if two {
                                ui.add_sized(
                                    vec2(62.0, 18.0),
                                    egui::Label::new(RichText::new(role).small().weak()),
                                );
                            }
                            let dv = &view.decks[d];
                            let bpm = deck_bpm(view, st, d, incoming && two, k, st.playing);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(bpm).monospace());
                                let (title, artist) = names(dv);
                                let mut job = egui::text::LayoutJob::default();
                                let style = ui.style();
                                RichText::new(title)
                                    .strong()
                                    .color(Color32::WHITE)
                                    .append_to(
                                        &mut job,
                                        style,
                                        egui::FontSelection::Default,
                                        Align::Center,
                                    );
                                RichText::new(format!("   {artist}")).weak().append_to(
                                    &mut job,
                                    style,
                                    egui::FontSelection::Default,
                                    Align::Center,
                                );
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(egui::Label::new(job).truncate());
                                });
                            });
                        },
                    );
                }
            });
            if two {
                let r = ui
                    .add_sized(vec2(70.0, 40.0), egui::Button::new("↔ Swap"))
                    .on_hover_text("Swap which deck is playing and which comes in");
                swap = r.clicked();
            }
        });
        if two && k != 1.0 {
            if let Some(i) = st.incoming {
                let how = if k < 1.0 { "half" } else { "double" };
                ui.label(
                    RichText::new(format!(
                        "{} counted in {how} time, as SYNC pairs it with {}.",
                        letter(i),
                        letter(st.playing.unwrap_or(0))
                    ))
                    .small()
                    .weak(),
                );
            }
        }
        if swap {
            st.swap();
        }
        if let Some((incoming, d)) = picked {
            st.pick(incoming, d);
        }
    }

    fn mark_rows(
        &mut self,
        ui: &mut egui::Ui,
        st: &mut DropMatchUi,
        view: &SessionView,
        p: &Plan,
        marks: &[Option<Mark>; 4],
    ) {
        let Some(inc) = st.incoming else { return };
        let li = letter(inc);
        // The start on the playing deck, then on the incoming one (in
        // one-track mode, the only one).
        if let (Some(m), Some(pl)) = (marks[START_PLAYING], st.playing) {
            let at = bb(&view.decks[pl].state, m.pos);
            let note = format!("start {li} here");
            mark_row(ui, st, view, START_PLAYING, &m, &at, &note);
        }
        if let Some(m) = marks[START_INCOMING] {
            let at = bb(&view.decks[inc].state, m.pos);
            let note = format!("{li} starts from here");
            if p.from_cue {
                disabled_row(
                    ui,
                    &format!("{li} starts from its CUE point ({at}): nothing to place"),
                );
            } else {
                mark_row(ui, st, view, START_INCOMING, &m, &at, &note);
            }
        }
        if let (Some(a), Some(b), Some(pl)) =
            (marks[MEET_PLAYING], marks[MEET_INCOMING], st.playing)
        {
            meet_row(ui, st, view, pl, inc, &a, &b);
        }
        // Parking.
        let dst = &view.decks[inc].state;
        let at = bb(dst, p.start);
        let playing = dst.playing;
        ui.horizontal(|ui| {
            let mut on = st.marks[PARK] && !playing;
            let text = if playing {
                format!("Park {li} at its start: {li} is playing, so it isn't moved")
            } else {
                format!("Park {li} at its start ({at}), paused, ready for PLAY")
            };
            let r = ui.add_enabled(!playing, egui::Checkbox::new(&mut on, text));
            if r.changed() {
                st.marks[PARK] = on;
            }
        });
    }

    /// Place the ticked hot cues, park the incoming deck, and say so.
    fn place(
        &mut self,
        st: &mut DropMatchUi,
        view: &SessionView,
        plan: &Result<Plan, Problem>,
        marks: &[Option<Mark>; 4],
    ) {
        let (acts, said) = actions(st, view, plan, marks);
        if acts.is_empty() {
            return;
        }
        // The flag on the playing deck's start hot cue.
        if let (Some(m), Some(pl), Some(inc)) = (marks[START_PLAYING], st.playing, st.incoming) {
            let placed = acts.iter().any(|a| {
                matches!(a, Action::SetHotCue { deck, slot, .. }
                    if *deck as usize == pl && Some(*slot as usize) == m.slot)
            });
            if let (true, true, Some(slot), Some(t), Some(o)) = (
                st.marks[START_PLAYING],
                placed,
                m.slot.filter(|_| m.already.is_none()),
                view.decks[pl].state.track,
                view.decks[inc].state.track,
            ) {
                let pos = m.pos.clamp(0.0, view.decks[pl].state.duration.max(0.0));
                self.ui
                    .drop_flags
                    .retain(|f| !(f.deck == pl && f.slot == slot));
                self.ui.drop_flags.push(DropFlag {
                    deck: pl,
                    track: t,
                    slot,
                    pos,
                    other: inc,
                    other_track: o,
                });
            }
        }
        self.pending.extend(acts);
        self.toast(said);
    }
}

/// What **Place hot cues** sends, and the notice saying what it did.
fn actions(
    st: &DropMatchUi,
    view: &SessionView,
    plan: &Result<Plan, Problem>,
    marks: &[Option<Mark>; 4],
) -> (Vec<Action>, String) {
    let mut acts = Vec::new();
    let mut said = Vec::new();
    let Ok(p) = plan else {
        return (acts, String::new());
    };
    let one = st.playing.is_none();
    let ticked = |row: usize| match row {
        MEET_PLAYING | MEET_INCOMING => st.marks[2],
        // In one-track mode the start's box is the playing row's.
        START_INCOMING if one => st.marks[START_PLAYING],
        r => st.marks[r],
    };
    for (row, m) in marks.iter().enumerate() {
        let Some(m) = m else { continue };
        if !ticked(row) || !m.placeable() || (row == START_INCOMING && p.from_cue) {
            continue;
        }
        let dst = &view.decks[m.deck].state;
        let (Some(track), Some(slot)) = (dst.track, m.slot) else {
            continue;
        };
        acts.push(Action::SetHotCue {
            deck: m.deck as u8,
            track,
            slot: slot as u8,
            pos: m.pos,
        });
        let first = if said.is_empty() {
            "Hot cue"
        } else {
            "hot cue"
        };
        said.push(format!(
            "{first} {} on {} at {}",
            slot + 1,
            letter(m.deck),
            bb(dst, m.pos)
        ));
    }
    if let Some(inc) = st.incoming {
        let dst = &view.decks[inc].state;
        let there = (dst.position_at(view.now) - p.start).abs() < 0.001;
        if st.marks[PARK] && !dst.playing && !there {
            acts.push(Action::Seek {
                deck: inc as u8,
                pos: p.start,
            });
            let first = if said.is_empty() { "Deck" } else { "deck" };
            said.push(format!(
                "{first} {} parked at {}",
                letter(inc),
                bb(dst, p.start)
            ));
        }
    }
    (acts, said.join(" · "))
}

/// The hot cues the window could place: the start on each deck and the
/// meeting point on each (rows in the `START_*`/`MEET_*` order), with their
/// slots. Each takes the first empty slot not taken by a row before it on
/// the same deck, unless the DJ picked one.
fn marks(st: &DropMatchUi, view: &SessionView, plan: &Result<Plan, Problem>) -> [Option<Mark>; 4] {
    let mut out = [None; 4];
    let (Ok(p), Some(inc)) = (plan, st.incoming) else {
        return out;
    };
    let targets: [Option<(usize, f64)>; 4] = [
        st.playing.zip(p.playing_start),
        Some((inc, p.start)),
        st.playing.zip(p.playing_meet),
        st.playing.map(|_| (inc, p.meet)),
    ];
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for (row, t) in targets.iter().enumerate() {
        let Some((deck, pos)) = *t else { continue };
        let cues = &view.decks[deck].state.hot_cues;
        let already = (0..HOT_CUES).find(|&s| cues[s].is_some_and(|h| (h - pos).abs() < SAME_POS));
        let slot = match already {
            Some(_) => None,
            None => st.slots[row].map(usize::from).or_else(|| {
                (0..HOT_CUES).find(|&s| cues[s].is_none() && !taken.contains(&(deck, s)))
            }),
        };
        if let Some(s) = slot {
            taken.push((deck, s));
        }
        out[row] = Some(Mark {
            deck,
            pos,
            already,
            slot,
            replaces: slot.and_then(|s| cues[s]),
        });
    }
    out
}

// ---------------------------------------------------------------- pieces

fn names(dv: &DeckView) -> (String, String) {
    match &dv.meta {
        Some(m) => (m.title.clone(), m.artist.clone()),
        None => ("…".into(), String::new()),
    }
}

/// "126.00 BPM", or for the incoming deck "128.00 → 126.00 BPM".
fn deck_bpm(
    view: &SessionView,
    st: &DropMatchUi,
    d: usize,
    incoming: bool,
    k: f64,
    playing: Option<usize>,
) -> String {
    let dst = &view.decks[d].state;
    let Some(g) = grid_of(dst) else {
        return "no beatgrid".into();
    };
    let own = g.bpm_at(moment_pos(dst, st.moments[d]));
    match (incoming, playing) {
        (true, Some(p)) => {
            let pst = &view.decks[p].state;
            match grid_of(pst) {
                Some(pg) => {
                    let target = pg.bpm_at(moment_pos(pst, st.moments[p])) * pst.tempo / k;
                    format!("{own:.2} → {target:.2} BPM")
                }
                None => format!("{own:.2} BPM"),
            }
        }
        _ => format!("{:.2} BPM", own * dst.tempo),
    }
}

/// A deck's letter on its colour.
fn chip(ui: &mut egui::Ui, d: usize, clickable: bool) -> egui::Response {
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    // A picker is wider, with a small arrow drawn after the letter (the
    // font has no ▾).
    let w = if clickable { 32.0 } else { 22.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(w, 18.0), sense);
    let fill = if clickable && r.hovered() {
        DECK_COLORS[d].gamma_multiply(1.2)
    } else {
        DECK_COLORS[d]
    };
    let ink = Color32::from_gray(17);
    ui.painter().rect_filled(rect, 3.0, fill);
    let at = if clickable {
        pos2(rect.left() + 11.0, rect.center().y)
    } else {
        rect.center()
    };
    ui.painter().text(
        at,
        Align2::CENTER_CENTER,
        letter(d),
        FontId::proportional(13.0),
        ink,
    );
    if clickable {
        let c = pos2(rect.right() - 9.0, rect.center().y + 1.0);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-4.0, -2.5),
                c + vec2(4.0, -2.5),
                c + vec2(0.0, 2.5),
            ],
            ink,
            Stroke::NONE,
        ));
    }
    r
}

/// "1  THESE TWO MOMENTS PLAY TOGETHER"
fn section(ui: &mut egui::Ui, n: &str, text: &str) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(n)
                .small()
                .strong()
                .color(Color32::from_gray(200)),
        );
        ui.label(RichText::new(text.to_uppercase()).small().weak());
    });
}

/// A hot cue slot as a coloured pad.
fn pad(ui: &mut egui::Ui, slot: Option<usize>, set: bool, enabled: bool) -> egui::Response {
    let (label, fill) = match slot {
        Some(s) if set || !enabled => (
            format!("{}", s + 1),
            if enabled {
                HOT_CUE_COLORS[s].gamma_multiply(0.8)
            } else {
                Color32::from_gray(32)
            },
        ),
        Some(s) => (format!("{}", s + 1), HOT_CUE_COLORS[s].gamma_multiply(0.8)),
        None => ("?".into(), Color32::from_gray(45)),
    };
    let text = RichText::new(label).small().strong().color(if enabled {
        Color32::WHITE
    } else {
        Color32::from_gray(80)
    });
    ui.add_enabled(enabled, egui::Button::new(text).min_size(PAD).fill(fill))
}

/// One deck's moment: steppers, its hot cues, CUE and the playhead.
fn moment_row(ui: &mut egui::Ui, st: &mut DropMatchUi, view: &SessionView, d: usize) {
    let dst = view.decks[d].state;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        chip(ui, d, false);
        let Some(g) = grid_of(&dst) else {
            ui.label(
                RichText::new(format!(
                    "Deck {} has no beatgrid: set one with GRID on the deck to count its beats.",
                    letter(d)
                ))
                .color(AMBER),
            );
            return;
        };
        let (lo, hi) = dm::beat_range(&g, dst.duration);
        let mut m = st.moments[d];
        let step = |ui: &mut egui::Ui, label: &str, tip: &str| {
            ui.add(egui::Button::new(RichText::new(label).monospace()).min_size(vec2(24.0, 20.0)))
                .on_hover_text(tip)
        };
        let r = step(ui, "«", "4 bars back");
        if r.clicked() {
            m -= 16.0;
        }
        let r = step(ui, "‹", "1 bar back (right-click: 1 beat)");
        if r.clicked() {
            m -= 4.0;
        }
        if r.secondary_clicked() {
            m -= 1.0;
        }
        ui.add_sized(
            vec2(54.0, 20.0),
            egui::Label::new(
                RichText::new(dm::bar_beat(&g, moment_pos(&dst, m.clamp(lo, hi))))
                    .monospace()
                    .size(15.0)
                    .strong()
                    .color(Color32::WHITE),
            ),
        );
        let r = step(ui, "›", "1 bar on (right-click: 1 beat)");
        if r.clicked() {
            m += 4.0;
        }
        if r.secondary_clicked() {
            m += 1.0;
        }
        let r = step(ui, "»", "4 bars on");
        if r.clicked() {
            m += 16.0;
        }
        ui.separator();
        for s in 0..HOT_CUES {
            match dst.hot_cues[s] {
                Some(pos) => {
                    let r = pad(ui, Some(s), true, true).on_hover_text(format!(
                        "Hot cue {} at {}",
                        s + 1,
                        dm::bar_beat(&g, pos)
                    ));
                    if r.clicked() {
                        m = dm::snap(&g, dst.duration, pos);
                    }
                }
                None => {
                    pad(ui, Some(s), false, false)
                        .on_disabled_hover_text(format!("Hot cue {} is empty", s + 1));
                }
            }
        }
        if ui
            .button("CUE")
            .on_hover_text(format!(
                "{}'s cue point, {}",
                letter(d),
                dm::bar_beat(&g, dst.cue_point)
            ))
            .clicked()
        {
            m = dm::snap(&g, dst.duration, dst.cue_point);
        }
        if ui
            .button("playhead")
            .on_hover_text("Where the deck is now, on the nearest beat")
            .clicked()
        {
            m = playhead(view, d);
        }
        st.moments[d] = m.clamp(lo, hi);
    });
}

fn lead_row(ui: &mut egui::Ui, st: &mut DropMatchUi, inc: usize) {
    ui.horizontal(|ui| {
        if ui
            .selectable_label(st.lead == Lead::Cue, "from its CUE")
            .on_hover_text(format!("{} starts from its cue point", letter(inc)))
            .clicked()
        {
            st.lead = Lead::Cue;
        }
        for n in LEAD_BARS {
            if ui
                .selectable_label(st.lead == Lead::Bars(n), format!("{n} bars"))
                .clicked()
            {
                st.lead = Lead::Bars(n);
            }
        }
        ui.label(RichText::new("before").weak());
    });
}

/// The answer, in a box with a green edge.
fn result_box(
    ui: &mut egui::Ui,
    st: &DropMatchUi,
    view: &SessionView,
    plan: &Result<Plan, Problem>,
) {
    let Some(inc) = st.incoming else { return };
    let li = letter(inc);
    let ist = &view.decks[inc].state;
    let mono = |s: String| RichText::new(s).monospace().size(17.0).color(GREEN);
    let big = |s: &str| RichText::new(s).size(17.0).color(Color32::WHITE);
    let mut edge = GREEN;
    ui.add_space(8.0);
    let r = egui::Frame::new()
        .fill(Color32::from_gray(36))
        .corner_radius(2.0)
        .inner_margin(egui::Margin {
            left: 14,
            right: 10,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match plan {
                Err(Problem::NoGrid { incoming }) => {
                    edge = AMBER;
                    let d = if *incoming { inc } else { st.playing.unwrap_or(inc) };
                    ui.label(big(&format!("Deck {} has no beatgrid", letter(d))));
                    ui.label(format!(
                        "Nothing can be counted without one. Set it with GRID on deck {}.",
                        letter(d)
                    ));
                }
                Err(Problem::CueAfter) => {
                    edge = AMBER;
                    let at = bb(ist, moment_pos(ist, st.moments[inc]));
                    ui.label(big(&format!("{li}'s CUE point is at or after its {at}")));
                    ui.label(format!(
                        "There's no lead-in from its CUE: pick a length in bars, or set {li}'s CUE earlier."
                    ));
                }
                Ok(p) => {
                    let lead = format!("{} ({})", dm::fmt_beats(p.lead), dm::fmt_secs(p.lead_secs));
                    let start = bb(ist, p.start);
                    let meet = bb(ist, p.meet);
                    match st.playing {
                        None => {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.label(big(&format!("Start {li} from ")));
                                ui.label(mono(start.clone()));
                                ui.label(big(&format!(": {lead} before {meet}")));
                            });
                        }
                        Some(pl) => {
                            let la = letter(pl);
                            let pst = &view.decks[pl].state;
                            let a_start = bb(pst, p.playing_start.unwrap_or(0.0));
                            if p.lead <= 0.0 {
                                ui.label(big(&format!("Start {la} and {li} together")));
                                ui.label("The two moments are where each track starts.");
                            } else if p.together() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(big(&format!("Press PLAY on both together: {li} from ")));
                                    ui.label(mono(start.clone()));
                                });
                                ui.label(format!(
                                    "{la} from its start · {lead} before they meet"
                                ));
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(big(&format!("Press PLAY on {li} when {la} reaches ")));
                                    ui.label(mono(a_start.clone()));
                                });
                                ui.label(format!(
                                    "{} into {la} · {lead} before they meet · {li} starts from {start}",
                                    dm::fmt_secs(p.into_secs)
                                ));
                            }
                            let mut notes = Vec::new();
                            match p.short {
                                Some(Short::Incoming) => notes.push(format!(
                                    "{li} only has {} before its {meet}, so it starts from its beginning.",
                                    dm::fmt_beats(p.lead_incoming)
                                )),
                                Some(Short::Playing) => notes.push(format!(
                                    "{la} only has {} before its {}, so {li} can't come in any earlier than {la}'s start.",
                                    dm::fmt_beats(p.lead),
                                    bb(pst, p.playing_meet.unwrap_or(0.0))
                                )),
                                None => {}
                            }
                            if p.past {
                                notes.push(format!("{la} is already past {a_start}."));
                            }
                            for n in notes {
                                ui.label(RichText::new(n).color(AMBER));
                            }
                        }
                    }
                    if st.playing.is_none() && p.short == Some(Short::Incoming) {
                        ui.label(
                            RichText::new(format!(
                                "{li} only has {} before its {meet}, so it starts from its beginning.",
                                dm::fmt_beats(p.lead)
                            ))
                            .color(AMBER),
                        );
                    }
                }
            }
        });
    let rect = r.response.rect;
    ui.painter().rect_filled(
        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
        0.0,
        edge,
    );
}

/// A greyed row saying why there's nothing to place.
fn disabled_row(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        let mut off = false;
        ui.add_enabled(false, egui::Checkbox::new(&mut off, text));
    });
}

/// The slot pad that opens a picker of the eight slots.
fn slot_picker(ui: &mut egui::Ui, st: &mut DropMatchUi, view: &SessionView, row: usize, m: &Mark) {
    let cues = view.decks[m.deck].state.hot_cues;
    let r = pad(ui, m.slot, true, true).on_hover_text(format!(
        "The hot cue to use on {}: click to pick another",
        letter(m.deck)
    ));
    let id = ui.make_persistent_id(("dm-slot", row));
    if r.clicked() {
        ui.memory_mut(|mm| mm.toggle_popup(id));
    }
    egui::popup_below_widget(
        ui,
        id,
        &r,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(220.0);
            ui.label(
                RichText::new(format!("Hot cue on {}", letter(m.deck)))
                    .small()
                    .weak(),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for s in 0..HOT_CUES {
                    let set = cues[s].is_some();
                    let fill = if set {
                        HOT_CUE_COLORS[s].gamma_multiply(0.8)
                    } else {
                        Color32::from_gray(40)
                    };
                    let mut b =
                        egui::Button::new(RichText::new(format!("{}", s + 1)).small().strong())
                            .min_size(PAD)
                            .fill(fill);
                    if m.slot == Some(s) {
                        b = b.stroke(Stroke::new(1.5_f32, Color32::WHITE));
                    }
                    let tip = match cues[s] {
                        Some(p) => format!(
                            "In use at {}: picking it replaces it",
                            bb(&view.decks[m.deck].state, p)
                        ),
                        None => "Empty".to_string(),
                    };
                    if ui.add(b).on_hover_text(tip).clicked() {
                        st.slots[row] = Some(s as u8);
                        ui.memory_mut(|mm| mm.close_popup());
                    }
                }
            });
        },
    );
}

/// A hot cue row: tick box, slot pad, what it places.
fn mark_row(
    ui: &mut egui::Ui,
    st: &mut DropMatchUi,
    view: &SessionView,
    row: usize,
    m: &Mark,
    at: &str,
    note: &str,
) {
    let l = letter(m.deck);
    if let Some(s) = m.already {
        disabled_row(ui, &format!("{l}'s hot cue {} is already at {at}", s + 1));
        return;
    }
    // In one-track mode the start's tick box is the first one.
    let bx = if st.playing.is_none() {
        START_PLAYING
    } else {
        row
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.checkbox(&mut st.marks[bx], "");
        slot_picker(ui, st, view, row, m);
        let on = st.marks[bx];
        let dim = |t: RichText| if on { t } else { t.weak() };
        match m.slot {
            Some(s) => {
                ui.label(dim(RichText::new(format!("Hot cue {} on {l} at", s + 1))));
                ui.label(dim(RichText::new(at)
                    .monospace()
                    .strong()
                    .color(Color32::WHITE)));
                ui.label(RichText::new(format!("— {note}")).weak());
                if let Some(p) = m.replaces {
                    ui.label(
                        RichText::new(format!(
                            "(replaces hot cue {} at {})",
                            s + 1,
                            bb(&view.decks[m.deck].state, p)
                        ))
                        .color(AMBER),
                    );
                }
            }
            None => {
                ui.label(
                    RichText::new(format!(
                        "Every hot cue on {l} is set: click the pad to pick one to replace ({at})"
                    ))
                    .color(AMBER),
                );
            }
        }
    });
}

/// "Also mark where they meet (A 97.1, B 33.1)".
fn meet_row(
    ui: &mut egui::Ui,
    st: &mut DropMatchUi,
    view: &SessionView,
    pl: usize,
    inc: usize,
    a: &Mark,
    b: &Mark,
) {
    let (la, li) = (letter(pl), letter(inc));
    let at_a = bb(&view.decks[pl].state, a.pos);
    let at_b = bb(&view.decks[inc].state, b.pos);
    if let (Some(x), Some(y)) = (a.already, b.already) {
        disabled_row(
            ui,
            &format!(
                "The meeting point is hot cue {} on {la} and hot cue {} on {li} already",
                x + 1,
                y + 1
            ),
        );
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.checkbox(&mut st.marks[2], "");
        let mut parts = Vec::new();
        let mut missing = false;
        for (row, m, l, at) in [(MEET_PLAYING, a, la, &at_a), (MEET_INCOMING, b, li, &at_b)] {
            if m.already.is_none() {
                slot_picker(ui, st, view, row, m);
                parts.push(format!("{l} {at}"));
                missing |= m.slot.is_none();
            }
        }
        let text = RichText::new("Also mark where they meet");
        ui.label(if st.marks[2] { text } else { text.weak() });
        ui.label(RichText::new(format!("({})", parts.join(", "))).weak());
        for (m, l, at) in [(a, la, &at_a), (b, li, &at_b)] {
            if let (Some(s), Some(p)) = (m.slot.filter(|_| m.already.is_none()), m.replaces) {
                let d = if l == la { pl } else { inc };
                let _ = at;
                ui.label(
                    RichText::new(format!(
                        "(replaces {l}'s hot cue {} at {})",
                        s + 1,
                        bb(&view.decks[d].state, p)
                    ))
                    .color(AMBER),
                );
            }
        }
        if missing {
            ui.label(RichText::new("pick a hot cue to replace").color(AMBER));
        }
    });
}

/// **Close** and **Place hot cues**: (close clicked, place clicked).
fn footer(ui: &mut egui::Ui, can_place: bool) -> (bool, bool) {
    ui.add_space(10.0);
    let mut out = (false, false);
    // A fixed height: a right-to-left layout would take all the height
    // there is, and the window would never shrink.
    let size = vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        let place = egui::Button::new(
            RichText::new("Place hot cues")
                .strong()
                .color(Color32::WHITE),
        )
        .fill(Color32::from_rgb(52, 120, 70))
        .min_size(vec2(0.0, 26.0));
        out.1 = ui
            .add_enabled(can_place, place)
            .on_disabled_hover_text(
                "Nothing to place: every mark is already there, or none is ticked.",
            )
            .clicked();
        out.0 = ui
            .add(egui::Button::new("Close").min_size(vec2(0.0, 26.0)))
            .clicked();
    });
    out
}

// ---------------------------------------------------------------- the strip

const LANE_H: f32 = 40.0;
const LANE_GAP: f32 = 26.0;
const CAPTION_H: f32 = 18.0;

/// Both tracks' overviews on one scale in beats, the incoming one shifted
/// so the two moments sit on one line, with the start line, the bar.beat
/// tags and the lead-in between them.
fn strip(ui: &mut egui::Ui, st: &DropMatchUi, view: &SessionView, plan: Option<&Plan>, k: f64) {
    let Some(inc) = st.incoming else { return };
    let lanes: Vec<usize> = st.playing.into_iter().chain([inc]).collect();
    let two = lanes.len() == 2;
    // With one lane, the lead-in goes under it, above the start's caption.
    let under = if two { 4.0 } else { 24.0 };
    let h =
        CAPTION_H * 2.0 + LANE_H * lanes.len() as f32 + under + if two { LANE_GAP } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter_at(rect.expand(2.0));
    // The playing deck's beats are the scale; the incoming deck's beat x
    // sits at `a_m + (x - b_m) * k`.
    let ist = &view.decks[inc].state;
    let Some(gb) = grid_of(ist) else { return };
    let b_m = st.moments[inc];
    let (a_m, k) = match st.playing {
        Some(pl) => (st.moments[pl], k),
        None => (b_m, 1.0),
    };
    let range = |d: usize| -> (f64, f64) {
        let s = &view.decks[d].state;
        let g = grid_of(s).expect("checked");
        let (lo, hi) = (g.beat_at(0.0), g.beat_at(s.duration.max(0.0)));
        if d == inc {
            (a_m + (lo - b_m) * k, a_m + (hi - b_m) * k)
        } else {
            (lo, hi)
        }
    };
    let (mut v0, mut v1) = range(inc);
    if let Some(pl) = st.playing {
        let (lo, hi) = range(pl);
        v0 = v0.min(lo);
        v1 = v1.max(hi);
    }
    let span = (v1 - v0).max(1.0);
    let x_of = |v: f64| rect.left() + ((v - v0) / span) as f32 * rect.width();
    let v_of = |x: f32| v0 + ((x - rect.left()) / rect.width()) as f64 * span;
    let lane_top = |i: usize| rect.top() + CAPTION_H + i as f32 * (LANE_H + LANE_GAP);
    // Lanes.
    for (i, &d) in lanes.iter().enumerate() {
        let s = &view.decks[d].state;
        let g = grid_of(s).expect("checked");
        let (lo, hi) = range(d);
        let lane = Rect::from_min_max(
            pos2(x_of(lo), lane_top(i)),
            pos2(x_of(hi).max(x_of(lo) + 1.0), lane_top(i) + LANE_H),
        );
        p.rect_filled(lane, 3.0, Color32::from_gray(16));
        if let Some(a) = view.decks[d]
            .audio
            .as_ref()
            .filter(|a| !a.overview.is_empty())
        {
            let n = a.overview.len();
            let dur = s.duration.max(0.001);
            let mut x = lane.left().ceil();
            while x < lane.right() {
                let v = v_of(x + 0.5);
                let beat = if d == inc { b_m + (v - a_m) / k } else { v };
                let pos = g.pos_at_beat(beat);
                if (0.0..dur).contains(&pos) {
                    let lvl = a.overview[((pos / dur) * n as f64) as usize % n] as f32 / 255.0;
                    let hh = (lvl * LANE_H * 0.92).max(1.0);
                    p.line_segment(
                        [
                            pos2(x + 0.5, lane.center().y - hh / 2.0),
                            pos2(x + 0.5, lane.center().y + hh / 2.0),
                        ],
                        Stroke::new(1.0_f32, DECK_COLORS[d].gamma_multiply(0.85)),
                    );
                }
                x += 1.0;
            }
        }
        // Dim the incoming track before its start.
        if let (true, Some(pl)) = (d == inc, plan) {
            let sx = x_of(a_m + (gb.beat_at(pl.start) - b_m) * k);
            if sx > lane.left() {
                p.rect_filled(
                    Rect::from_min_max(lane.min, pos2(sx.min(lane.right()), lane.bottom())),
                    0.0,
                    Color32::from_black_alpha(185),
                );
            }
        }
    }
    let top = lane_top(0) - 4.0;
    let bottom = lane_top(lanes.len() - 1) + LANE_H + under;
    let xm = x_of(a_m);
    let font = FontId::monospace(11.0);
    let cap = FontId::proportional(10.5);
    // Tags: on the right of the line, unless that runs off the edge.
    let tag = |x: f32, y: f32, text: String, col: Color32, prefer_left: bool| {
        let g = p.layout_no_wrap(text, font.clone(), col);
        let w = g.size().x + 8.0;
        let left = if prefer_left {
            x - w - 3.0 >= rect.left()
        } else {
            x + w + 3.0 > rect.right()
        };
        let x0 = if left { x - w - 3.0 } else { x + 3.0 };
        let r = Rect::from_min_size(pos2(x0, y), vec2(w, g.size().y));
        p.rect_filled(r, 2.0, Color32::from_black_alpha(205));
        p.galley(pos2(x0 + 4.0, y), g, col);
    };
    let caption = |x: f32, y: f32, text: &str, col: Color32| {
        let g = p.layout_no_wrap(text.to_string(), cap.clone(), col);
        let w = g.size().x;
        let x0 = (x - w / 2.0).clamp(rect.left(), rect.right() - w);
        p.galley(pos2(x0, y), g, col);
    };
    let label = |d: usize, pos: f64| format!("{} {}", letter(d), bb(&view.decks[d].state, pos));
    // Where they meet.
    p.line_segment(
        [pos2(xm, top), pos2(xm, bottom)],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    caption(
        xm,
        rect.top(),
        if two { "PLAY TOGETHER" } else { "THE MOMENT" },
        Color32::WHITE,
    );
    let meet_pos = |d: usize| moment_pos(&view.decks[d].state, st.moments[d]);
    for (i, &d) in lanes.iter().enumerate() {
        tag(
            xm,
            lane_top(i) + 2.0,
            label(d, meet_pos(d)),
            Color32::WHITE,
            false,
        );
    }
    // Where the incoming deck starts.
    let Some(pl) = plan else { return };
    let xs = x_of(a_m - pl.lead);
    p.line_segment(
        [pos2(xs, top), pos2(xs, bottom)],
        Stroke::new(2.0_f32, GREEN),
    );
    caption(xs, bottom + 2.0, &format!("START {}", letter(inc)), GREEN);
    for (i, &d) in lanes.iter().enumerate() {
        let pos = if d == inc {
            pl.start
        } else {
            pl.playing_start.unwrap_or(0.0)
        };
        tag(xs, lane_top(i) + LANE_H - 17.0, label(d, pos), GREEN, true);
    }
    // The lead-in, between the lanes (below the lane, with one track).
    if pl.lead > 0.0 {
        let y = if two {
            lane_top(0) + LANE_H + LANE_GAP / 2.0
        } else {
            lane_top(0) + LANE_H + 12.0 - 1.0
        };
        let grey = Color32::from_gray(140);
        p.line_segment([pos2(xs, y), pos2(xm, y)], Stroke::new(1.0_f32, grey));
        for x in [xs, xm] {
            p.line_segment(
                [pos2(x, y - 4.0), pos2(x, y + 4.0)],
                Stroke::new(1.0_f32, grey),
            );
        }
        let text = format!(
            "{} · {}",
            dm::fmt_beats(pl.lead),
            dm::fmt_secs(pl.lead_secs)
        );
        let g = p.layout_no_wrap(text, FontId::proportional(11.5), Color32::from_gray(230));
        let w = g.size().x + 12.0;
        let cx = ((xs + xm) / 2.0).clamp(rect.left() + w / 2.0, rect.right() - w / 2.0);
        let r = Rect::from_center_size(pos2(cx, y), vec2(w, g.size().y));
        p.rect_filled(r, 2.0, ui.visuals().window_fill);
        p.galley(pos2(r.left() + 6.0, r.top()), g, Color32::WHITE);
    }
}

/// "▶ B" at a hot cue on a waveform: `x` is the hot cue, `top` the
/// waveform's top.
pub(crate) fn paint_flag(p: &egui::Painter, x: f32, top: f32, other: usize, size: f32) {
    let g = p.layout_no_wrap(
        format!("▶ {}", letter(other)),
        FontId::proportional(size),
        Color32::from_gray(17),
    );
    let r = Rect::from_min_size(pos2(x + 1.0, top), g.size() + vec2(6.0, 0.0));
    p.rect_filled(r, 2.0, DECK_COLORS[other]);
    p.galley(pos2(r.left() + 3.0, r.top()), g, Color32::from_gray(17));
}
