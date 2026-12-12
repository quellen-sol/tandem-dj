//! MIDI controller mapping ("MIDI learn"), built-in presets, soft takeover
//! and LED feedback.
//!
//! A binding can need SHIFT held, its deck's pads in a given pad mode, or
//! its deck to have its side of the controller, for controllers that tell
//! none of these in their messages (see [`Target::Shift`], [`PadMode`] and
//! [`Binding::layered`]).
//!
//! [`crate::wizard`] walks a DJ through a controller control by control and
//! writes the mapping for them.
//!
//! Each DJ maps their own controller; mappings are local files and never
//! shared. Because two people control one mixer, absolute controls (faders,
//! knobs) use *soft takeover*: once the room value has been changed, your
//! hardware control only takes effect after it reaches that value, so it
//! never jumps over what your partner set. The tempo fader is the exception:
//! SYNC moves tempos without moving the fader (and SHIFT moves the fader
//! without moving the tempo), so when the two disagree the fader works
//! *relatively* (see [`MidiEngine::tempo_fader`]).

use crate::config::{step_tempo_range, DEFAULT_TEMPO_RANGE};
use crate::meter::{to_db, Levels};
use crate::model::{
    deck_letter, Action, RoomState, SweepFx, XfSide, BEAT_LOOPS, DECKS, FX_BEATS, FX_SLOTS, ROLLS,
    TEMPO_MAX, TEMPO_MIN,
};
use crate::render::LocalParams;
use crate::wheel::{self, Position};
use crate::wizard::Wizard;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MidiKind {
    Note,
    Cc,
    PitchBend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Trigger {
    pub kind: MidiKind,
    pub channel: u8,
    pub number: u8,
}

impl Trigger {
    pub fn note(channel: u8, number: u8) -> Self {
        Self {
            kind: MidiKind::Note,
            channel,
            number,
        }
    }

    pub fn cc(channel: u8, number: u8) -> Self {
        Self {
            kind: MidiKind::Cc,
            channel,
            number,
        }
    }

    pub fn label(&self) -> String {
        match self.kind {
            MidiKind::Note => format!("Note {:#04x} · ch {}", self.number, self.channel + 1),
            MidiKind::Cc => format!("CC {:#04x} · ch {}", self.number, self.channel + 1),
            MidiKind::PitchBend => format!("Pitch bend · ch {}", self.channel + 1),
        }
    }
}

/// What a deck's pads do, on a controller whose pads send the same notes in
/// every pad mode (the Denon SC Live 4). Its pad mode buttons are bound to
/// [`Target::PadMode`], and each pad has a binding per mode, marked with
/// [`Binding::mode`]. Controllers whose pads send other notes in each mode
/// (Pioneer) don't need it. Every deck starts on hot cues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PadMode {
    #[default]
    HotCues,
    BeatLoops,
    Rolls,
}

impl PadMode {
    pub const ALL: [PadMode; 3] = [PadMode::HotCues, PadMode::BeatLoops, PadMode::Rolls];

    pub fn label(&self) -> &'static str {
        match self {
            PadMode::HotCues => "hot cues",
            PadMode::BeatLoops => "beat loops",
            PadMode::Rolls => "rolls",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Button,
    Absolute,
    Relative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Target {
    Play {
        deck: u8,
    },
    Cue {
        deck: u8,
    },
    /// SHIFT + CUE: back to the start of the track.
    BackToStart {
        deck: u8,
    },
    Sync {
        deck: u8,
    },
    /// SHIFT + SYNC: sync off, tempo back to where the tempo fader sits.
    SyncOff {
        deck: u8,
    },
    /// MASTER: the deck becomes the sync master. Lit on the master. (Not
    /// the master output's level: that's [`Target::MasterLevel`].)
    SyncMaster {
        deck: u8,
    },
    /// KEY LOCK: key lock on or off.
    KeyLock {
        deck: u8,
    },
    /// KEY SYNC: on, the deck keeps sounding in the key of the master, or
    /// of the deck it's mixed with (see [`RoomState::key_target`]); pressed
    /// again, it's released, back in the track's own key. Lit while it's on.
    KeySync {
        deck: u8,
    },
    /// SHIFT + KEY SYNC: key sync off, and the deck back in its track's own
    /// key. Key lock stays as it is.
    KeySyncOff {
        deck: u8,
    },
    /// A KEY LOCK button that does key sync too, as on Denon's units: a tap
    /// turns key lock on or off, and holding it for half a second turns key
    /// sync on (see [`MidiEngine::let_go_still`]). Lit while key sync is on,
    /// dim with key lock on and dark with it off.
    KeyLockOrSync {
        deck: u8,
    },
    HotCue {
        deck: u8,
        slot: u8,
    },
    HotCueClear {
        deck: u8,
        slot: u8,
    },
    LoopIn {
        deck: u8,
    },
    LoopOut {
        deck: u8,
    },
    /// RELOOP/EXIT.
    Reloop {
        deck: u8,
    },
    LoopHalve {
        deck: u8,
    },
    LoopDouble {
        deck: u8,
    },
    /// A beat loop of [`BEAT_LOOPS`]`[size]` beats (¼ to 32).
    BeatLoop {
        deck: u8,
        size: u8,
    },
    /// A loop roll of [`ROLLS`]`[size]` beats (1/16 to 8) while held: one
    /// per pad, so pads that send the same notes in every pad mode can use
    /// them too.
    Roll {
        deck: u8,
        size: u8,
    },
    Tempo {
        deck: u8,
    },
    /// The tempo fader moved with SHIFT held: the fader moves, the tempo
    /// doesn't (for controllers that send another message with SHIFT, or
    /// as a SHIFT + binding with [`Target::Shift`]).
    TempoShift {
        deck: u8,
    },
    /// The deck's tempo fader reaches less far: one step down
    /// [`TEMPO_RANGES`](crate::config::TEMPO_RANGES), stopping at ±6% (the
    /// Denon SC Live 4's SHIFT + PITCH BEND −). The tempo stays where it is
    /// (see [`MidiEngine::set_tempo_range`]).
    TempoRangeDown {
        deck: u8,
    },
    /// The tempo fader reaches further, up to ±100% (SHIFT + PITCH BEND +).
    TempoRangeUp {
        deck: u8,
    },
    /// A four-deck controller's DECK button gave its side to this deck (the
    /// DDJ-FLX6 says so with a message of its own). The tempo fader may have
    /// moved while it drove the other deck, so it starts again from wherever
    /// it is (see [`MidiEngine::tempo_fader`]). On a controller whose
    /// controls send the same messages for both of a side's decks, this is
    /// also how Tandem knows which deck they drive now (see
    /// [`Binding::layered`]); one button bound to both of a side's decks
    /// switches to the other one each time it's pressed.
    DeckSelect {
        deck: u8,
    },
    Volume {
        deck: u8,
    },
    Eq {
        deck: u8,
        band: u8,
    },
    Trim {
        deck: u8,
    },
    Filter {
        deck: u8,
    },
    /// A Sweep FX button (the Denon SC Live 4's): from now on every
    /// channel's filter knob works this sweep FX, for the whole mixer.
    /// Pressing the one already chosen turns sweep FX off, and the knobs
    /// do nothing. Lit while it's chosen.
    SweepFx {
        kind: SweepFx,
    },
    Pfl {
        deck: u8,
    },
    /// The channel's crossfader assign, from a control that says where it
    /// is: 0 puts the channel on the crossfader's left (A), 1 through
    /// (THRU) and 2 on its right (B), as Mixxx reads the Denon SC Live 4's
    /// and Prime 4's (see [`xf_side`]). A control that sends 0 to 127 is
    /// read in thirds. Its light is sent the room's position the same way,
    /// for a controller that shows it.
    XfAssign {
        deck: u8,
    },
    /// A crossfader assign button for one side (`side`, A or B), like an
    /// arrow below a channel: puts the channel on that side, or through
    /// (THRU) when it's there already. Lit while the channel is on that
    /// side.
    XfAssignSide {
        deck: u8,
        side: XfSide,
    },
    /// Turning a jog wheel that sends the same message for its platter and
    /// its edge: it scratches while the touch sensor says a hand is on top,
    /// and nudges the rest of the time.
    Jog {
        deck: u8,
    },
    /// Turning the platter with a hand on top: scratches. Without a touch
    /// sensor ([`Target::JogTouch`]), turning it is what takes hold of the
    /// record, and leaving it still lets go (see [`MidiEngine::let_go_still`]).
    JogPlatter {
        deck: u8,
    },
    /// Turning the wheel by its edge: bends the speed while the deck plays
    /// and searches while it's paused, hand on top or not. Never scratches.
    JogEdge {
        deck: u8,
    },
    JogTouch {
        deck: u8,
    },
    /// VINYL: the deck's vinyl mode on or off (see
    /// [`MidiEngine::vinyl`]). On, a hand on top of the jog wheel holds the
    /// record and turning it scratches; off, the wheel only nudges a
    /// playing deck and searches a paused one. Each deck has its own, and
    /// it's this booth's: the room never sees it. Lit while it's on.
    Vinyl {
        deck: u8,
    },
    BendDown {
        deck: u8,
    },
    BendUp {
        deck: u8,
    },
    Load {
        deck: u8,
    },
    /// SHIFT + LOAD: takes the track off the deck, unless the room can hear
    /// it.
    Eject {
        deck: u8,
    },
    Crossfader,
    CueMix,
    /// This booth's headphone level (never the room's).
    HeadphoneLevel,
    /// This booth's master level (never the room's).
    MasterLevel,
    /// Turning the browse knob: moves through the tracks, or through the
    /// lists on the left when they have the knob.
    Browse,
    /// Pressing the browse knob: gives the knob to the lists on the left,
    /// or back to the tracks.
    BrowsePress,
    /// BACK: gives the browse knob to the lists on the left.
    BrowseBack,
    /// A pad mode button: from now on the deck's pads do what their
    /// bindings for this mode say (see [`PadMode`]).
    PadMode {
        deck: u8,
        mode: PadMode,
    },
    /// A SHIFT button that sends a message of its own and doesn't change
    /// what the other controls send: while it's held, a control's SHIFT +
    /// bindings ([`Binding::shift`]) replace its others. Any SHIFT bound to
    /// it shifts the whole controller.
    Shift,
    /// An effect slot on or off, on the deck the FX unit works (see
    /// [`MidiEngine::fx_unit_deck`]). Lit while it's on.
    FxOn {
        unit: u8,
        slot: u8,
    },
    /// An effect slot's depth. A slot that's off takes the knob as it is;
    /// one that's on waits for the knob to pick it up.
    FxDepth {
        unit: u8,
        slot: u8,
    },
    /// All three slots' depths at once, for a controller with one knob.
    FxDepthAll {
        unit: u8,
    },
    /// BEATS one step shorter, or longer.
    FxBeatsDown {
        unit: u8,
    },
    FxBeatsUp {
        unit: u8,
    },
    /// The next effect in a slot.
    FxNext {
        unit: u8,
        slot: u8,
    },
    /// The FX unit works this deck's bank from now on (the DDJ-FLX6's CH
    /// SELECT).
    FxAssign {
        unit: u8,
        deck: u8,
    },
    /// The FX unit works nothing (CH SELECT on MST: there's no master bank).
    FxAssignNone {
        unit: u8,
    },
    /// The controller's shared knob and ON/OFF button now belong to this
    /// slot (the DDJ-FLX6's FX SELECT). The knob's next reading only says
    /// where it is, and the slot's lights are sent again.
    FxFocus {
        unit: u8,
        slot: u8,
    },
}

impl Target {
    pub fn label(&self) -> String {
        let deck = |d: u8| deck_letter(d as usize);
        match *self {
            Target::Play { deck: d } => format!("Deck {} · Play/Pause", deck(d)),
            Target::Cue { deck: d } => format!("Deck {} · Cue", deck(d)),
            Target::BackToStart { deck: d } => format!("Deck {} · Back to start", deck(d)),
            Target::Sync { deck: d } => format!("Deck {} · Sync", deck(d)),
            Target::SyncOff { deck: d } => {
                format!("Deck {} · Sync off (back to tempo fader)", deck(d))
            }
            Target::SyncMaster { deck: d } => format!("Deck {} · MASTER (sync)", deck(d)),
            Target::KeyLock { deck: d } => format!("Deck {} · Key lock", deck(d)),
            Target::KeySync { deck: d } => format!("Deck {} · Key sync on/off", deck(d)),
            Target::KeySyncOff { deck: d } => {
                format!("Deck {} · Key sync off (back to the track's key)", deck(d))
            }
            Target::KeyLockOrSync { deck: d } => {
                format!("Deck {} · Key lock (tap) / key sync (hold)", deck(d))
            }
            Target::HotCue { deck: d, slot } => format!("Deck {} · Hot cue {}", deck(d), slot + 1),
            Target::HotCueClear { deck: d, slot } => {
                format!("Deck {} · Clear hot cue {}", deck(d), slot + 1)
            }
            Target::LoopIn { deck: d } => format!("Deck {} · Loop in", deck(d)),
            Target::LoopOut { deck: d } => format!("Deck {} · Loop out", deck(d)),
            Target::Reloop { deck: d } => format!("Deck {} · Reloop / exit", deck(d)),
            Target::LoopHalve { deck: d } => format!("Deck {} · Loop ½", deck(d)),
            Target::LoopDouble { deck: d } => format!("Deck {} · Loop ×2", deck(d)),
            Target::BeatLoop { deck: d, size } => {
                format!(
                    "Deck {} · Beat loop {}",
                    deck(d),
                    beats_label(beat_loop_beats(size))
                )
            }
            Target::Roll { deck: d, size } => {
                format!("Deck {} · Roll {}", deck(d), beats_label(roll_beats(size)))
            }
            Target::Tempo { deck: d } => format!("Deck {} · Tempo fader", deck(d)),
            Target::TempoShift { deck: d } => {
                format!("Deck {} · SHIFT + tempo fader (tempo stays)", deck(d))
            }
            Target::TempoRangeDown { deck: d } => {
                format!("Deck {} · Tempo fader range − (tempo stays)", deck(d))
            }
            Target::TempoRangeUp { deck: d } => {
                format!("Deck {} · Tempo fader range + (tempo stays)", deck(d))
            }
            Target::DeckSelect { deck: d } => {
                format!("Deck {} · DECK button (this side switches to it)", deck(d))
            }
            Target::Volume { deck: d } => format!("Deck {} · Channel fader", deck(d)),
            Target::Eq { deck: d, band } => {
                format!(
                    "Deck {} · EQ {}",
                    deck(d),
                    ["low", "mid", "high"][band.min(2) as usize]
                )
            }
            Target::Trim { deck: d } => format!("Deck {} · Trim", deck(d)),
            Target::Filter { deck: d } => format!("Deck {} · Filter", deck(d)),
            Target::SweepFx { kind } => {
                format!("Sweep FX button: {} (again: off)", kind.label())
            }
            Target::Pfl { deck: d } => format!("Deck {} · Headphone cue", deck(d)),
            Target::XfAssign { deck: d } => {
                format!("Deck {} · Crossfader assign (◀ • ▶ in one)", deck(d))
            }
            Target::XfAssignSide { deck: d, side } => format!(
                "Deck {} · Crossfader assign {} (again: THRU)",
                deck(d),
                if side == XfSide::B { "▶" } else { "◀" }
            ),
            Target::Jog { deck: d } => {
                format!("Deck {} · Jog wheel, both (touch decides)", deck(d))
            }
            Target::JogPlatter { deck: d } => {
                format!("Deck {} · Jog wheel, platter (scratch)", deck(d))
            }
            Target::JogEdge { deck: d } => format!("Deck {} · Jog wheel, edge (nudge)", deck(d)),
            Target::JogTouch { deck: d } => format!("Deck {} · Jog wheel touch (scratch)", deck(d)),
            Target::Vinyl { deck: d } => {
                format!("Deck {} · VINYL (scratch or nudge)", deck(d))
            }
            Target::BendDown { deck: d } => format!("Deck {} · Pitch bend −", deck(d)),
            Target::BendUp { deck: d } => format!("Deck {} · Pitch bend +", deck(d)),
            Target::Load { deck: d } => format!("Deck {} · Load selected track", deck(d)),
            Target::Eject { deck: d } => format!("Deck {} · Eject", deck(d)),
            Target::Crossfader => "Crossfader".into(),
            Target::CueMix => "Headphone cue/master mix".into(),
            Target::HeadphoneLevel => "Headphone level".into(),
            Target::MasterLevel => "Master level".into(),
            Target::Browse => "Library browse encoder".into(),
            Target::BrowsePress => "Library browse press (lists ↔ tracks)".into(),
            Target::BrowseBack => "Library back (to the lists)".into(),
            Target::PadMode { deck: d, mode } => {
                format!("Deck {} · Pad mode: {}", deck(d), mode.label())
            }
            Target::Shift => "SHIFT (for SHIFT + controls)".into(),
            Target::FxOn { unit, slot } => {
                format!("FX unit {} · Slot {} on/off", unit + 1, slot + 1)
            }
            Target::FxDepth { unit, slot } => {
                format!("FX unit {} · Slot {} depth", unit + 1, slot + 1)
            }
            Target::FxDepthAll { unit } => {
                format!("FX unit {} · Depth (all three slots)", unit + 1)
            }
            Target::FxBeatsDown { unit } => format!("FX unit {} · BEATS ◀", unit + 1),
            Target::FxBeatsUp { unit } => format!("FX unit {} · BEATS ▶", unit + 1),
            Target::FxNext { unit, slot } => {
                format!("FX unit {} · Slot {}: next effect", unit + 1, slot + 1)
            }
            Target::FxAssign { unit, deck: d } => {
                format!("FX unit {} · Works deck {}", unit + 1, deck(d))
            }
            Target::FxAssignNone { unit } => format!("FX unit {} · Works no deck", unit + 1),
            Target::FxFocus { unit, slot } => {
                format!(
                    "FX unit {} · Select slot {} (FX SELECT)",
                    unit + 1,
                    slot + 1
                )
            }
        }
    }

    /// The deck this control acts on, if it's a deck's (or channel's).
    pub fn deck(&self) -> Option<u8> {
        let mut t = *self;
        t.with_deck_checked(None)
    }

    /// The same control on deck `d` (controls with no deck are unchanged).
    pub fn with_deck(&self, d: u8) -> Target {
        let mut t = *self;
        t.with_deck_checked(Some(d));
        t
    }

    /// Reads the deck, and sets it to `set` if given.
    fn with_deck_checked(&mut self, set: Option<u8>) -> Option<u8> {
        use Target::*;
        let deck = match self {
            Play { deck }
            | Cue { deck }
            | BackToStart { deck }
            | Sync { deck }
            | SyncOff { deck }
            | SyncMaster { deck }
            | KeyLock { deck }
            | KeySync { deck }
            | KeySyncOff { deck }
            | KeyLockOrSync { deck }
            | HotCue { deck, .. }
            | HotCueClear { deck, .. }
            | LoopIn { deck }
            | LoopOut { deck }
            | Reloop { deck }
            | LoopHalve { deck }
            | LoopDouble { deck }
            | BeatLoop { deck, .. }
            | Roll { deck, .. }
            | Tempo { deck }
            | TempoShift { deck }
            | TempoRangeDown { deck }
            | TempoRangeUp { deck }
            | DeckSelect { deck }
            | Volume { deck }
            | Eq { deck, .. }
            | Trim { deck }
            | Filter { deck }
            | Pfl { deck }
            | XfAssign { deck }
            | XfAssignSide { deck, .. }
            | Jog { deck }
            | JogPlatter { deck }
            | JogEdge { deck }
            | JogTouch { deck }
            | Vinyl { deck }
            | BendDown { deck }
            | BendUp { deck }
            | Load { deck }
            | Eject { deck }
            | PadMode { deck, .. } => deck,
            // An FX unit works whichever deck it's pointed at.
            Target::SweepFx { .. }
            | Crossfader
            | CueMix
            | HeadphoneLevel
            | MasterLevel
            | Browse
            | BrowsePress
            | BrowseBack
            | Shift
            | FxOn { .. }
            | FxDepth { .. }
            | FxDepthAll { .. }
            | FxBeatsDown { .. }
            | FxBeatsUp { .. }
            | FxNext { .. }
            | FxAssign { .. }
            | FxAssignNone { .. }
            | FxFocus { .. } => return None,
        };
        if let Some(d) = set {
            *deck = d;
        }
        Some(*deck)
    }

    pub fn kind(&self) -> TargetKind {
        match self {
            Target::Tempo { .. }
            | Target::TempoShift { .. }
            | Target::Volume { .. }
            | Target::Eq { .. }
            | Target::Trim { .. }
            | Target::Filter { .. }
            | Target::Crossfader
            | Target::CueMix
            | Target::HeadphoneLevel
            | Target::MasterLevel
            | Target::FxDepth { .. }
            | Target::FxDepthAll { .. } => TargetKind::Absolute,
            Target::Jog { .. }
            | Target::JogPlatter { .. }
            | Target::JogEdge { .. }
            | Target::Browse => TargetKind::Relative,
            _ => TargetKind::Button,
        }
    }

    pub fn is_absolute(&self) -> bool {
        self.kind() == TargetKind::Absolute
    }

    pub fn is_relative(&self) -> bool {
        self.kind() == TargetKind::Relative
    }

    /// Turning a jog wheel: its platter, its edge, or both alike.
    pub fn is_jog_turn(&self) -> bool {
        matches!(
            self,
            Target::Jog { .. } | Target::JogPlatter { .. } | Target::JogEdge { .. }
        )
    }

    /// Something the pads do, so its binding can depend on the pad mode.
    pub fn is_pad(&self) -> bool {
        matches!(
            self,
            Target::HotCue { .. }
                | Target::HotCueClear { .. }
                | Target::BeatLoop { .. }
                | Target::Roll { .. }
        )
    }

    /// SHIFT or a pad mode button: changes what other controls do.
    pub fn is_modifier(&self) -> bool {
        matches!(self, Target::Shift | Target::PadMode { .. })
    }

    /// The FX unit this control belongs to, if it's one's.
    pub fn unit(&self) -> Option<u8> {
        use Target::*;
        match *self {
            FxOn { unit, .. }
            | FxDepth { unit, .. }
            | FxDepthAll { unit }
            | FxBeatsDown { unit }
            | FxBeatsUp { unit }
            | FxNext { unit, .. }
            | FxAssign { unit, .. }
            | FxAssignNone { unit }
            | FxFocus { unit, .. } => Some(unit),
            _ => None,
        }
    }

    /// The part of the controller this control sits in.
    pub fn part(&self) -> Part {
        use Target::*;
        match self {
            Shift => Part::Shift,
            JogTouch { .. } | Jog { .. } | JogPlatter { .. } | JogEdge { .. } | Vinyl { .. } => {
                Part::Jog
            }
            Play { .. }
            | Cue { .. }
            | BackToStart { .. }
            | Sync { .. }
            | SyncOff { .. }
            | SyncMaster { .. }
            | KeyLock { .. }
            | KeySync { .. }
            | KeySyncOff { .. }
            | KeyLockOrSync { .. }
            | Load { .. }
            | Eject { .. }
            | DeckSelect { .. } => Part::Transport,
            Tempo { .. }
            | TempoShift { .. }
            | TempoRangeDown { .. }
            | TempoRangeUp { .. }
            | BendDown { .. }
            | BendUp { .. } => Part::Tempo,
            LoopIn { .. }
            | LoopOut { .. }
            | Reloop { .. }
            | LoopHalve { .. }
            | LoopDouble { .. } => Part::Loops,
            HotCue { .. } | HotCueClear { .. } => Part::HotCues,
            BeatLoop { .. } => Part::BeatLoops,
            Roll { .. } => Part::Rolls,
            PadMode { mode, .. } => match mode {
                self::PadMode::HotCues => Part::HotCues,
                self::PadMode::BeatLoops => Part::BeatLoops,
                self::PadMode::Rolls => Part::Rolls,
            },
            Trim { .. }
            | Eq { .. }
            | Filter { .. }
            | Volume { .. }
            | Pfl { .. }
            | XfAssign { .. }
            | XfAssignSide { .. } => Part::Channel,
            Target::SweepFx { .. } | Crossfader | CueMix | HeadphoneLevel | MasterLevel => {
                Part::Mixer
            }
            Browse | BrowsePress | BrowseBack => Part::Browse,
            FxOn { .. }
            | FxDepth { .. }
            | FxDepthAll { .. }
            | FxBeatsDown { .. }
            | FxBeatsUp { .. }
            | FxNext { .. }
            | FxAssign { .. }
            | FxAssignNone { .. }
            | FxFocus { .. } => Part::Fx,
        }
    }

    /// Whether this is a control of a deck's own side of a controller, so
    /// that two decks can take turns on it: not its mixer channel, nor the
    /// DECK button itself.
    fn takes_turns(&self) -> bool {
        !matches!(self, Target::DeckSelect { .. })
            && matches!(
                self.part(),
                Part::Jog
                    | Part::Transport
                    | Part::Tempo
                    | Part::Loops
                    | Part::HotCues
                    | Part::BeatLoops
                    | Part::Rolls
            )
    }

    /// The group the mapping screen and the step-by-step setup show this
    /// control in: its part of the controller, on its deck or FX unit.
    pub fn group(&self) -> (Part, Option<u8>) {
        (self.part(), self.deck().or(self.unit()))
    }

    /// Every mappable target, in the order the mapping screen shows them:
    /// group by group (see [`Target::group`]).
    pub fn all() -> Vec<Target> {
        let mut v = vec![Target::Shift];
        for d in 0..DECKS as u8 {
            v.push(Target::JogTouch { deck: d });
            v.push(Target::JogPlatter { deck: d });
            v.push(Target::JogEdge { deck: d });
            v.push(Target::Jog { deck: d });
            v.push(Target::Vinyl { deck: d });
            v.push(Target::Play { deck: d });
            v.push(Target::Cue { deck: d });
            v.push(Target::Sync { deck: d });
            v.push(Target::SyncMaster { deck: d });
            v.push(Target::BackToStart { deck: d });
            v.push(Target::SyncOff { deck: d });
            v.push(Target::KeyLock { deck: d });
            v.push(Target::KeyLockOrSync { deck: d });
            v.push(Target::KeySync { deck: d });
            v.push(Target::KeySyncOff { deck: d });
            v.push(Target::Load { deck: d });
            v.push(Target::Eject { deck: d });
            v.push(Target::DeckSelect { deck: d });
            v.push(Target::Tempo { deck: d });
            v.push(Target::TempoShift { deck: d });
            v.push(Target::BendDown { deck: d });
            v.push(Target::BendUp { deck: d });
            v.push(Target::TempoRangeDown { deck: d });
            v.push(Target::TempoRangeUp { deck: d });
            v.push(Target::LoopIn { deck: d });
            v.push(Target::LoopOut { deck: d });
            v.push(Target::Reloop { deck: d });
            v.push(Target::LoopHalve { deck: d });
            v.push(Target::LoopDouble { deck: d });
            for mode in PadMode::ALL {
                v.push(Target::PadMode { deck: d, mode });
                match mode {
                    PadMode::HotCues => {
                        for slot in 0..8 {
                            v.push(Target::HotCue { deck: d, slot });
                        }
                        for slot in 0..8 {
                            v.push(Target::HotCueClear { deck: d, slot });
                        }
                    }
                    PadMode::BeatLoops => {
                        for size in 0..BEAT_LOOPS.len() as u8 {
                            v.push(Target::BeatLoop { deck: d, size });
                        }
                    }
                    PadMode::Rolls => {
                        for size in 0..ROLLS.len() as u8 {
                            v.push(Target::Roll { deck: d, size });
                        }
                    }
                }
            }
            v.push(Target::Trim { deck: d });
            for band in (0..3).rev() {
                v.push(Target::Eq { deck: d, band });
            }
            v.push(Target::Filter { deck: d });
            v.push(Target::Volume { deck: d });
            v.push(Target::Pfl { deck: d });
            v.push(Target::XfAssign { deck: d });
            for side in [XfSide::A, XfSide::B] {
                v.push(Target::XfAssignSide { deck: d, side });
            }
        }
        for kind in SweepFx::ALL {
            v.push(Target::SweepFx { kind });
        }
        v.push(Target::Crossfader);
        v.push(Target::CueMix);
        v.push(Target::HeadphoneLevel);
        v.push(Target::MasterLevel);
        v.push(Target::Browse);
        v.push(Target::BrowsePress);
        v.push(Target::BrowseBack);
        for unit in 0..FX_UNITS as u8 {
            for slot in 0..FX_SLOTS as u8 {
                v.push(Target::FxFocus { unit, slot });
            }
            for slot in 0..FX_SLOTS as u8 {
                v.push(Target::FxOn { unit, slot });
                v.push(Target::FxDepth { unit, slot });
                v.push(Target::FxNext { unit, slot });
            }
            v.push(Target::FxDepthAll { unit });
            v.push(Target::FxBeatsDown { unit });
            v.push(Target::FxBeatsUp { unit });
            for deck in 0..DECKS as u8 {
                v.push(Target::FxAssign { unit, deck });
            }
            v.push(Target::FxAssignNone { unit });
        }
        v
    }
}

/// A part of a controller: what the mapping screen and the step-by-step
/// setup group its controls by (see [`Target::group`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Shift,
    Jog,
    Transport,
    Tempo,
    Loops,
    HotCues,
    BeatLoops,
    Rolls,
    /// A deck's mixer channel.
    Channel,
    /// The crossfader, and the headphone and master knobs.
    Mixer,
    Browse,
    Fx,
}

impl Part {
    /// The name of this part on deck or FX unit `n`: "Deck A · Jog wheel".
    pub fn title(&self, n: Option<u8>) -> String {
        let name = match self {
            Part::Shift => return "SHIFT".into(),
            Part::Mixer => return "Mixer".into(),
            Part::Browse => return "Browse".into(),
            Part::Fx => return format!("FX unit {}", n.unwrap_or(0) + 1),
            Part::Jog => "Jog wheel",
            Part::Transport => "Transport",
            Part::Tempo => "Tempo",
            Part::Loops => "Loops",
            Part::HotCues => "Pads: hot cues",
            Part::BeatLoops => "Pads: beat loops",
            Part::Rolls => "Pads: rolls",
            Part::Channel => "Mixer channel",
        };
        format!("Deck {} · {name}", deck_letter(n.unwrap_or(0) as usize))
    }
}

/// Beats in beat loop `size` (an index into [`BEAT_LOOPS`]).
pub fn beat_loop_beats(size: u8) -> f64 {
    BEAT_LOOPS[(size as usize).min(BEAT_LOOPS.len() - 1)]
}

/// Beats in loop roll `size` (an index into [`ROLLS`]).
pub fn roll_beats(size: u8) -> f64 {
    ROLLS[(size as usize).min(ROLLS.len() - 1)]
}

/// "¼", "½", "1", "16"… for a loop length in beats.
pub fn beats_label(beats: f64) -> String {
    match beats {
        b if (b - 0.25).abs() < 1e-9 => "¼".into(),
        b if (b - 0.5).abs() < 1e-9 => "½".into(),
        b if (b - 0.75).abs() < 1e-9 => "¾".into(),
        b if b >= 1.0 && b.fract() == 0.0 => format!("{b}"),
        b if b < 1.0 && (1.0 / b).fract().abs() < 1e-9 => format!("1/{}", 1.0 / b),
        b => format!("{b:.2}"),
    }
}

/// How a relative (endless) control encodes direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelMode {
    /// 64 = still, 65 = +1, 63 = -1 (Pioneer jogs and many others).
    #[default]
    Offset64,
    /// 1 = +1, 127 = -1 (Pioneer browse knob, Numark, Hercules...).
    TwosComplement,
    /// Doesn't count: says where the wheel is, 0 to 127 and round again.
    Absolute,
    /// The same in 14 bits: the coarse half on the binding's control
    /// change, the fine half on this one (on the same channel), straight
    /// after it. (Denon's Prime units.)
    Absolute14 { fine: u8 },
}

impl RelMode {
    /// How far a message with this value turns a control that counts. None
    /// for one that says where it is (see [`wheel::Position`]).
    pub fn ticks(self, v: u8) -> Option<i32> {
        let v = v as i32;
        match self {
            RelMode::Offset64 => Some(v - 64),
            RelMode::TwosComplement => Some(if v < 64 { v } else { v - 128 }),
            RelMode::Absolute | RelMode::Absolute14 { .. } => None,
        }
    }

    /// Whether it says where the wheel is, instead of counting.
    pub fn is_position(self) -> bool {
        matches!(self, RelMode::Absolute | RelMode::Absolute14 { .. })
    }

    /// The same control, counting as the mapping screen's 1/127 box says. A
    /// control that says where it is doesn't count.
    pub fn counting(self, one_127: bool) -> RelMode {
        match self {
            p if p.is_position() => p,
            _ if one_127 => RelMode::TwosComplement,
            _ => RelMode::Offset64,
        }
    }

    /// "counts 1 and 127".
    pub fn label(self) -> String {
        match self {
            RelMode::Offset64 => "counts around 64".into(),
            RelMode::TwosComplement => "counts 1 and 127".into(),
            RelMode::Absolute => "says where it is, 0 to 127".into(),
            RelMode::Absolute14 { fine } => {
                format!("says where it is, 14 bits with CC {fine:#04x}")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub trigger: Trigger,
    pub target: Target,
    #[serde(default)]
    pub invert: bool,
    #[serde(default)]
    pub rel: RelMode,
    /// SHIFT + this control: only while a [`Target::Shift`] button is held.
    /// Then it replaces the control's bindings without SHIFT; a control
    /// with no SHIFT + binding does the same with SHIFT held.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shift: bool,
    /// Only while the target's deck is in this pad mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PadMode>,
    /// What its light is sent, lit and unlit, instead of 127 and 0 (Denon
    /// buttons are dim at 1, and their pads take a colour number).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<(u8, u8)>,
    /// Only while the target's deck has its side of the controller: for a
    /// controller with two decks' worth of controls whose DECK buttons
    /// ([`Target::DeckSelect`]) don't change what the controls send. The
    /// left side starts on deck A, the right side on deck B.
    #[serde(default, skip_serializing_if = "is_false")]
    pub layered: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Binding {
    /// Whether both can answer the same message: the same button or knob,
    /// both with SHIFT or both without, in a pad mode they share, and not
    /// on two decks that take turns on one side of the controller.
    pub fn overlaps(&self, other: &Binding) -> bool {
        let turns = self.layered
            && other.layered
            && matches!(
                (self.target.deck(), other.target.deck()),
                (Some(a), Some(b)) if a != b && side_of(a) == side_of(b)
            );
        self.trigger == other.trigger
            && self.shift == other.shift
            && (self.mode.is_none() || other.mode.is_none() || self.mode == other.mode)
            && !turns
    }

    /// SHIFT + LOAD, on a controller whose SHIFT Tandem keeps track of.
    fn is_shift_load(&self) -> bool {
        self.shift && matches!(self.target, Target::Eject { .. })
    }

    /// SHIFT + KEY LOCK releasing key sync, on a controller whose SHIFT
    /// Tandem keeps track of.
    fn is_shift_key_release(&self) -> bool {
        self.shift && matches!(self.target, Target::KeySyncOff { .. })
    }

    /// SHIFT + PITCH BEND, the same.
    fn is_shift_range(&self) -> bool {
        self.shift
            && matches!(
                self.target,
                Target::TempoRangeDown { .. } | Target::TempoRangeUp { .. }
            )
    }

    /// The control, and what else it needs: "SHIFT + Note 0x0f · ch 5 (pad
    /// mode: rolls)".
    pub fn label(&self) -> String {
        let shift = if self.shift { "SHIFT + " } else { "" };
        let mut s = match self.mode {
            Some(m) => format!("{shift}{} (pad mode: {})", self.trigger.label(), m.label()),
            None => format!("{shift}{}", self.trigger.label()),
        };
        if let (true, Some(d)) = (self.layered, self.target.deck()) {
            s.push_str(&format!(" (side on deck {})", deck_letter(d as usize)));
        }
        s
    }
}

/// Where a crossfader assign switch's value puts its channel (see
/// [`Target::XfAssign`]): 0 on the crossfader's left, 1 through and 2 on
/// its right, as Mixxx's mappings for the Denon SC Live 4 and Prime 4 read
/// note 0x0F. Any other value is read in thirds of 0 to 127, for a switch
/// sent as a CC (0, 64 and 127).
pub fn xf_side(val: u8) -> XfSide {
    let i = if val <= 2 {
        val
    } else {
        (val as u16 * 3 / 128) as u8
    };
    XfSide::ALL[i.min(2) as usize]
}

/// What a crossfader assign switch says for `side`, sent back to it as its
/// light: the reverse of [`xf_side`].
pub fn xf_value(side: XfSide) -> u8 {
    match side {
        XfSide::A => 0,
        XfSide::Thru => 1,
        XfSide::B => 2,
    }
}

/// The side of a controller a deck plays on: 0 for the left (decks A and
/// C), 1 for the right (B and D).
pub fn side_of(deck: u8) -> usize {
    (deck % 2) as usize
}

/// A level meter on the controller: a control change whose value sets how
/// many of its lights are lit (Pioneer: CC 0x02 on the deck's channel).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeterLight {
    pub channel: u8,
    pub cc: u8,
    /// The deck whose channel level it shows.
    pub deck: u8,
}

/// An FX unit's BEATS indicator: a control change whose value lights the
/// beat count of the deck the unit works (the DDJ-FLX6: CC 0x64 on the
/// unit's channel).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FxBeatLight {
    pub channel: u8,
    pub cc: u8,
    pub unit: u8,
    /// The value for each of [`FX_BEATS`].
    pub values: Vec<u8>,
    /// The value while the unit works no deck, and when Tandem lets go.
    pub dark: u8,
}

/// How many FX units a controller can have.
pub const FX_UNITS: usize = 4;

/// Unit 1 works deck A … unit 4 deck D, unless a preset says otherwise.
fn default_fx_unit_decks() -> [Option<u8>; FX_UNITS] {
    std::array::from_fn(|u| Some(u as u8))
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mapping {
    pub device: String,
    pub bindings: Vec<Binding>,
    /// Pitch-bend strength when turning the jog ring while playing.
    #[serde(default = "one")]
    pub jog_sensitivity: f32,
    /// Scratch distance multiplier (1.0 = one platter turn moves 1.8 s,
    /// like a 33⅓ rpm record).
    #[serde(default = "one")]
    pub scratch_sensitivity: f32,
    /// Jog ticks in one full turn of the platter (measured with the
    /// calibration tool). `None` = unknown, use 720.
    #[serde(default)]
    pub jog_ticks_per_rev: Option<f32>,
    /// Touching the jog platter holds the record (vinyl mode).
    #[serde(default = "yes")]
    pub vinyl: bool,
    /// Name of the built-in preset this mapping started from, if any.
    #[serde(default)]
    pub preset: Option<String>,
    /// Version of that preset when this mapping was saved.
    #[serde(default)]
    pub preset_version: u32,
    /// Channel level meters on the controller (built-in presets only).
    #[serde(default)]
    pub meters: Vec<MeterLight>,
    /// The deck each FX unit works when the controller connects. The
    /// controller can't be asked, so this is how it powers on.
    #[serde(default = "default_fx_unit_decks")]
    pub fx_unit_decks: [Option<u8>; FX_UNITS],
    /// FX units' BEATS indicators (built-in presets only).
    #[serde(default)]
    pub fx_beat_lights: Vec<FxBeatLight>,
    /// Screens that show which deck a side is on (built-in presets only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deck_displays: Vec<DeckDisplay>,
}

/// A controller's screen that shows which deck a side of it is on, where
/// the software has to say so (the Denon SC Live 4's jog wheel screens).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckDisplay {
    /// The side whose deck it shows: 0 left, 1 right.
    pub side: u8,
    pub channel: u8,
    /// The note that sets the number: its velocity is the deck, 1 to 4.
    pub note: u8,
    /// Control changes that show what's around the number, sent 127 (and 0
    /// when Tandem lets go).
    pub frame: Vec<u8>,
}

impl DeckDisplay {
    /// What shows deck number `n`.
    fn number(&self, n: u8) -> [u8; 3] {
        [0x90 | self.channel, self.note, n]
    }

    /// What's around the number, shown or not.
    fn framed(&self, on: bool) -> impl Iterator<Item = [u8; 3]> + '_ {
        let v = if on { 0x7F } else { 0 };
        self.frame
            .iter()
            .map(move |&cc| [0xB0 | self.channel, cc, v])
    }
}

/// When to send the controller's deck numbers (see [`DeckDisplay`]): when a
/// side changes deck, the number again [`DISPLAY_AGAIN`] later (the unit can
/// drop one in a burst of messages), and everything every
/// [`DISPLAY_EVERY`], so a screen never stays wrong.
#[derive(Default)]
pub struct DeckDisplayPace {
    /// What each display was last told, and when; and whether the number
    /// has been sent again since.
    shown: Vec<Option<(u8, f64, bool)>>,
}

/// As Mixxx's Denon SC Live 4 mapping does it.
const DISPLAY_AGAIN: f64 = 0.15;
const DISPLAY_EVERY: f64 = 1.0;

impl DeckDisplayPace {
    /// The messages due `now` (seconds), for these displays and the deck
    /// each side is on.
    pub fn due(&mut self, now: f64, displays: &[DeckDisplay], sides: [u8; 2]) -> Vec<[u8; 3]> {
        self.shown.resize(displays.len(), None);
        let mut out = Vec::new();
        for (d, shown) in displays.iter().zip(&mut self.shown) {
            let n = sides[(d.side as usize).min(1)] + 1;
            match shown {
                Some((was, t, again)) if *was == n && now - *t < DISPLAY_EVERY => {
                    if !*again && now - *t >= DISPLAY_AGAIN {
                        out.push(d.number(n));
                        *again = true;
                    }
                }
                _ => {
                    // Only a change is worth the second number: the next
                    // one a second on is sent anyway.
                    let changed = shown.is_none_or(|(was, _, _)| was != n);
                    out.extend(d.framed(true));
                    out.push(d.number(n));
                    *shown = Some((n, now, !changed));
                }
            }
        }
        out
    }

    /// Something else has written to the screens: send everything again.
    pub fn forget(&mut self) {
        self.shown.clear();
    }

    /// Everything off again, if anything was shown: for when Tandem lets go.
    pub fn dark(&mut self, displays: &[DeckDisplay]) -> Vec<[u8; 3]> {
        let shown = std::mem::take(&mut self.shown);
        displays
            .iter()
            .zip(shown)
            .filter(|(_, s)| s.is_some())
            .flat_map(|(d, _)| d.framed(false).chain([d.number(0)]).collect::<Vec<_>>())
            .collect()
    }
}

/// Bump when built-in presets gain controls; saved mappings pick them up.
pub const PRESET_VERSION: u32 = 16;
/// The first preset version whose decks can take turns on a side's controls
/// (see [`Binding::layered`]): the Denon SC Live 4's.
const FIRST_LAYERED_PRESET: u32 = 14;
/// The first preset version that tells the DDJ-FLX6's SHIFT + SYNC from its
/// SHIFT + MASTER.
const FIRST_FLX6_MASTER_PRESET: u32 = 14;
/// The first preset version with a platter and an edge control for a jog
/// wheel that sends a message of its own for each, and that puts back how a
/// jog wheel counts: until then Learn took every one to count around 64.
const FIRST_SPLIT_JOG_PRESET: u32 = 14;
/// The first preset version with effects: older mappings start their FX
/// units where the preset says.
const FIRST_FX_PRESET: u32 = 13;
/// Up to this preset version, four-deck controllers drove Tandem's two
/// decks: decks 1 and 3 drove A, decks 2 and 4 drove B.
const LAST_TWO_DECK_PRESET: u32 = 6;

impl Mapping {
    pub fn empty(device: &str) -> Self {
        Self {
            device: device.to_string(),
            bindings: Vec::new(),
            jog_sensitivity: 1.0,
            scratch_sensitivity: 1.0,
            jog_ticks_per_rev: None,
            vinyl: true,
            preset: None,
            preset_version: 0,
            meters: Vec::new(),
            fx_unit_decks: default_fx_unit_decks(),
            fx_beat_lights: Vec::new(),
            deck_displays: Vec::new(),
        }
    }

    pub fn ticks_per_rev(&self) -> f64 {
        self.jog_ticks_per_rev.unwrap_or(720.0).max(16.0) as f64
    }

    /// The first control bound to `target` (there may be several).
    pub fn binding_for(&self, target: Target) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.target == target)
    }

    /// Every control bound to `target`.
    pub fn bound(&self, target: Target) -> impl Iterator<Item = &Binding> + '_ {
        self.bindings.iter().filter(move |b| b.target == target)
    }

    /// Whether `target`'s controls aren't exactly the built-in preset's: the
    /// DJ has changed them, added one or taken one away.
    pub fn differs(&self, target: Target, preset: &Mapping) -> bool {
        let mine: Vec<&Binding> = self.bound(target).collect();
        let theirs: Vec<&Binding> = preset.bound(target).collect();
        mine.len() != theirs.len() || theirs.iter().any(|b| !mine.contains(b))
    }

    /// Put `target` back on the built-in preset's controls (on none, if the
    /// preset has none for it), and touch nothing else: a control the DJ has
    /// on something else does both.
    pub fn reset_target(&mut self, target: Target, preset: &Mapping) {
        let at = self.bindings.iter().position(|b| b.target == target);
        let at = at.unwrap_or(self.bindings.len());
        self.bindings.retain(|b| b.target != target);
        self.bindings.splice(at..at, preset.bound(target).cloned());
    }

    /// What else a binding's control does when it's pressed or moved.
    pub fn also(&self, b: &Binding) -> Vec<Target> {
        // (One DECK button for both of a side's decks does one thing.)
        let toggles = |t: Target| {
            matches!(
                (t, b.target),
                (Target::DeckSelect { deck: x }, Target::DeckSelect { deck: y })
                    if side_of(x) == side_of(y)
            )
        };
        let mut also = Vec::new();
        for x in self.bindings.iter().filter(|x| x.overlaps(b)) {
            if x.target != b.target && !toggles(x.target) && !also.contains(&x.target) {
                also.push(x.target);
            }
        }
        also
    }

    /// The tempo fader of deck `deck` that sends `trig`: the one bound to
    /// it, or for a message that's bound to SHIFT + tempo fader, the one
    /// that sends it with SHIFT held. With several tempo faders that's the
    /// one whose own message it's most like (the same channel or number,
    /// then the nearest number, then the one bound first), and each fader
    /// has one such message before any has a second.
    pub(crate) fn fader_behind(&self, deck: u8, trig: Trigger) -> Trigger {
        let on = |target: Target| {
            let mut v: Vec<Trigger> = Vec::new();
            for b in self.bound(target) {
                if !v.contains(&b.trigger) {
                    v.push(b.trigger);
                }
            }
            v
        };
        let faders = on(Target::Tempo { deck });
        let mut shifts = on(Target::TempoShift { deck });
        if !shifts.contains(&trig) {
            shifts.push(trig);
        }
        let mut free = faders.clone();
        for shifted in shifts {
            let like = |f: &&Trigger| {
                let same =
                    (f.channel == shifted.channel) as u8 + (f.number == shifted.number) as u8;
                (2 - same, f.number.abs_diff(shifted.number))
            };
            let mine = if faders.contains(&shifted) {
                shifted
            } else {
                let of = if free.is_empty() { &faders } else { &free };
                match of.iter().min_by_key(like) {
                    Some(f) => *f,
                    None => shifted,
                }
            };
            free.retain(|f| *f != mine);
            if shifted == trig {
                return mine;
            }
        }
        trig
    }

    /// A mapping saved from an older built-in preset: add the controls the
    /// preset has gained since (only on buttons/knobs the user hasn't bound
    /// to something else, with or without SHIFT and in the same pad mode)
    /// and its level meters, keeping calibration and customisations.
    /// Returns how many controls were added.
    pub fn upgrade_from(&mut self, preset: &Mapping) -> usize {
        if self.preset.is_none() || self.preset_version >= preset.preset_version {
            return 0;
        }
        let mut added = 0;
        if self.preset_version < FIRST_FLX6_MASTER_PRESET {
            added += self.move_flx6_shift_sync(preset);
        }
        let split = self.preset_version < FIRST_SPLIT_JOG_PRESET;
        if split {
            added += self.split_jog(preset);
        }
        if self.preset_version <= LAST_TWO_DECK_PRESET {
            added += self.unfold_decks(preset);
        }
        if split {
            added += self.repair_jog(preset);
        }
        if self.preset_version < FIRST_LAYERED_PRESET && preset.bindings.iter().any(|b| b.layered) {
            added += self.take_turns(preset);
        }
        // Only what the DJ has on a control keeps the preset's off it: a
        // DECK button the preset binds to two decks gets both.
        let own = self.bindings.clone();
        // SHIFT + LOAD goes where the DJ has LOAD (`shift_load_ejects`), and
        // SHIFT + KEY LOCK where they have KEY LOCK (`shift_key_releases`),
        // and SHIFT + PITCH BEND where they have PITCH BEND
        // (`shift_bend_ranges`).
        let shift_twin = |b: &&Binding| {
            b.is_shift_load() || b.is_shift_key_release() || b.is_shift_range()
        };
        for b in preset.bindings.iter().filter(|b| !shift_twin(b)) {
            let trigger_used = own.iter().any(|x| x.overlaps(b));
            if !trigger_used {
                self.bindings.push(b.clone());
                added += 1;
            }
        }
        if preset.bindings.iter().any(Binding::is_shift_load) {
            added += self.shift_load_ejects();
        }
        if preset.bindings.iter().any(Binding::is_shift_key_release) {
            added += self.shift_key_releases();
        }
        if preset.bindings.iter().any(Binding::is_shift_range) {
            added += self.shift_bend_ranges();
        }
        for m in &preset.meters {
            if !self
                .meters
                .iter()
                .any(|x| (x.channel, x.cc) == (m.channel, m.cc))
            {
                self.meters.push(*m);
                added += 1;
            }
        }
        for l in &preset.fx_beat_lights {
            if !self
                .fx_beat_lights
                .iter()
                .any(|x| (x.channel, x.cc) == (l.channel, l.cc))
            {
                self.fx_beat_lights.push(l.clone());
                added += 1;
            }
        }
        for d in &preset.deck_displays {
            if !self
                .deck_displays
                .iter()
                .any(|x| (x.channel, x.note) == (d.channel, d.note))
            {
                self.deck_displays.push(d.clone());
                added += 1;
            }
        }
        if self.preset_version < FIRST_FX_PRESET {
            // Saved before there were effects: start the units the way the
            // controller powers on.
            self.fx_unit_decks = preset.fx_unit_decks;
        }
        self.preset_version = preset.preset_version;
        added
    }

    /// A mapping made before Tandem had a built-in preset for this
    /// controller (learned, or written by hand, like the first Denon SC
    /// Live 4 mapping), when at least half its bindings are the preset's:
    /// it becomes the preset, so it picks up the preset's controls now and
    /// later. It keeps the jog calibration and settings, and its invert and
    /// encoder style on the preset's controls (but a jog wheel counts as the
    /// preset says). A button or knob it binds to
    /// something the preset doesn't keeps all its bindings as they were,
    /// instead of the preset's. Returns whether it did.
    pub fn adopt(&mut self, preset: &Mapping) -> bool {
        if self.preset.is_some() || preset.preset.is_none() || self.bindings.is_empty() {
            return false;
        }
        let same = |a: &Binding, b: &Binding| a.trigger == b.trigger && a.target == b.target;
        // SHIFT + it, or it in another pad mode, is a control of the DJ's own.
        let known = |b: &Binding| {
            let own = |p: &Binding| (b.shift && !p.shift) || (b.mode.is_some() && b.mode != p.mode);
            preset.bindings.iter().any(|p| same(p, b) && !own(p))
        };
        if self.bindings.iter().filter(|b| known(b)).count() * 2 < self.bindings.len() {
            return false;
        }
        let own: HashSet<Trigger> = self
            .bindings
            .iter()
            .filter(|b| !known(b))
            .map(|b| b.trigger)
            .collect();
        let mut bindings: Vec<Binding> = preset
            .bindings
            .iter()
            .filter(|p| !own.contains(&p.trigger))
            .map(|p| {
                let mut p = p.clone();
                if let Some(b) = self.bindings.iter().find(|b| same(b, &p)) {
                    p.invert = b.invert;
                    if !p.target.is_jog_turn() {
                        p.rel = b.rel;
                    }
                }
                p
            })
            .collect();
        bindings.extend(
            self.bindings
                .iter()
                .filter(|b| own.contains(&b.trigger))
                .cloned(),
        );
        *self = Mapping {
            device: std::mem::take(&mut self.device),
            bindings,
            jog_sensitivity: self.jog_sensitivity,
            scratch_sensitivity: self.scratch_sensitivity,
            jog_ticks_per_rev: self.jog_ticks_per_rev.or(preset.jog_ticks_per_rev),
            vinyl: self.vinyl,
            ..preset.clone()
        };
        if preset.bindings.iter().any(|b| b.layered) {
            self.take_turns(preset);
        }
        true
    }

    /// A four-deck controller's decks 3 and 4 used to drive Tandem's decks
    /// A and B. Point every binding still doing exactly that at deck C or D,
    /// as the preset now does. Bindings the DJ changed are left alone.
    /// Returns how many moved.
    fn unfold_decks(&mut self, preset: &Mapping) -> usize {
        let mut moved = 0;
        for b in &mut self.bindings {
            let Some(p) = preset.bindings.iter().find(|p| p.trigger == b.trigger) else {
                continue;
            };
            let (Some(old), Some(new)) = (b.target.deck(), p.target.deck()) else {
                continue;
            };
            if new >= 2 && old == new - 2 && b.target.with_deck(new) == p.target {
                b.target = p.target;
                moved += 1;
            }
        }
        moved
    }

    /// The DDJ-FLX6's preset had SHIFT + SYNC on the note its SHIFT + MASTER
    /// sends. Move each of those bindings to the right note, if it's still
    /// exactly the preset's and the DJ has nothing on that note. Returns how
    /// many moved.
    fn move_flx6_shift_sync(&mut self, preset: &Mapping) -> usize {
        let mut moved = 0;
        for p in &preset.bindings {
            if p.trigger.number != FLX6_SHIFT_SYNC || !matches!(p.target, Target::SyncOff { .. }) {
                continue;
            }
            // Up to preset 6, decks 3 and 4 drove A and B.
            let was = |b: &Binding| {
                let mut old = p.clone();
                old.trigger.number = FLX6_SHIFT_MASTER;
                let two = self.preset_version <= LAST_TWO_DECK_PRESET;
                if let Some(d) = p.target.deck().filter(|&d| two && d >= 2) {
                    old.target = p.target.with_deck(d - 2);
                }
                *b == old
            };
            if self.bindings.iter().any(|b| b.overlaps(p)) {
                continue;
            }
            if let Some(i) = self.bindings.iter().position(was) {
                self.bindings[i].trigger = p.trigger;
                moved += 1;
            }
        }
        moved
    }

    /// The preset's jog wheels now have a platter and an edge control. A
    /// binding still doing what the preset's did there (turning the wheel,
    /// from the same message, on the same deck, or the one that deck was
    /// folded onto) does what the preset does now, with its own invert.
    /// Returns how many changed.
    fn split_jog(&mut self, preset: &Mapping) -> usize {
        let folded = self.preset_version <= LAST_TWO_DECK_PRESET;
        let mut changed = 0;
        for b in &mut self.bindings {
            let Target::Jog { deck } = b.target else {
                continue;
            };
            let now = preset.bindings.iter().find(|p| {
                p.trigger == b.trigger
                    && p.target.is_jog_turn()
                    && p.target
                        .deck()
                        .is_some_and(|d| d == deck || (folded && side_of(d) == deck as usize))
            });
            if let Some(p) = now.map(|p| p.target.with_deck(deck)) {
                changed += usize::from(p != b.target);
                b.target = p;
            }
        }
        changed
    }

    /// How a wheel counts is a fact about the controller, and Learn used to
    /// get it wrong: a jog wheel bound where the preset has it counts as the
    /// preset says (its invert and the calibration stay). A turn of the
    /// wheel learned as its touch sensor can't work, and neither can the
    /// fine half of its position: those are given up to the preset. A wheel
    /// bound to any other message is the DJ's own choice. Returns how many
    /// changed.
    fn repair_jog(&mut self, preset: &Mapping) -> usize {
        let before = self.bindings.len();
        let turn = |t: Trigger| {
            preset
                .bindings
                .iter()
                .any(|p| p.trigger == t && p.target.is_jog_turn())
        };
        let half = |t: Trigger| {
            preset.bindings.iter().any(|p| {
                p.target.is_jog_turn()
                    && p.trigger.channel == t.channel
                    && t.kind == MidiKind::Cc
                    && p.rel == RelMode::Absolute14 { fine: t.number }
            })
        };
        self.bindings.retain(|b| match b.target {
            Target::JogTouch { .. } => !turn(b.trigger) && !half(b.trigger),
            t => !(t.is_jog_turn() && half(b.trigger)),
        });
        let mut changed = before - self.bindings.len();
        for b in self.bindings.iter_mut().filter(|b| b.target.is_jog_turn()) {
            let own = preset
                .bindings
                .iter()
                .find(|p| p.trigger == b.trigger && p.target == b.target);
            if let Some(p) = own.filter(|p| p.rel != b.rel) {
                b.rel = p.rel;
                changed += 1;
            }
        }
        changed
    }

    /// The preset's decks now take turns on each side's controls, switched
    /// by its DECK buttons. What this mapping has on deck A's or B's
    /// controls, the DJ's own choices included, does the same for deck C or
    /// D, where nothing else is on the control. A DECK button bound to
    /// something on deck C or D, from when the preset had no use for it, is
    /// given up to the preset; one bound to anything else keeps it. Returns
    /// how many controls changed.
    fn take_turns(&mut self, preset: &Mapping) -> usize {
        let mut changed = 0;
        let deck_select = |t: &Target| matches!(t, Target::DeckSelect { .. });
        let before = self.bindings.len();
        self.bindings.retain(|b| {
            deck_select(&b.target)
                || b.target.deck().is_none_or(|d| d < 2)
                || !preset
                    .bindings
                    .iter()
                    .any(|p| deck_select(&p.target) && p.trigger == b.trigger)
        });
        changed += before - self.bindings.len();
        let own = self.bindings.clone();
        for p in preset.bindings.iter().filter(|p| deck_select(&p.target)) {
            if !own.iter().any(|b| b.overlaps(p)) {
                self.bindings.push(p.clone());
                changed += 1;
            }
        }
        for b in &mut self.bindings {
            // A control learned for what the preset has on it now gets the
            // preset's light.
            let p = preset.bindings.iter().find(|p| {
                p.trigger == b.trigger
                    && p.target == b.target
                    && p.shift == b.shift
                    && p.mode == b.mode
            });
            b.light = b.light.or(p.and_then(|p| p.light));
            if b.target.deck().is_some_and(|d| d < 2) && b.target.takes_turns() {
                b.layered = true;
            }
        }
        let copies: Vec<Binding> = self
            .bindings
            .iter()
            .filter(|b| b.layered)
            .filter_map(|b| {
                let deck = b.target.deck().filter(|&d| d < 2)?;
                let mut c = b.clone();
                c.target = b.target.with_deck(deck + 2);
                Some(c)
            })
            .collect();
        // (A control with two bindings gets both.)
        let own = self.bindings.clone();
        for c in copies {
            if !own.iter().any(|b| b.overlaps(&c)) {
                self.bindings.push(c);
                changed += 1;
            }
        }
        changed
    }

    /// The preset ejects with SHIFT + LOAD, and Tandem keeps track of SHIFT:
    /// SHIFT + each LOAD button of this mapping, wherever the DJ put it,
    /// ejects the deck it loads, unless the DJ has something on that
    /// already. Returns how many were added.
    fn shift_load_ejects(&mut self) -> usize {
        let ejects: Vec<Binding> = self
            .bindings
            .iter()
            .filter(|b| !b.shift)
            .filter_map(|b| match b.target {
                Target::Load { deck } => Some(Binding {
                    target: Target::Eject { deck },
                    shift: true,
                    light: None,
                    ..b.clone()
                }),
                _ => None,
            })
            .collect();
        let own = self.bindings.clone();
        let before = own.len();
        self.bindings.extend(
            ejects
                .into_iter()
                .filter(|e| !own.iter().any(|b| b.overlaps(e))),
        );
        self.bindings.len() - before
    }

    /// The preset releases key sync with SHIFT + KEY LOCK: SHIFT + each of
    /// this mapping's KEY LOCK buttons that do key sync too releases it on
    /// that deck, unless the DJ has something on that already. A button the
    /// DJ uses for something else keeps doing it with SHIFT. Returns how
    /// many were added.
    fn shift_key_releases(&mut self) -> usize {
        let releases: Vec<Binding> = self
            .bindings
            .iter()
            .filter(|b| !b.shift)
            .filter_map(|b| match b.target {
                Target::KeyLockOrSync { deck } => Some(Binding {
                    target: Target::KeySyncOff { deck },
                    shift: true,
                    light: None,
                    ..b.clone()
                }),
                _ => None,
            })
            .collect();
        let own = self.bindings.clone();
        let before = own.len();
        self.bindings.extend(
            releases
                .into_iter()
                .filter(|r| !own.iter().any(|b| b.overlaps(r))),
        );
        self.bindings.len() - before
    }

    /// The preset steps the tempo range with SHIFT + PITCH BEND, and Tandem
    /// keeps track of SHIFT: SHIFT + each pitch bend button of this mapping,
    /// wherever the DJ put it, makes its deck's tempo fader reach less far
    /// (−) or further (+), unless the DJ has something on that already.
    /// Returns how many were added.
    pub(crate) fn shift_bend_ranges(&mut self) -> usize {
        let ranges: Vec<Binding> = self
            .bindings
            .iter()
            .filter(|b| !b.shift)
            .filter_map(|b| {
                let target = match b.target {
                    Target::BendDown { deck } => Target::TempoRangeDown { deck },
                    Target::BendUp { deck } => Target::TempoRangeUp { deck },
                    _ => return None,
                };
                Some(Binding {
                    target,
                    shift: true,
                    light: None,
                    ..b.clone()
                })
            })
            .collect();
        let own = self.bindings.clone();
        let before = own.len();
        self.bindings.extend(
            ranges
                .into_iter()
                .filter(|r| !own.iter().any(|b| b.overlaps(r))),
        );
        self.bindings.len() - before
    }

    pub(crate) fn bind(&mut self, trigger: Trigger, target: Target) -> &mut Binding {
        self.bindings.push(Binding {
            trigger,
            target,
            invert: false,
            rel: RelMode::Offset64,
            shift: false,
            mode: None,
            light: None,
            layered: false,
        });
        self.bindings.last_mut().unwrap()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawMidi {
    NoteOn { ch: u8, note: u8, vel: u8 },
    NoteOff { ch: u8, note: u8 },
    Cc { ch: u8, cc: u8, val: u8 },
    PitchBend { ch: u8, val: u16 },
}

pub fn parse(bytes: &[u8]) -> Option<RawMidi> {
    let status = *bytes.first()?;
    let ch = status & 0x0f;
    let d1 = *bytes.get(1).unwrap_or(&0) & 0x7f;
    let d2 = *bytes.get(2).unwrap_or(&0) & 0x7f;
    match status & 0xf0 {
        0x90 if d2 > 0 => Some(RawMidi::NoteOn {
            ch,
            note: d1,
            vel: d2,
        }),
        0x90 | 0x80 => Some(RawMidi::NoteOff { ch, note: d1 }),
        0xb0 => Some(RawMidi::Cc {
            ch,
            cc: d1,
            val: d2,
        }),
        0xe0 => Some(RawMidi::PitchBend {
            ch,
            val: ((d2 as u16) << 7) | d1 as u16,
        }),
        _ => None,
    }
}

impl RawMidi {
    pub fn label(&self) -> String {
        match *self {
            RawMidi::NoteOn { ch, note, vel } => {
                format!("Note {note:#04x} on ({vel}) · ch {}", ch + 1)
            }
            RawMidi::NoteOff { ch, note } => format!("Note {note:#04x} off · ch {}", ch + 1),
            RawMidi::Cc { ch, cc, val } => format!("CC {cc:#04x} = {val} · ch {}", ch + 1),
            RawMidi::PitchBend { ch, val } => format!("Pitch bend {val} · ch {}", ch + 1),
        }
    }
}

/// What the app should do in response to a MIDI message.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiOut {
    Action(Action),
    TogglePfl(u8),
    CueMix(f32),
    HeadphoneLevel(f32),
    MasterLevel(f32),
    Browse(i32),
    BrowsePress,
    BrowseBack,
    LoadSelected(u8),
    /// A deck's tempo fader range is `range` now (SHIFT + PITCH BEND), for
    /// the app to save and show. Sent at the ends too, where it stays.
    TempoRange {
        deck: u8,
        range: f64,
    },
    Learned(Binding),
    /// A control was to be added to a target ([`MidiEngine::learn_adds`])
    /// that it does already.
    AlreadyBound(Binding),
}

/// Which of this booth's outputs play through the controller's own sound
/// card. A controller's MASTER and HEADPHONE LEVEL knobs also turn its own
/// outputs up and down, in hardware: there they leave Tandem's levels
/// alone, or the sound would be turned down twice. Through any other sound
/// card (the PC's speakers, a headset), they set Tandem's levels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControllerCard {
    /// The master output plays through it.
    pub master: bool,
    /// The headphone output plays through it.
    pub phones: bool,
    /// The headphones play through its jack, and it blends cue and master
    /// for them itself: its HEADPHONES MIX knob works on the sound card
    /// (see [`mixes_own_phones`]). The app sets it from the audio routing.
    pub phones_mix: bool,
}

impl ControllerCard {
    /// For the controller on MIDI port `port`, with the master and the
    /// headphones on the sound cards named `master` and `phones`.
    pub fn find(port: Option<&str>, master: Option<&str>, phones: Option<&str>) -> Self {
        let on = |device: Option<&str>| match (port, device) {
            (Some(p), Some(d)) => is_controller_card(p, d),
            _ => false,
        };
        Self {
            master: on(master),
            phones: on(phones),
            phones_mix: false,
        }
    }

    /// The controller sets this level (or mix) itself, on its own sound card.
    pub fn sets(&self, target: Target) -> bool {
        match target {
            Target::MasterLevel => self.master,
            Target::HeadphoneLevel => self.phones,
            Target::CueMix => self.phones_mix,
            _ => false,
        }
    }
}

/// The stereo pair a DJ controller's headphone jack plays (channels 3/4).
pub const CONTROLLER_PHONES_PAIR: u16 = 1;

/// If `device` is the sound card of a controller that mixes its own
/// headphones, the controller's name. These play the jack from channels 3/4
/// and blend in the master themselves: the HEADPHONES MIX knob turns
/// channels 3/4 down in hardware and MASTER CUE adds the master, so Tandem
/// sends them only the cued decks. Measured on a DDJ-FLX6; Mixxx's manuals
/// say the same of the DDJ-400 and FLX4.
pub fn mixes_own_phones(device: &str) -> Option<&'static str> {
    ["DDJ-FLX6", "DDJ-FLX4", "DDJ-400"]
        .into_iter()
        .find(|model| is_controller_card(model, device))
}

/// Whether the sound card `device` is the one built into the controller on
/// MIDI port `port`. Windows names a controller's sound card after it: the
/// DDJ-FLX6's MIDI port is "DDJ-FLX6" and its sound card "Line (DDJ-FLX6)".
/// So it is when the card's name contains the port's, ignoring case,
/// spaces and punctuation, Windows' "2- " prefix and a "MIDI" at the end.
pub fn is_controller_card(port: &str, device: &str) -> bool {
    let squash = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let port = match port.split_once("- ") {
        Some((n, rest)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => port,
    };
    // "… MIDI" or "… MIDI 1": the sound card won't say MIDI.
    let mut words: Vec<&str> = port.split_whitespace().collect();
    let midi = |w: &str| w.eq_ignore_ascii_case("midi");
    let number = |w: &str| w.chars().all(|c| c.is_ascii_digit());
    match words[..] {
        [_, .., m, n] if midi(m) && number(n) => words.truncate(words.len() - 2),
        [_, .., m] if midi(m) => words.truncate(words.len() - 1),
        _ => {}
    }
    let key = squash(&words.concat());
    // Long enough not to be a generic word ("USB MIDI" is "usb").
    key.len() >= 4 && squash(device).contains(&key)
}

/// One control on a target: where it is, and whether it's in control. A
/// target with several controls has one of these for each.
#[derive(Clone, Copy, Debug)]
struct Takeover {
    trigger: Trigger,
    /// When it last said where it is (shared time, us).
    at: i64,
    /// Its reading is the first since another control on the target was
    /// heard, and it was still meanwhile (see [`MidiEngine::heard`]).
    back: bool,
    engaged: bool,
    last_sent: Option<f32>,
    last_hw: Option<f32>,
    /// Tempo fader only: how far (in tempo) it has moved past the room's
    /// limit, up to one coarse step (see [`MidiEngine::tempo_fader`]).
    past_limit: f64,
    /// Tempo fader only: where it was, and the deck's tempo, when the range
    /// changed under a deck that was on it (see [`fader_at`]).
    curve: Option<(f32, f64)>,
    /// Readings still to come that only say where the control is: the
    /// tempo fader's after a DECK button gave it this deck back, an effect
    /// knob's after FX SELECT moved onto its slot.
    relearn: u8,
    /// The last relearned reading was a coarse half, so a fine half
    /// straight after it is part of it. (Right after connecting, a 14-bit
    /// control isn't known to be one until its first fine half.)
    relearn_fine: bool,
}

impl Takeover {
    fn new(trigger: Trigger) -> Self {
        Self {
            trigger,
            at: 0,
            back: false,
            engaged: false,
            last_sent: None,
            last_hw: None,
            past_limit: 0.0,
            curve: None,
            relearn: 0,
            relearn_fine: false,
        }
    }
}

/// What Learn has heard so far: a jog wheel is only learned once its
/// messages show how it counts, and a button that sends control changes
/// once it's let go.
#[derive(Default)]
struct Gathered {
    target: Option<Target>,
    wheel: Vec<wheel::Msg>,
    /// Touch sensors of the target's deck with a hand on them.
    hand: HashSet<Trigger>,
    /// Control changes heard for a button: the value pressed and when, and
    /// whether it has sent others.
    pressed: HashMap<Trigger, (u8, i64, bool)>,
    /// What to tell the DJ meanwhile.
    note: Option<String>,
}

pub struct MidiEngine {
    pub mapping: Mapping,
    /// Set by the mapping screen; the next matching control you touch gets
    /// bound, instead of the target's controls.
    pub learn: Option<Target>,
    /// The control being learned joins the target's others, rather than
    /// replacing them.
    pub learn_adds: bool,
    /// The step-by-step setup, while it's open: it takes every message, and
    /// nothing reaches the room.
    pub wizard: Option<Wizard>,
    /// Each deck's tempo fader range (this DJ's setting): 0.08 is ±8%.
    tempo_ranges: [f64; DECKS],
    /// LOOP IN and OUT snap to the beatgrid (this DJ's setting).
    pub quantize_loops: bool,
    pub last_message: Option<String>,
    /// Which outputs play through the controller's own sound card (the app
    /// keeps it up to date).
    pub card: ControllerCard,
    /// Every control heard on each target, the one heard last at the end.
    takeover: HashMap<Target, Vec<Takeover>>,
    msb: HashMap<(u8, u8), u8>,
    lsb: HashMap<(u8, u8), u8>,
    /// (channel, coarse CC) pairs seen sending a fine half on CC+32.
    hires: HashSet<(u8, u8)>,
    /// Scratch / search movement (seconds) not yet sent, per deck.
    jog_pos: [f64; DECKS],
    /// Jog ring ticks since the last pitch-bend update, per deck.
    ring_ticks: [i32; DECKS],
    /// Pitch bend currently applied from the jog ring, per deck.
    ring_bend: [f64; DECKS],
    /// While calibrating: net jog ticks counted so far.
    pub calibration: Option<i64>,
    /// Shared time (us) of the MIDI message being handled.
    now: i64,
    /// Scratch movement in the last moments, per deck: (time, seconds of
    /// track). How fast the hand was going when it let go sets the spin.
    hand: [VecDeque<(i64, f64)>; DECKS],
    /// Per deck, after the hand let go of the platter: (when, last tick
    /// since). The platter turns on by itself for a moment.
    free: [Option<(i64, i64)>; DECKS],
    /// Per deck, while a platter without a touch sensor holds the record:
    /// when it last turned (see [`MidiEngine::let_go_still`]).
    hold: [Option<i64>; DECKS],
    /// Where each wheel that says where it is was last (by what it's bound
    /// to), and when a deck's [`Target::Jog`] last heard from one.
    positions: HashMap<Trigger, Position>,
    position_heard: [Option<i64>; DECKS],
    /// What has been heard for the control being learned.
    gathered: Gathered,
    /// Roll pads held, per deck, the latest last (sizes, see [`ROLLS`]).
    rolls: [Vec<u8>; DECKS],
    /// Each deck's pad mode, set by [`Target::PadMode`] buttons.
    pad_modes: [PadMode; DECKS],
    /// Each deck's vinyl mode (see [`MidiEngine::vinyl`]), set by
    /// [`Target::Vinyl`] buttons and on screen. Every deck starts as the
    /// mapping's [`Mapping::vinyl`] says.
    vinyl: [bool; DECKS],
    /// The deck each side of the controller is on (left, right), set by
    /// [`Target::DeckSelect`] buttons.
    sides: [u8; 2],
    /// [`Target::Shift`] buttons held.
    shift: HashSet<Trigger>,
    /// When each deck's [`Target::KeyLockOrSync`] button was pressed, while
    /// it's held and holding it hasn't turned key sync on yet.
    key_hold: [Option<i64>; DECKS],
    /// Buttons held, and what pressing them did: letting go goes to the
    /// same targets, even if SHIFT or the pad mode changed in between (a
    /// roll always ends when its pad is let go). What two of them hold ends
    /// with the last one let go.
    held: HashMap<Trigger, Vec<Target>>,
    /// The deck whose effects each FX unit works (None: nothing). The room
    /// never sees units: only the actions they send.
    fx_deck: [Option<u8>; FX_UNITS],
    /// Lights (status, number) the controller thread should send again
    /// even if they haven't changed: a controller that shows only the
    /// selected slot's lights may have ignored them (see
    /// [`MidiEngine::take_resend`]).
    resend: Vec<(u8, u8)>,
}

/// Where a mapping's FX units start (decks past D work nothing).
/// The Denon SC Live 4's built-in mapping as it was up to preset 13: decks
/// A and B only, and no DECK buttons, SHIFT + LOAD or Sweep FX buttons.
#[cfg(test)]
pub(crate) fn sc_live_4_preset_13() -> Mapping {
    let mut m = sc_live_4_preset_14();
    m.preset_version = 13;
    m.deck_displays.clear();
    m.bindings.retain(|b| {
        !matches!(
            b.target,
            Target::DeckSelect { .. }
                | Target::Eject { .. }
                | Target::TempoRangeDown { .. }
                | Target::TempoRangeUp { .. }
                | Target::SweepFx { .. }
        ) && b.target.deck().is_none_or(|d| d < 2)
            && !b.rel.is_position()
    });
    for b in &mut m.bindings {
        b.layered = false;
    }
    m
}

/// The Denon SC Live 4's built-in mapping as it was at preset 14: no KEY
/// LOCK / KEY SYNC, no SHIFT + PITCH BEND for the tempo range, and no Sweep
/// FX buttons.
#[cfg(test)]
pub(crate) fn sc_live_4_preset_14() -> Mapping {
    let mut m = sc_live_4_preset_15();
    m.preset_version = 14;
    m.bindings.retain(|b| {
        !matches!(
            b.target,
            Target::KeyLockOrSync { .. }
                | Target::KeySyncOff { .. }
                | Target::TempoRangeDown { .. }
                | Target::TempoRangeUp { .. }
                | Target::SweepFx { .. }
        )
    });
    m
}

/// A built-in mapping as it was at preset 15: no VINYL buttons and no
/// crossfader assign.
#[cfg(test)]
pub(crate) fn preset_15(port: &str) -> Mapping {
    let mut m = builtin_preset(port).unwrap();
    m.preset_version = 15;
    m.bindings
        .retain(|b| !matches!(b.target, Target::Vinyl { .. } | Target::XfAssign { .. }));
    m
}

/// The Denon SC Live 4's built-in mapping as it was at preset 15.
#[cfg(test)]
pub(crate) fn sc_live_4_preset_15() -> Mapping {
    preset_15("SC LIVE 4")
}

/// A built-in mapping as it was up to preset 13, when a wheel's platter and
/// edge were one target.
#[cfg(test)]
pub(crate) fn preset_13(port: &str) -> Mapping {
    let mut m = builtin_preset(port).unwrap();
    m.preset_version = 13;
    for b in &mut m.bindings {
        if let Target::JogPlatter { deck } | Target::JogEdge { deck } = b.target {
            b.target = Target::Jog { deck };
        }
    }
    m
}

fn mapping_fx_decks(m: &Mapping) -> [Option<u8>; FX_UNITS] {
    m.fx_unit_decks.map(|d| d.filter(|&d| (d as usize) < DECKS))
}

/// The jog wheel control a binding works as, if it's one: one message bound
/// to a deck's platter and its edge is one message for both. `None` for
/// anything else, and for all but the first of a deck's: the wheel moves the
/// deck once.
fn jog_part(bindings: &[Binding], b: &Binding) -> Option<Target> {
    let deck = b.target.deck().filter(|_| b.target.is_jog_turn())?;
    let mut same = bindings
        .iter()
        .filter(|x| x.target.is_jog_turn() && x.target.deck() == Some(deck));
    let first = same.next().is_some_and(|x| std::ptr::eq(x, b));
    first.then(|| {
        if same.all(|x| x.target == b.target) {
            b.target
        } else {
            Target::Jog { deck }
        }
    })
}

/// Tempo fader ranges for [`MidiEngine::new`]: one for every deck, or one
/// each.
pub trait TempoRanges {
    fn per_deck(self) -> [f64; DECKS];
}

impl TempoRanges for f64 {
    fn per_deck(self) -> [f64; DECKS] {
        [self; DECKS]
    }
}

impl TempoRanges for [f64; DECKS] {
    fn per_deck(self) -> [f64; DECKS] {
        self
    }
}

/// Closer than this (0.05%), a tempo fader is on its deck's tempo.
const ON_FADER: f64 = 0.0005;

/// The tempo a tempo fader at `v` (0..1) gives on range `range`: 0% in the
/// middle. `curve`: where the fader was when its range last changed under a
/// deck that was on it, and the deck's tempo then (see
/// [`MidiEngine::set_tempo_range`]). The range changed, the tempo didn't, so
/// from there to the middle the fader still takes the tempo to 0% as it did,
/// and beyond it the new range carries on from that tempo. On the other
/// side of the middle it's the new range alone.
fn fader_at(range: f64, curve: Option<(f32, f64)>, v: f32) -> f64 {
    let v = v as f64;
    let plain = 1.0 + (v - 0.5) * 2.0 * range;
    let Some((p, tempo)) = curve else {
        return plain;
    };
    let p = p as f64;
    if (v - 0.5) * (p - 0.5) <= 0.0 {
        plain
    } else if (v - 0.5).abs() <= (p - 0.5).abs() {
        1.0 + (tempo - 1.0) * (v - 0.5) / (p - 0.5)
    } else {
        tempo + (v - p) * 2.0 * range
    }
}

/// The curve a range change to `range` leaves a tempo fader at `p` on, with
/// its deck on it at `tempo`: none where the new range puts the tempo there
/// anyway, or the tempo is 0% (the fader is in the middle). The tempo is on
/// the fader's side of 0%, so the middle can stay 0% without a jump.
fn curve_through(p: f32, tempo: f64, range: f64) -> Option<(f32, f64)> {
    let side = p as f64 - 0.5;
    let plain = 1.0 + side * 2.0 * range;
    ((plain - tempo).abs() >= ON_FADER && side * (tempo - 1.0) > 0.0).then_some((p, tempo))
}

/// A 7-bit tempo fader's reading (0..127) as 0..1, with its middle, 64,
/// exactly at 0.5: below it in 64 steps, above it in 63, as Mixxx reads
/// one. Read as 64 / 127, the middle would be +0.06% on a ±8% range and
/// +0.8% on ±100%. (A 14-bit fader's middle, 8192, is within 0.01%.)
fn centred(raw: u8) -> f32 {
    if raw <= 64 {
        raw as f32 / 128.0
    } else {
        0.5 + (raw - 64) as f32 / 126.0
    }
}

const BEND: f64 = 0.04;
/// Ticks a position may always jump by (see [`MidiEngine::position`]).
const SMALLEST_JUMP: f64 = 64.0;
/// One platter turn at 33⅓ rpm: 1.8 s of audio.
const SECONDS_PER_TURN: f64 = 60.0 / (100.0 / 3.0);
/// Jog-ring pitch bend: turning the ring at one turn per second speeds the
/// track up by this fraction (10%). A gentle quarter-turn nudge over a
/// second shifts the track by about 25 ms.
const BEND_PER_TURN_PER_SEC: f64 = 0.10;
/// Letting go of the platter, the hand's speed is taken over this long.
const HAND_WINDOW_US: i64 = 20_000;
/// A platter that has sent nothing for this long has stopped.
const PLATTER_STILL_US: i64 = 50_000;
/// Longest a released platter is left to turn by itself.
const FREEWHEEL_MAX_US: i64 = 2_000_000;
/// A fader or knob that has sent nothing for this long has been left alone.
const CONTROL_STILL_US: i64 = 200_000;
/// Further than this between two readings, a fader or knob was moved
/// meanwhile without saying so.
const CONTROL_STEP: f32 = 0.1;
/// A platter without a touch sensor has been let go of once it has been
/// still this long: longer than a scratch takes to turn round.
const HOLD_STILL_US: i64 = 100_000;
/// How fast it was going as it stopped is taken over this long at the end.
const HAND_END_US: i64 = 8_000;
/// A deck that hears a wheel say where it is doesn't count its ticks too,
/// for a controller that sends both.
const POSITION_HEARD_US: i64 = 250_000;
/// Learn reads a wheel from its last messages, this many, without a pause
/// this long.
const LEARN_MESSAGES: usize = 400;
const LEARN_PAUSE_US: i64 = 3_000_000;
/// How long a button that sends control changes is held down, at least.
const PRESS_US: i64 = 15_000;
/// Holding a [`Target::KeyLockOrSync`] button this long turns key sync on;
/// let go sooner, it was a tap. (Mixxx's SC Live 4 mapping takes half a
/// second for a hold.)
const KEY_HOLD_US: i64 = 500_000;

impl MidiEngine {
    pub fn new(mapping: Mapping, tempo_ranges: impl TempoRanges) -> Self {
        Self {
            learn: None,
            learn_adds: false,
            wizard: None,
            tempo_ranges: tempo_ranges.per_deck(),
            quantize_loops: true,
            last_message: None,
            card: ControllerCard::default(),
            takeover: HashMap::new(),
            msb: HashMap::new(),
            lsb: HashMap::new(),
            hires: HashSet::new(),
            jog_pos: [0.0; DECKS],
            ring_ticks: [0; DECKS],
            ring_bend: [0.0; DECKS],
            calibration: None,
            now: 0,
            hand: std::array::from_fn(|_| VecDeque::new()),
            free: [None; DECKS],
            hold: [None; DECKS],
            positions: HashMap::new(),
            position_heard: [None; DECKS],
            gathered: Gathered::default(),
            rolls: std::array::from_fn(|_| Vec::new()),
            pad_modes: [PadMode::default(); DECKS],
            vinyl: [mapping.vinyl; DECKS],
            sides: [0, 1],
            shift: HashSet::new(),
            key_hold: [None; DECKS],
            held: HashMap::new(),
            fx_deck: mapping_fx_decks(&mapping),
            resend: Vec::new(),
            mapping,
        }
    }

    /// Use another mapping (a controller just connected): nothing held,
    /// every deck's pads on hot cues and in the mapping's vinyl mode, the
    /// sides on decks A and B, the FX units where it powers on.
    pub fn load(&mut self, mapping: Mapping) {
        self.fx_deck = mapping_fx_decks(&mapping);
        self.vinyl = [mapping.vinyl; DECKS];
        self.edit(|m| *m = mapping);
        self.learn = None;
        self.wizard = None;
        self.positions.clear();
        self.pad_modes = [PadMode::default(); DECKS];
        self.sides = [0, 1];
        self.shift.clear();
        self.key_hold = [None; DECKS];
        self.held.clear();
        self.resend.clear();
    }

    /// Change the mapping in use, and forget where the controls were that
    /// no longer work what they did.
    pub fn edit(&mut self, change: impl FnOnce(&mut Mapping)) {
        change(&mut self.mapping);
        let bindings = &self.mapping.bindings;
        self.takeover.retain(|target, controls| {
            controls.retain(|t| {
                bindings.iter().any(|b| {
                    b.trigger == t.trigger
                        && match (b.target, *target) {
                            // Both keep their state under these targets.
                            (Target::TempoShift { deck }, Target::Tempo { deck: d }) => deck == d,
                            (Target::FxDepthAll { unit }, Target::FxDepth { unit: u, .. }) => {
                                unit == u
                            }
                            (a, b) => a == b,
                        }
                })
            });
            !controls.is_empty()
        });
    }

    /// The deck FX unit `unit` works, if any.
    pub fn fx_unit_deck(&self, unit: u8) -> Option<u8> {
        self.fx_deck.get(unit as usize).copied().flatten()
    }

    /// Lights to send again whether or not they've changed: the controller
    /// thread forgets what it last sent them.
    pub fn take_resend(&mut self) -> Vec<(u8, u8)> {
        std::mem::take(&mut self.resend)
    }

    /// Deck `deck`'s pad mode.
    pub fn pad_mode(&self, deck: u8) -> PadMode {
        self.pad_modes
            .get(deck as usize)
            .copied()
            .unwrap_or_default()
    }

    /// Whether deck `deck` is in vinyl mode: a hand on top of its jog
    /// wheel holds the record, so turning it scratches. Off, the wheel only
    /// nudges a playing deck and searches a paused one. This booth's
    /// setting, for each deck: the room never sees it.
    pub fn vinyl(&self, deck: u8) -> bool {
        self.vinyl
            .get(deck as usize)
            .copied()
            .unwrap_or(self.mapping.vinyl)
    }

    /// Turn deck `deck`'s vinyl mode on or off (its VINYL button, or the
    /// one on screen). A record already held stays held until the hand
    /// lets go of it.
    pub fn set_vinyl(&mut self, deck: u8, on: bool) {
        if let Some(v) = self.vinyl.get_mut(deck as usize) {
            *v = on;
        }
    }

    /// Every deck's vinyl mode, and the mapping's, which every deck starts
    /// in (the Vinyl mode setting).
    pub fn set_vinyl_all(&mut self, on: bool) {
        self.mapping.vinyl = on;
        self.vinyl = [on; DECKS];
    }

    /// True while a [`Target::Shift`] button is held.
    pub fn shift_held(&self) -> bool {
        !self.shift.is_empty()
    }

    /// Let go of every button held, as if it were let go now: SHIFT, a jog
    /// wheel touched, a cue or a roll held. For when the controller's
    /// messages stop reaching the engine for a while (the DECK button
    /// check), so nothing stays held in the room meanwhile.
    pub fn let_go(&mut self, room: &RoomState) -> Vec<MidiOut> {
        let mut out = Vec::new();
        let held: Vec<Trigger> = self.held.keys().copied().collect();
        for t in held {
            self.button(t, false, room, &mut out);
        }
        for d in 0..DECKS {
            out.extend(self.platter_let_go(d).into_iter().map(MidiOut::Action));
        }
        // Where the wheels turn to meanwhile isn't heard.
        self.positions.clear();
        out
    }

    /// Called every few milliseconds by the controller thread, with the
    /// shared time (us): a platter without a touch sensor that has been
    /// still for a moment has been let go of, and a KEY LOCK button that
    /// does key sync too, held for [`KEY_HOLD_US`], turns key sync on while
    /// it's still held.
    pub fn let_go_still(&mut self, now: i64) -> Vec<Action> {
        let mut out = Vec::new();
        for d in 0..DECKS {
            if self.hold[d].is_some_and(|last| now - last >= HOLD_STILL_US) {
                out.extend(self.platter_let_go(d));
            }
            if self.key_hold[d].is_some_and(|since| now - since >= KEY_HOLD_US) {
                self.key_hold[d] = None;
                out.push(Action::KeySync {
                    deck: d as u8,
                    on: true,
                });
            }
        }
        out
    }

    /// Let go of a deck's platter that has no touch sensor, if it's held:
    /// like a hand lifted off one that has, at the speed it last turned.
    fn platter_let_go(&mut self, d: usize) -> Vec<Action> {
        let Some(last) = self.hold[d].take() else {
            return Vec::new();
        };
        let deck = d as u8;
        let mut out = Vec::new();
        let delta = std::mem::take(&mut self.jog_pos[d]);
        if delta != 0.0 {
            out.push(Action::Nudge { deck, delta });
        }
        // A hand that stops the record has slowed down by its last message;
        // a wheel that goes quiet mid-turn hasn't. (That message ends the
        // window, so one just as long before it isn't part of it.)
        let (all, end) = (
            self.hand_speed(d, last + 1, HAND_WINDOW_US),
            self.hand_speed(d, last + 1, HAND_END_US),
        );
        let spin = if all.abs() <= end.abs() { all } else { end };
        self.hand[d].clear();
        self.free[d] = Some((self.now, self.now));
        out.push(Action::JogTouch {
            deck,
            down: false,
            spin: spin as f32,
        });
        out
    }

    /// The deck a side of the controller (0 left, 1 right) is on.
    pub fn side_deck(&self, side: usize) -> u8 {
        self.sides[side.min(1)]
    }

    /// The decks both sides are on.
    pub fn side_decks(&self) -> [u8; 2] {
        self.sides
    }

    /// Whether a binding's pad mode, if it has one, is its deck's, and its
    /// deck has its side of the controller, if it needs that.
    fn in_mode(&self, b: &Binding) -> bool {
        let Some(deck) = b.target.deck() else {
            return true;
        };
        b.mode.is_none_or(|mode| self.pad_mode(deck) == mode)
            && (!b.layered || self.sides[side_of(deck)] == deck)
    }

    /// The bindings a message on `trig` drives now: those whose deck is in
    /// their pad mode, and while SHIFT is held, the SHIFT + ones if the
    /// control has any (otherwise SHIFT doesn't change what it does). One
    /// for each target, however many the control has on it (a pad bound in
    /// one pad mode and in all of them).
    fn active(&self, trig: Trigger) -> Vec<Binding> {
        let shift = self.shift_held();
        let mut v: Vec<Binding> = self
            .mapping
            .bindings
            .iter()
            .filter(|b| b.trigger == trig && (shift || !b.shift) && self.in_mode(b))
            .cloned()
            .collect();
        if shift && v.iter().any(|b| b.shift) {
            v.retain(|b| b.shift);
        }
        let mut seen = HashSet::new();
        v.retain(|b| seen.insert(b.target));
        v
    }

    /// While learning, SHIFT and the pad mode buttons keep working, so the
    /// DJ can hold SHIFT or pick the pad mode for the control being learned
    /// (unless one of them is what's being learned).
    fn modifier_message(&self, raw: RawMidi, learning: Target) -> bool {
        let trig = match raw {
            RawMidi::NoteOn { ch, note, .. } | RawMidi::NoteOff { ch, note } => {
                Trigger::note(ch, note)
            }
            RawMidi::Cc { ch, cc, .. } => Trigger::cc(ch, cc),
            RawMidi::PitchBend { .. } => return false,
        };
        !learning.is_modifier()
            && self
                .mapping
                .bindings
                .iter()
                .any(|b| b.trigger == trig && b.target.is_modifier())
    }

    /// Called every few milliseconds by the controller thread. Turns the
    /// jog movement gathered since last time into actions: scratch and
    /// search movement as one playhead shift (batched so a 1 kHz jog doesn't
    /// flood the room), and, when `bend_window` (seconds) is given, the jog
    /// ring's speed as a pitch bend that stops when the ring stops.
    pub fn flush(&mut self, bend_window: Option<f64>) -> Vec<Action> {
        let mut out = Vec::new();
        let per_rev = self.mapping.ticks_per_rev();
        for d in 0..DECKS {
            let deck = d as u8;
            if self.jog_pos[d] != 0.0 {
                out.push(Action::Nudge {
                    deck,
                    delta: self.jog_pos[d],
                });
                self.jog_pos[d] = 0.0;
            }
            if let Some(dt) = bend_window {
                let ticks = std::mem::take(&mut self.ring_ticks[d]);
                let prev = self.ring_bend[d];
                let next = if ticks == 0 {
                    let decayed = prev * 0.3;
                    if decayed.abs() < 0.002 {
                        0.0
                    } else {
                        decayed
                    }
                } else {
                    let turns_per_sec = ticks as f64 / per_rev / dt.max(0.001);
                    let target = (turns_per_sec
                        * BEND_PER_TURN_PER_SEC
                        * self.mapping.jog_sensitivity as f64)
                        .clamp(-0.5, 0.5);
                    prev * 0.4 + target * 0.6
                };
                if (next - prev).abs() > 0.001 || (next == 0.0 && prev != 0.0) {
                    self.ring_bend[d] = next;
                    out.push(Action::Bend { deck, bend: next });
                }
            }
        }
        out
    }

    /// Tempo the hardware tempo fader is physically set to, if we've seen it
    /// (with several, the one moved last).
    pub fn hardware_tempo(&self, deck: u8) -> Option<f64> {
        let t = self.moved_last(Target::Tempo { deck })?;
        Some(fader_at(self.tempo_range(deck), t.curve, t.last_hw?))
    }

    /// Deck `deck`'s tempo fader range: 0.08 is ±8%.
    pub fn tempo_range(&self, deck: u8) -> f64 {
        self.tempo_ranges
            .get(deck as usize)
            .copied()
            .unwrap_or(DEFAULT_TEMPO_RANGE)
    }

    /// Give deck `deck`'s tempo fader the range `range`, with the room as
    /// it is in `room`. Returns whether it changed.
    ///
    /// The deck's tempo never moves for it. A fader that was on the tempo
    /// stays on it, and moving it works from there: towards the middle it
    /// still takes the tempo to 0% (at the old range's rate), and away from
    /// it the new range carries on from the tempo the deck has. Once the
    /// fader reaches the middle, the new range is all there is. A fader that
    /// was off the tempo (SYNC, SHIFT + tempo fader, the partner) stays off
    /// it, and moves the tempo by as much as it moves, at the new range. So
    /// at ±8% a fader at +4% (three quarters of the way up), switched to
    /// ±50%, still plays +4%; nudged up, the tempo rises from +4% as fast
    /// as ±50% goes; back in the middle it's 0%.
    pub fn set_tempo_range(&mut self, deck: u8, range: f64, room: &RoomState) -> bool {
        let d = deck as usize;
        let (Some(&old), Some(st)) = (self.tempo_ranges.get(d), room.decks.get(d)) else {
            return false;
        };
        if !range.is_finite() || range <= 0.0 || range == old {
            return false;
        }
        let tempo = st.tempo;
        for t in self
            .takeover
            .get_mut(&Target::Tempo { deck })
            .into_iter()
            .flatten()
        {
            let Some(p) = t.last_hw else { continue };
            let on = (fader_at(old, t.curve, p) - tempo).abs() < ON_FADER;
            t.curve = curve_through(p, tempo, range).filter(|_| on);
            t.past_limit = 0.0;
        }
        self.tempo_ranges[d] = range;
        true
    }

    /// Targets whose hardware control hasn't "picked up" the room value yet:
    /// with several, the one moved last. (Never the tempo fader: it works
    /// relatively instead of waiting.)
    pub fn waiting_for_pickup(&self) -> Vec<Target> {
        self.takeover
            .keys()
            .filter(|k| !matches!(k, Target::Tempo { .. }))
            .filter(|k| {
                self.moved_last(**k)
                    .is_some_and(|t| !t.engaged && t.last_hw.is_some())
            })
            .copied()
            .collect()
    }

    /// The same, for showing the DJ in `room`: without the effect knobs of
    /// slots that are off, which take the knob as it is (see
    /// [`MidiEngine::fx_depth`]).
    pub fn waiting_for_pickup_in(&self, room: &RoomState) -> Vec<Target> {
        let mut waiting = self.waiting_for_pickup();
        waiting.retain(|t| match *t {
            Target::FxDepth { unit, slot } => self
                .fx_unit_deck(unit)
                .and_then(|d| room.decks.get(d as usize))
                .and_then(|d| d.fx.slots.get(slot as usize))
                .is_some_and(|s| s.on),
            _ => true,
        });
        waiting
    }

    fn is_fine_half(&self, ch: u8, cc: u8) -> bool {
        (32..64).contains(&cc)
            && (self.msb.contains_key(&(ch, cc - 32)) || self.hires.contains(&(ch, cc - 32)))
    }

    /// What `target` becomes when it's learned from `trigger`: a jog wheel
    /// whose platter and edge turn out to send the same message has one
    /// control for both.
    fn one_message(&self, target: Target, trigger: Trigger) -> Target {
        let both = |b: &Binding| {
            b.trigger == trigger
                && b.target.is_jog_turn()
                && b.target != target
                && b.target.deck() == target.deck()
        };
        match target {
            Target::JogPlatter { deck } | Target::JogEdge { deck }
                if self.mapping.bindings.iter().any(both) =>
            {
                Target::Jog { deck }
            }
            t => t,
        }
    }

    /// The control to learn for `target` from this message, and how it
    /// counts, once that's clear.
    fn learn_heard(&mut self, raw: RawMidi, t: i64, target: Target) -> Option<(Trigger, RelMode)> {
        if self.gathered.target != Some(target) {
            self.gathered = Gathered {
                target: Some(target),
                ..Gathered::default()
            };
        }
        match (raw, target.kind()) {
            (RawMidi::Cc { ch, cc, val }, TargetKind::Button) => self
                .learn_press(Trigger::cc(ch, cc), val, t)
                .map(|t| (t, RelMode::default())),
            (RawMidi::Cc { ch, cc, val }, TargetKind::Relative) if target == Target::Browse => {
                // An endless knob's clicks: one is enough to tell.
                let rel = match val {
                    1..=30 | 98..=127 => RelMode::TwosComplement,
                    34..=63 | 65..=94 => RelMode::Offset64,
                    _ => return None,
                };
                (!self.is_fine_half(ch, cc)).then(|| (Trigger::cc(ch, cc), rel))
            }
            (_, TargetKind::Relative) => self.learn_wheel(raw, t, target),
            (_, kind) => self
                .learn_trigger(raw, kind)
                .map(|t| (t, RelMode::default())),
        }
    }

    /// A message heard while a jog wheel is being learned: the wheel, once
    /// enough of its messages have come to tell how it counts. A wheel that
    /// says where it is sends what a fader would, so it's only learned when
    /// it comes round past its end, or turns with a hand on its touch sensor.
    fn learn_wheel(&mut self, raw: RawMidi, t: i64, target: Target) -> Option<(Trigger, RelMode)> {
        let Some(m) = wheel::Msg::of(raw, t) else {
            let (on, trig) = match raw {
                RawMidi::NoteOn { ch, note, .. } => (true, Trigger::note(ch, note)),
                RawMidi::NoteOff { ch, note } => (false, Trigger::note(ch, note)),
                _ => return None,
            };
            let touch = |b: &Binding| {
                matches!(b.target, Target::JogTouch { .. })
                    && b.target.deck().map(side_of) == target.deck().map(side_of)
            };
            if on
                && self
                    .mapping
                    .bindings
                    .iter()
                    .any(|b| b.trigger == trig && touch(b))
            {
                self.gathered.hand.insert(trig);
            } else {
                self.gathered.hand.remove(&trig);
            }
            return None;
        };
        let other = self
            .mapping
            .bindings
            .iter()
            .find(|b| b.trigger == m.trigger && b.target.is_absolute());
        if let Some(b) = other {
            self.gathered.note = Some(format!(
                "{} is {}, not a wheel.",
                m.trigger.label(),
                b.target.label()
            ));
            return None;
        }
        let g = &mut self.gathered;
        // Not what was turned for an earlier try.
        if g.wheel.last().is_some_and(|l| m.t - l.t > LEARN_PAUSE_US) {
            g.wheel.clear();
        }
        g.wheel.push(m);
        if g.wheel.len() > LEARN_MESSAGES {
            g.wheel.remove(0);
        }
        let wheels = wheel::read(&g.wheel);
        let hand = !g.hand.is_empty();
        let learned = wheels.iter().find(|w| w.sure() || hand);
        g.note = match (learned, wheels.first()) {
            (Some(_), _) => None,
            (None, Some(w)) => Some(format!(
                "{} {}, as a fader does. If it's the jog wheel, turn it with your hand on \
                 top (map the touch sensor first), or use \"Check the jog wheels…\".",
                w.trigger.label(),
                w.rel.label()
            )),
            (None, None) => Some(format!(
                "Hearing {}: keep turning, slowly, until it's learned.",
                m.trigger.label()
            )),
        };
        learned.map(|w| (w.trigger, w.rel))
    }

    /// A control change heard while a button is being learned: the button,
    /// once it's let go after sending one value (64 or more, then 0). A
    /// wheel's or a knob's message never is: a wheel turned back sends 127s.
    fn learn_press(&mut self, trig: Trigger, val: u8, t: i64) -> Option<Trigger> {
        let other = self
            .mapping
            .bindings
            .iter()
            .find(|b| b.trigger == trig && (b.target.is_relative() || b.target.is_absolute()));
        if let Some(b) = other {
            self.gathered.note = Some(format!(
                "{} is {}, not a button.",
                trig.label(),
                b.target.label()
            ));
            return None;
        }
        if self.is_fine_half(trig.channel, trig.number) {
            return None;
        }
        let g = &mut self.gathered;
        match (val, g.pressed.get_mut(&trig)) {
            (0, Some(&mut (first, since, false))) if first >= 64 && t - since >= PRESS_US => {
                g.note = None;
                return Some(trig);
            }
            (0, _) => {}
            (v, Some((first, _, several))) => *several |= v != *first,
            (v, None) => {
                g.pressed.insert(trig, (v, t, false));
            }
        }
        let many = g.pressed.get(&trig).is_some_and(|p| p.2);
        g.note = Some(if many {
            format!(
                "{} is a wheel, knob or fader: press a button.",
                trig.label()
            )
        } else {
            format!("Hearing {}: now let go of it.", trig.label())
        });
        None
    }

    /// What Learn has heard, while it isn't enough to go by.
    pub fn learn_note(&self) -> Option<&str> {
        self.learn
            .filter(|&t| self.gathered.target == Some(t))
            .and(self.gathered.note.as_deref())
    }

    fn learn_trigger(&self, raw: RawMidi, kind: TargetKind) -> Option<Trigger> {
        match (raw, kind) {
            (RawMidi::NoteOn { ch, note, .. }, TargetKind::Button) => Some(Trigger::note(ch, note)),
            (RawMidi::Cc { ch, cc, .. }, TargetKind::Absolute) if !self.is_fine_half(ch, cc) => {
                Some(Trigger::cc(ch, cc))
            }
            (RawMidi::PitchBend { ch, .. }, TargetKind::Absolute) => Some(Trigger {
                kind: MidiKind::PitchBend,
                channel: ch,
                number: 0,
            }),
            _ => None,
        }
    }

    pub fn handle(&mut self, bytes: &[u8], room: &RoomState, local: &LocalParams) -> Vec<MidiOut> {
        self.handle_at(bytes, self.now, room, local)
    }

    /// Handle a message that arrived at shared time `t` (us).
    pub fn handle_at(
        &mut self,
        bytes: &[u8],
        t: i64,
        room: &RoomState,
        local: &LocalParams,
    ) -> Vec<MidiOut> {
        self.now = t;
        let Some(raw) = parse(bytes) else {
            return Vec::new();
        };
        self.last_message = Some(raw.label());

        // A button held since before learning or the setup started is let
        // go in the room too, or it would go on holding its action there.
        let mut out = Vec::new();
        let release = match raw {
            RawMidi::NoteOff { ch, note } => Some(Trigger::note(ch, note)),
            RawMidi::Cc { ch, cc, val } if val < 64 => Some(Trigger::cc(ch, cc)),
            _ => None,
        };
        let release = release.filter(|t| self.held.contains_key(t));
        if let Some(w) = self.wizard.as_mut() {
            w.feed(raw, t);
            self.positions.clear();
            if let Some(trig) = release {
                self.button(trig, false, room, &mut out);
            }
            return out;
        }

        let learning = self.learn.filter(|_| release.is_none());
        if let Some(target) = learning.filter(|&t| !self.modifier_message(raw, t)) {
            // Only accept a message that suits the target: a fader can't be
            // learned from a button press, a jog not from its touch sensor.
            let heard = self.learn_heard(raw, t, target);
            self.positions.clear();
            if let RawMidi::Cc { ch, cc, val } = raw {
                if !(32..64).contains(&cc) {
                    self.msb.insert((ch, cc), val);
                }
            }
            let Some((trigger, rel)) = heard else {
                return Vec::new();
            };
            self.learn = None;
            self.gathered = Gathered::default();
            let target = self.one_message(target, trigger);
            // Learned with SHIFT held, it's SHIFT + the control. A pad on a
            // deck with pad mode buttons works in the mode the deck is in.
            let mode = target.deck().filter(|&d| {
                target.is_pad()
                    && self
                        .mapping
                        .bindings
                        .iter()
                        .any(|b| matches!(b.target, Target::PadMode { deck, .. } if deck == d))
            });
            // A control that already takes turns between a side's two decks
            // (the setup found it sends the same for both) still does, and
            // so does any other of the side's deck controls.
            let layered = self.mapping.bindings.iter().any(|b| {
                b.layered
                    && ((target.deck().is_some() && b.trigger == trigger)
                        || (target.takes_turns()
                            && b.trigger.channel == trigger.channel
                            && b.target.deck().map(side_of) == target.deck().map(side_of)))
            });
            let binding = Binding {
                trigger,
                target,
                invert: false,
                rel,
                shift: self.shift_held() && target != Target::Shift,
                mode: mode.map(|d| self.pad_mode(d)),
                light: None,
                layered,
            };
            // A wheel moves its deck one way: what it did there before goes.
            let same_wheel = |b: &Binding| {
                b.trigger == trigger
                    && b.target != target
                    && target.is_jog_turn()
                    && b.target.is_jog_turn()
                    && b.target.deck() == target.deck()
            };
            if std::mem::take(&mut self.learn_adds) {
                // What it has already counts if it works wherever this
                // would.
                let has = self.mapping.bindings.iter().any(|b| {
                    b.target == target
                        && b.overlaps(&binding)
                        && (b.mode.is_none() || b.mode == binding.mode)
                        && (!b.layered || binding.layered)
                });
                if has {
                    return vec![MidiOut::AlreadyBound(binding)];
                }
                self.edit(|m| {
                    m.bindings.retain(|b| !same_wheel(b));
                    m.bindings.push(binding.clone());
                });
            } else {
                self.edit(|m| {
                    m.bindings.retain(|b| b.target != target && !same_wheel(b));
                    m.bindings.push(binding.clone());
                });
            }
            return vec![MidiOut::Learned(binding)];
        }

        match raw {
            RawMidi::NoteOn { ch, note, vel } => {
                let trig = Trigger::note(ch, note);
                self.xf_switch(trig, vel, &mut out);
                self.button(trig, true, room, &mut out)
            }
            RawMidi::NoteOff { ch, note } => {
                // A switch's 0, sent as a note on of velocity 0.
                let trig = Trigger::note(ch, note);
                self.xf_switch(trig, 0, &mut out);
                self.button(trig, false, room, &mut out)
            }
            RawMidi::PitchBend { ch, val } => {
                let trig = Trigger {
                    kind: MidiKind::PitchBend,
                    channel: ch,
                    number: 0,
                };
                self.value(trig, val as f32 / 16383.0, None, room, local, &mut out);
            }
            RawMidi::Cc { ch, cc, val } => {
                if self.position(ch, cc, val, room, &mut out) {
                    return out;
                }
                self.xf_switch(Trigger::cc(ch, cc), val, &mut out);
                // 14-bit pair: coarse on CC n, fine on CC n+32.
                if (32..64).contains(&cc) {
                    let coarse = Trigger::cc(ch, cc - 32);
                    if let Some(&msb) = self.msb.get(&(ch, cc - 32)) {
                        if self
                            .mapping
                            .bindings
                            .iter()
                            .any(|b| b.trigger == coarse && b.target.is_absolute())
                        {
                            self.hires.insert((ch, cc - 32));
                            self.lsb.insert((ch, cc - 32), val);
                            let v = (((msb as u16) << 7) | val as u16) as f32 / 16383.0;
                            self.value(coarse, v, None, room, local, &mut out);
                            return out;
                        }
                    }
                }
                self.msb.insert((ch, cc), val);
                let v = if self.hires.contains(&(ch, cc)) {
                    let lsb = *self.lsb.get(&(ch, cc)).unwrap_or(&0);
                    (((val as u16) << 7) | lsb as u16) as f32 / 16383.0
                } else {
                    val as f32 / 127.0
                };
                self.value(Trigger::cc(ch, cc), v, Some(val), room, local, &mut out);
            }
        }
        out
    }

    /// A crossfader assign switch ([`Target::XfAssign`]) says where it is:
    /// its channel goes there. Sent even where the room has the channel
    /// already, as the room may not have caught up with the switch's last
    /// move yet.
    fn xf_switch(&self, trig: Trigger, val: u8, out: &mut Vec<MidiOut>) {
        let switch = |b: &Binding| b.trigger == trig && matches!(b.target, Target::XfAssign { .. });
        if !self.mapping.bindings.iter().any(switch) {
            return;
        }
        for b in self.active(trig) {
            if let Target::XfAssign { deck } = b.target {
                let side = xf_side(val);
                out.push(MidiOut::Action(Action::XfAssign { deck, side }));
            }
        }
    }

    fn button(&mut self, trig: Trigger, down: bool, room: &RoomState, out: &mut Vec<MidiOut>) {
        let mut targets: Vec<Target> = match (down, self.held.remove(&trig)) {
            (false, Some(pressed)) => pressed,
            _ => self.active(trig).iter().map(|b| b.target).collect(),
        };
        if down {
            // One DECK button for both of a side's decks: each press goes
            // to the one the side isn't on.
            for (side, &deck) in self.sides.iter().enumerate() {
                let on = Target::DeckSelect { deck };
                let other = |t: &Target| matches!(t, Target::DeckSelect { deck: d } if *d != deck && side_of(*d) == side);
                if targets.contains(&on) && targets.iter().any(other) {
                    targets.retain(|t| *t != on);
                }
            }
            self.held.insert(trig, targets.clone());
        } else {
            // Another button still holds it. (SHIFT keeps count itself.)
            let held = |t: &Target| self.held.values().any(|v| v.contains(t));
            targets.retain(|t| *t == Target::Shift || !held(t));
        }
        for target in targets {
            match target {
                Target::Play { deck } if down => {
                    let d = &room.decks[deck as usize];
                    let a = if d.playing && !d.cue_preview {
                        Action::Pause { deck }
                    } else {
                        Action::Play { deck }
                    };
                    out.push(MidiOut::Action(a));
                }
                Target::Cue { deck } => out.push(MidiOut::Action(if down {
                    Action::CueDown { deck }
                } else {
                    Action::CueUp { deck }
                })),
                Target::BackToStart { deck } if down => {
                    out.push(MidiOut::Action(Action::Seek { deck, pos: 0.0 }))
                }
                Target::Sync { deck } if down => {
                    let on = !room.decks[deck as usize].synced;
                    out.push(MidiOut::Action(Action::Sync { deck, on }));
                }
                Target::SyncOff { deck } if down => {
                    out.push(MidiOut::Action(Action::Sync { deck, on: false }));
                    let tempo = self.hardware_tempo(deck).unwrap_or(1.0);
                    out.push(MidiOut::Action(Action::Tempo { deck, tempo }));
                    // The fader is in control again straight away, no pickup.
                    let faders = self.takeover.get_mut(&Target::Tempo { deck });
                    if let Some(t) = faders.and_then(|v| v.last_mut()) {
                        t.engaged = true;
                        t.last_sent = t.last_hw;
                    }
                }
                Target::SyncMaster { deck } if down => {
                    out.push(MidiOut::Action(Action::Master { deck }))
                }
                Target::KeyLock { deck } if down => {
                    let on = !room.decks[deck as usize].key_lock;
                    out.push(MidiOut::Action(Action::KeyLock { deck, on }));
                }
                Target::KeySync { deck } if down => {
                    let on = !room.decks[deck as usize].key_synced;
                    out.push(MidiOut::Action(Action::KeySync { deck, on }));
                }
                Target::KeySyncOff { deck } if down => {
                    out.push(MidiOut::Action(Action::KeySync { deck, on: false }))
                }
                Target::KeyLockOrSync { deck } => {
                    if let Some(a) = self.key_lock_or_sync(deck, down, room) {
                        out.push(MidiOut::Action(a));
                    }
                }
                Target::DeckSelect { deck } if down => self.deck_selected(deck),
                Target::HotCue { deck, slot } => out.push(MidiOut::Action(if down {
                    Action::HotCue { deck, slot }
                } else {
                    Action::HotCueUp { deck, slot }
                })),
                Target::HotCueClear { deck, slot } if down => {
                    out.push(MidiOut::Action(Action::ClearHotCue { deck, slot }))
                }
                Target::LoopIn { deck } if down => out.push(MidiOut::Action(Action::LoopIn {
                    deck,
                    quantize: self.quantize_loops,
                })),
                Target::LoopOut { deck } if down => out.push(MidiOut::Action(Action::LoopOut {
                    deck,
                    quantize: self.quantize_loops,
                })),
                Target::Reloop { deck } if down => {
                    out.push(MidiOut::Action(Action::Reloop { deck }))
                }
                Target::LoopHalve { deck } if down => {
                    out.push(MidiOut::Action(Action::LoopHalve { deck }))
                }
                Target::LoopDouble { deck } if down => {
                    out.push(MidiOut::Action(Action::LoopDouble { deck }))
                }
                Target::BeatLoop { deck, size } if down => {
                    out.push(MidiOut::Action(Action::BeatLoop {
                        deck,
                        beats: beat_loop_beats(size),
                    }))
                }
                Target::Roll { deck, size } => {
                    if let Some(a) = self.roll_pad(deck, size, down) {
                        out.push(MidiOut::Action(a));
                    }
                }
                Target::SweepFx { kind } if down => {
                    let kind = (room.sweep_fx != Some(kind)).then_some(kind);
                    out.push(MidiOut::Action(Action::SweepFx { kind }));
                }
                Target::Pfl { deck } if down => out.push(MidiOut::TogglePfl(deck)),
                Target::XfAssignSide { deck, side } if down => {
                    let side = if room.xf_assign[deck as usize] == side {
                        XfSide::Thru
                    } else {
                        side
                    };
                    out.push(MidiOut::Action(Action::XfAssign { deck, side }));
                }
                Target::Vinyl { deck } if down => self.set_vinyl(deck, !self.vinyl(deck)),
                Target::JogTouch { deck } => {
                    let d = deck as usize;
                    let scratching = room.decks[d].scratching;
                    if down && self.vinyl(deck) && !scratching {
                        self.hand[d].clear();
                        self.free[d] = None;
                        out.push(MidiOut::Action(Action::JogTouch {
                            deck,
                            down,
                            spin: 0.0,
                        }));
                    } else if !down && scratching {
                        // Movement not sent yet goes first, so the record is
                        // let go exactly where the hand left it.
                        let moved = std::mem::take(&mut self.jog_pos[d]);
                        if moved != 0.0 {
                            out.push(MidiOut::Action(Action::Nudge { deck, delta: moved }));
                        }
                        let spin = self.hand_speed(d, self.now, HAND_WINDOW_US) as f32;
                        self.hand[d].clear();
                        self.free[d] = Some((self.now, self.now));
                        out.push(MidiOut::Action(Action::JogTouch { deck, down, spin }));
                    }
                }
                Target::BendDown { deck } => out.push(MidiOut::Action(Action::Bend {
                    deck,
                    bend: if down { -BEND } else { 0.0 },
                })),
                Target::BendUp { deck } => out.push(MidiOut::Action(Action::Bend {
                    deck,
                    bend: if down { BEND } else { 0.0 },
                })),
                Target::TempoRangeDown { deck } | Target::TempoRangeUp { deck } if down => {
                    let up = matches!(target, Target::TempoRangeUp { .. });
                    let range = step_tempo_range(self.tempo_range(deck), up);
                    self.set_tempo_range(deck, range, room);
                    out.push(MidiOut::TempoRange { deck, range });
                }
                Target::Load { deck } if down => out.push(MidiOut::LoadSelected(deck)),
                Target::Eject { deck } if down => out.push(MidiOut::Action(Action::Eject { deck })),
                Target::BrowsePress if down => out.push(MidiOut::BrowsePress),
                Target::BrowseBack if down => out.push(MidiOut::BrowseBack),
                Target::PadMode { deck, mode } if down => {
                    if let Some(m) = self.pad_modes.get_mut(deck as usize) {
                        *m = mode;
                    }
                }
                Target::Shift => {
                    if down {
                        self.shift.insert(trig);
                    } else {
                        self.shift.remove(&trig);
                    }
                }
                Target::FxOn { unit, slot } if down => self.fx_on(unit, slot, room, out),
                Target::FxBeatsDown { unit } | Target::FxBeatsUp { unit } if down => {
                    let Some(deck) = self.fx_unit_deck(unit) else {
                        continue;
                    };
                    let now = room.decks[deck as usize].fx.beats;
                    let beats = if matches!(target, Target::FxBeatsUp { .. }) {
                        (now + 1).min(FX_BEATS.len() as u8 - 1)
                    } else {
                        now.saturating_sub(1)
                    };
                    if beats != now {
                        out.push(MidiOut::Action(Action::FxBeats { deck, beats }));
                    }
                }
                Target::FxNext { unit, slot } if down => {
                    let Some(deck) = self.fx_unit_deck(unit) else {
                        continue;
                    };
                    if let Some(s) = room.decks[deck as usize].fx.slots.get(slot as usize) {
                        out.push(MidiOut::Action(Action::FxSelect {
                            deck,
                            slot,
                            kind: s.kind.next(),
                        }));
                    }
                }
                Target::FxAssign { unit, deck } if down => {
                    if let Some(d) = self.fx_deck.get_mut(unit as usize) {
                        *d = Some(deck).filter(|&d| (d as usize) < DECKS);
                    }
                }
                Target::FxAssignNone { unit } if down => {
                    if let Some(d) = self.fx_deck.get_mut(unit as usize) {
                        *d = None;
                    }
                }
                Target::FxFocus { unit, slot } if down => self.fx_focus(unit, slot),
                _ => {}
            }
        }
    }

    /// A KEY LOCK button that does key sync too ([`Target::KeyLockOrSync`])
    /// pressed or let go. Let go within [`KEY_HOLD_US`], it was a tap: key
    /// lock on or off. Held that long, it turns key sync on: while it's
    /// held (see [`MidiEngine::let_go_still`]), or when it's let go if
    /// that's the first moment Tandem sees it, and letting go of it then
    /// does nothing more.
    fn key_lock_or_sync(&mut self, deck: u8, down: bool, room: &RoomState) -> Option<Action> {
        let d = deck as usize;
        if down {
            self.key_hold[d] = Some(self.now);
            return None;
        }
        let since = self.key_hold[d].take()?;
        Some(if self.now - since >= KEY_HOLD_US {
            Action::KeySync { deck, on: true }
        } else {
            Action::KeyLock {
                deck,
                on: !room.decks[d].key_lock,
            }
        })
    }

    /// An FX unit's ON/OFF for `slot`. Switching a slot on first sets its
    /// depth to where the knob is, when that's known, and the knob is in
    /// control from there: knob at zero, press ON, turn up, and the effect
    /// comes in from nothing.
    fn fx_on(&mut self, unit: u8, slot: u8, room: &RoomState, out: &mut Vec<MidiOut>) {
        let Some(deck) = self.fx_unit_deck(unit) else {
            return;
        };
        let Some(s) = room.decks[deck as usize].fx.slots.get(slot as usize) else {
            return;
        };
        let on = !s.on;
        if on {
            // (The knob moved last, of several.)
            let knobs = self.takeover.get_mut(&Target::FxDepth { unit, slot });
            if let Some((t, v)) = knobs
                .and_then(|v| v.last_mut())
                .and_then(|t| t.last_hw.map(|v| (t, v)))
            {
                t.engaged = true;
                t.last_sent = Some(v);
                if v != s.depth {
                    out.push(MidiOut::Action(Action::FxDepth { deck, slot, v }));
                }
            }
        }
        out.push(MidiOut::Action(Action::FxOn { deck, slot, on }));
    }

    /// FX SELECT moved onto `slot` of `unit`. The knob, shared between the
    /// slots, may have moved since this slot last heard from it, and the
    /// controller now says where it is: that reading (both halves of a
    /// 14-bit knob) only says where it is, so selecting a slot never
    /// changes its depth. The controller shows only the selected slot's
    /// lights, so they go out again.
    fn fx_focus(&mut self, unit: u8, slot: u8) {
        let target = Target::FxDepth { unit, slot };
        for trig in self.triggers(&[target, Target::FxDepthAll { unit }]) {
            let t = self.control(target, trig);
            t.relearn = 1;
            t.relearn_fine = false;
            // It may have been turned for another slot: a slot that's on
            // waits for it to come back.
            t.engaged = false;
        }
        for b in &self.mapping.bindings {
            if b.target == (Target::FxOn { unit, slot }) && b.trigger.kind == MidiKind::Note {
                self.resend
                    .push((0x90 | b.trigger.channel, b.trigger.number));
            }
        }
        for l in &self.mapping.fx_beat_lights {
            if l.unit == unit {
                self.resend.push((0xB0 | l.channel, l.cc));
            }
        }
    }

    /// A roll pad pressed or let go. The latest pad held rolls: letting go
    /// of it while another is still held goes back to that one's size, and
    /// letting go of one that isn't rolling does nothing.
    fn roll_pad(&mut self, deck: u8, size: u8, down: bool) -> Option<Action> {
        let held = self.rolls.get_mut(deck as usize)?;
        let roll = |size: u8, on: bool| Action::Roll {
            deck,
            beats: roll_beats(size),
            on,
        };
        if down {
            held.retain(|&s| s != size);
            held.push(size);
            return Some(roll(size, true));
        }
        if held.last() != Some(&size) {
            held.retain(|&s| s != size);
            return None;
        }
        held.pop();
        Some(match held.last() {
            Some(&back) => roll(back, true),
            None => roll(size, false),
        })
    }

    /// Remember scratch movement, to know how fast the hand let go.
    fn track_hand(&mut self, d: usize, moved: f64) {
        let now = self.now;
        let h = &mut self.hand[d];
        h.push_back((now, moved));
        while h.front().is_some_and(|&(t, _)| t < now - HAND_WINDOW_US) {
            h.pop_front();
        }
    }

    /// How fast the hand was moving the record in the `window` (us) up to
    /// `at` (track seconds per second, negative = backwards).
    fn hand_speed(&self, d: usize, at: i64, window: i64) -> f64 {
        let from = at - window;
        let moved: f64 = self.hand[d]
            .iter()
            .filter(|&&(t, _)| t >= from)
            .map(|&(_, m)| m)
            .sum();
        moved / (window as f64 * 1e-6)
    }

    /// True while a platter the hand just let go of is still turning by
    /// itself: until it has been still for a moment.
    fn freewheeling(&mut self, d: usize) -> bool {
        let now = self.now;
        match self.free[d] {
            Some((since, last))
                if now - last < PLATTER_STILL_US && now - since < FREEWHEEL_MAX_US =>
            {
                self.free[d] = Some((since, now));
                true
            }
            _ => {
                self.free[d] = None;
                false
            }
        }
    }

    /// A message from a wheel that says where it is: how far it has turned
    /// since the last moves what it's bound to. Returns whether the message
    /// was one.
    fn position(
        &mut self,
        ch: u8,
        cc: u8,
        val: u8,
        room: &RoomState,
        out: &mut Vec<MidiOut>,
    ) -> bool {
        let heard = Trigger::cc(ch, cc);
        let wheel = self.mapping.bindings.iter().find_map(|b| match b.rel {
            _ if b.trigger.channel != ch || !b.target.is_relative() => None,
            RelMode::Absolute14 { fine } if b.trigger == heard || fine == cc => {
                Some((b.trigger, b.rel))
            }
            RelMode::Absolute if b.trigger == heard => Some((b.trigger, b.rel)),
            _ => None,
        });
        let Some((trig, rel)) = wheel else {
            return false;
        };
        let p = self.positions.entry(trig).or_default();
        let moved = match rel {
            RelMode::Absolute14 { fine } if fine == cc => p.fine(val),
            RelMode::Absolute14 { .. } => {
                p.coarse(val);
                return true;
            }
            _ => p.at(val),
        };
        // No hand turns a wheel half a turn between two messages: some went
        // unheard, and now it's known where it is.
        if moved.abs() as f64 > (self.mapping.ticks_per_rev() / 2.0).max(SMALLEST_JUMP) {
            return true;
        }
        let mut bindings = self.active(trig);
        bindings.retain(|b| b.rel == rel);
        for b in &bindings {
            if let Target::Jog { deck } = b.target {
                self.position_heard[deck as usize] = Some(self.now);
            }
            self.turn(b, jog_part(&bindings, b), moved, room, out);
        }
        true
    }

    /// A wheel or knob turned by `ticks`. `part`: which jog wheel control it
    /// works as, if it's one (see [`jog_part`]).
    fn turn(
        &mut self,
        b: &Binding,
        part: Option<Target>,
        ticks: i32,
        room: &RoomState,
        out: &mut Vec<MidiOut>,
    ) {
        let ticks = if b.invert { -ticks } else { ticks };
        if ticks == 0 {
            return;
        }
        match part {
            Some(part) => self.jog(part, b.rel, ticks, room, out),
            None if b.target == Target::Browse => out.push(MidiOut::Browse(ticks)),
            None => {}
        }
    }

    /// A jog wheel turned.
    fn jog(
        &mut self,
        part: Target,
        rel: RelMode,
        ticks: i32,
        room: &RoomState,
        out: &mut Vec<MidiOut>,
    ) {
        let Some(deck) = part.deck() else { return };
        let d = deck as usize;
        // A wheel that counts and says where it is moves the deck once.
        if matches!(part, Target::Jog { .. })
            && !rel.is_position()
            && self.position_heard[d].is_some_and(|t| self.now - t < POSITION_HEARD_US)
        {
            return;
        }
        if let Some(c) = self.calibration.as_mut() {
            *c += ticks as i64;
        }
        let st = &room.decks[d];
        let turns = ticks as f64 / self.mapping.ticks_per_rev();
        let held = match part {
            Target::JogPlatter { .. } => self.platter_holds(deck, room, out) || st.scratching,
            Target::JogEdge { .. } => {
                // The hand has left a platter that can't say so.
                out.extend(self.platter_let_go(d).into_iter().map(MidiOut::Action));
                false
            }
            _ => st.scratching,
        };
        if held {
            // Hand on the record: it moves exactly with the platter.
            let moved = turns * SECONDS_PER_TURN * self.mapping.scratch_sensitivity as f64;
            self.jog_pos[d] += moved;
            self.track_hand(d, moved);
        } else if self.freewheeling(d) {
            // Just let go: the platter turns on by itself
            // (even a still hand flicks it as it lifts off).
            // That isn't the DJ moving it; a spinning
            // record runs on in the room model instead.
        } else if !st.playing {
            // Paused: turning searches through the track.
            self.jog_pos[d] += turns * SECONDS_PER_TURN;
        } else {
            // Playing: the ring bends the speed while it turns.
            self.ring_ticks[d] += ticks;
        }
    }

    /// A platter turned: whether turning it holds the record, because its
    /// deck has no touch sensor to say so. The first turn takes hold of it
    /// (again, if a load or another DJ let go of it meanwhile).
    fn platter_holds(&mut self, deck: u8, room: &RoomState, out: &mut Vec<MidiOut>) -> bool {
        let d = deck as usize;
        let st = &room.decks[d];
        let touch = Target::JogTouch { deck };
        if !self.vinyl(deck)
            || st.track.is_none()
            || self.mapping.bindings.iter().any(|b| b.target == touch)
        {
            return false;
        }
        if !st.scratching {
            self.hand[d].clear();
            self.free[d] = None;
            self.hold[d] = Some(self.now);
            out.push(MidiOut::Action(Action::JogTouch {
                deck,
                down: true,
                spin: 0.0,
            }));
        } else if self.hold[d].is_some() {
            self.hold[d] = Some(self.now);
        }
        true
    }

    fn value(
        &mut self,
        trig: Trigger,
        v: f32,
        raw7: Option<u8>,
        room: &RoomState,
        local: &LocalParams,
        out: &mut Vec<MidiOut>,
    ) {
        let bindings = self.active(trig);
        let mut pressed = false;
        for b in &bindings {
            match b.target.kind() {
                TargetKind::Relative => {
                    let Some(ticks) = raw7.and_then(|raw| b.rel.ticks(raw)) else {
                        continue;
                    };
                    self.turn(b, jog_part(&bindings, b), ticks, room, out);
                }
                TargetKind::Button => {
                    // A button sent as CC (127 press / 0 release), once
                    // for all its bindings.
                    if !std::mem::replace(&mut pressed, true) {
                        let down = raw7.map(|r| r >= 64).unwrap_or(v >= 0.5);
                        self.button(trig, down, room, out);
                    }
                }
                TargetKind::Absolute => {
                    if self.card.sets(b.target) {
                        // The controller already turns its own output up
                        // or down: Tandem's level stays where it is.
                        continue;
                    }
                    let tempo =
                        matches!(b.target, Target::Tempo { .. } | Target::TempoShift { .. });
                    let v = match raw7 {
                        Some(raw)
                            if tempo && !self.hires.contains(&(trig.channel, trig.number)) =>
                        {
                            centred(raw)
                        }
                        _ => v,
                    };
                    let v = if b.invert { 1.0 - v } else { v };
                    let fine = raw7.is_none() && trig.kind == MidiKind::Cc;
                    if let Target::Tempo { deck } = b.target {
                        if let Some(tempo) = self.tempo_fader(deck, trig, v, fine, room) {
                            out.push(MidiOut::Action(Action::Tempo { deck, tempo }));
                        }
                        continue;
                    }
                    if let Target::TempoShift { deck } = b.target {
                        // A controller that sends the same message with
                        // SHIFT held can't tell the two apart: the plain
                        // fader wins.
                        if !bindings.iter().any(|x| x.target == Target::Tempo { deck }) {
                            let fader = self.mapping.fader_behind(deck, trig);
                            let t = self.heard(Target::Tempo { deck }, fader);
                            t.last_hw = Some(v);
                            t.past_limit = 0.0;
                        }
                        continue;
                    }
                    match b.target {
                        Target::FxDepth { unit, slot } => {
                            self.fx_depth(unit, slot, trig, v, fine, room, out);
                            continue;
                        }
                        Target::FxDepthAll { unit } => {
                            for slot in 0..FX_SLOTS as u8 {
                                self.fx_depth(unit, slot, trig, v, fine, room, out);
                            }
                            continue;
                        }
                        _ => {}
                    }
                    let current = self.current(b.target, room, local);
                    self.heard(b.target, trig);
                    if !self.pickup(b.target, trig, v, current) {
                        continue;
                    }
                    out.push(match b.target {
                        Target::Tempo { deck } => MidiOut::Action(Action::Tempo {
                            deck,
                            tempo: fader_at(self.tempo_range(deck), None, v),
                        }),
                        Target::Volume { deck } => MidiOut::Action(Action::Volume { deck, v }),
                        Target::Eq { deck, band } => MidiOut::Action(Action::Eq { deck, band, v }),
                        Target::Trim { deck } => MidiOut::Action(Action::Trim { deck, v }),
                        Target::Filter { deck } => MidiOut::Action(Action::Filter { deck, v }),
                        Target::Crossfader => MidiOut::Action(Action::Crossfader { v }),
                        Target::CueMix => MidiOut::CueMix(v),
                        Target::HeadphoneLevel => MidiOut::HeadphoneLevel(v),
                        Target::MasterLevel => MidiOut::MasterLevel(v),
                        _ => continue,
                    });
                }
            }
        }
    }

    /// The tempo fader at `v` (0..1; `fine`: the fine half of a 14-bit
    /// fader). It responds at once, never waits for pickup and never makes
    /// the tempo jump:
    ///
    /// - While the deck's tempo is where the fader says, the fader sets it
    ///   directly.
    /// - When they disagree (SYNC changed the tempo, SYNC off put it back to
    ///   0%, the other deck's fader carried it, your partner moved it, or
    ///   you moved the fader with SHIFT held), moving the fader changes the
    ///   tempo by exactly as much as the fader moved, from wherever the deck
    ///   is. SHIFT + SYNC puts the deck back on the fader.
    ///
    /// So a DJ who runs out of travel can SHIFT-move the fader back and keep
    /// going the same way, as far as the room's limit (stopped to double
    /// speed), past the fader's own range. Whether the deck is on the fader
    /// is judged by
    /// where the fader was before this move: a quick move whose new reading
    /// happens to land on the deck's tempo mustn't grab it (and throw away
    /// what SHIFT gained). The deck is back on the fader only when SHIFT
    /// left the fader exactly at the deck's tempo, the deck was moved to
    /// where the fader is, or the tempo stopped at the limit and the fader
    /// caught up.
    ///
    /// A deck whose tempo nobody has set, by hand or with SYNC, takes the
    /// fader's position straight away, like the other controls. On any
    /// other deck, a fader not heard from before has to say where it is
    /// first (both halves, on a 14-bit fader).
    ///
    /// On a four-deck controller, one fader drives decks 1 and 3 (or 2 and
    /// 4). After its DECK button switches back, the fader may be anywhere:
    /// the first reading (both halves, on a 14-bit fader) only says where it
    /// is, and from there it works as above. So switching decks never makes
    /// a tempo jump, and the deck is usually off the fader afterwards.
    ///
    /// A deck can have several faders, on `trig` and others, each with a
    /// place of its own. Moving one after another was moved works the same
    /// way: its first reading (`fine`: the fine half of one) only says where
    /// it is, so a second fader, or one fader on two messages, never makes
    /// the tempo jump either.
    ///
    /// A range change leaves the deck on the fader if it was, without moving
    /// the tempo (see [`MidiEngine::set_tempo_range`]): until the fader
    /// reaches the middle, it takes the tempo there to 0% and works at the
    /// new range beyond where it was. Off the fader, the curve that made is
    /// forgotten, and the fader works at its range.
    fn tempo_fader(
        &mut self,
        deck: u8,
        trig: Trigger,
        v: f32,
        fine: bool,
        room: &RoomState,
    ) -> Option<f64> {
        let range = self.tempo_range(deck);
        let plain = |v: f32| fader_at(range, None, v);
        let d = room.decks.get(deck as usize)?;
        let current = d.tempo;
        let target = Target::Tempo { deck };
        let untouched = !d.tempo_set && !self.set_here(target);
        let t = self.heard(target, trig);
        let prev = t.last_hw.replace(v);
        // Where it was is stale: so is where a range change left it.
        if t.relearn > 0 {
            t.relearn -= 1;
            t.relearn_fine = t.relearn == 0 && !fine;
            t.curve = None;
            return None;
        }
        if (std::mem::take(&mut t.relearn_fine) && fine) || t.back {
            t.relearn_fine = !fine;
            t.past_limit = 0.0;
            t.curve = None;
            return None;
        }
        let past_limit = std::mem::take(&mut t.past_limit);
        let curve = t.curve;
        let mut hw = fader_at(range, curve, v);
        let next = match prev {
            Some(p) if (fader_at(range, curve, p) - current).abs() < ON_FADER => {
                // At or past the middle, the fader has made up for a range
                // change: the range alone from here.
                if curve.is_some_and(|(c, _)| (v - 0.5) * (c - 0.5) <= 0.0) {
                    t.curve = None;
                }
                hw
            }
            // First reading from this fader: it takes the deck if it's
            // already there or nobody has touched the deck; otherwise we
            // only learn where it is.
            None if (hw - current).abs() < ON_FADER => hw,
            None if untouched && (current - 1.0).abs() < 1e-9 => hw,
            None => {
                t.relearn_fine = !fine;
                return None;
            }
            Some(p) => {
                // Off the tempo, the fader works by its range alone.
                t.curve = None;
                hw = plain(v);
                // Held at the limit, the fader may run on past it by up to
                // one coarse step (1/128 of its travel), taken up first on
                // the way back. A 14-bit fader's coarse half arrives before
                // its fine half, and that dip and return mustn't creep the
                // tempo off the limit while the DJ pushes against it.
                let at_limit = current <= TEMPO_MIN || current >= TEMPO_MAX;
                let want = current + hw - plain(p) + if at_limit { past_limit } else { 0.0 };
                let next = want.clamp(TEMPO_MIN, TEMPO_MAX);
                let step = 2.0 * range / 128.0;
                t.past_limit = (want - next).clamp(-step, step);
                // Caught up with a tempo held at the limit: on the fader
                // from here (snapped, so rounding can't build up).
                if (next - hw).abs() < ON_FADER {
                    t.past_limit = 0.0;
                    hw
                } else {
                    next
                }
            }
        };
        t.engaged = next == hw;
        t.last_sent = Some(v);
        (next != current).then_some(next)
    }

    /// An effect knob at `v` for `slot` of `unit` (`fine`: the fine half of
    /// a 14-bit knob). A reading that only says where the knob is (after FX
    /// SELECT) or repeats the last one isn't a move. Otherwise a slot
    /// that's off takes the knob as it is: nobody hears it, so there's
    /// nothing to wait for. One that's on waits for the knob to pick its
    /// depth up, and never takes it just because nobody has moved it, so
    /// touching the knob never makes a running effect jump.
    #[allow(clippy::too_many_arguments)]
    fn fx_depth(
        &mut self,
        unit: u8,
        slot: u8,
        trig: Trigger,
        v: f32,
        fine: bool,
        room: &RoomState,
        out: &mut Vec<MidiOut>,
    ) {
        let target = Target::FxDepth { unit, slot };
        let t = self.heard(target, trig);
        if t.relearn > 0 || (t.relearn_fine && fine) {
            if fine {
                t.relearn_fine = false;
            } else {
                t.relearn -= 1;
                t.relearn_fine = true;
            }
            t.last_hw = Some(v);
            return;
        }
        t.relearn_fine = false;
        if t.last_hw == Some(v) {
            return;
        }
        let Some(deck) = self.fx_unit_deck(unit) else {
            self.control(target, trig).last_hw = Some(v);
            return;
        };
        let Some(s) = room.decks[deck as usize].fx.slots.get(slot as usize) else {
            return;
        };
        let send = if s.on {
            self.pickup(target, trig, v, s.depth)
        } else {
            let t = self.control(target, trig);
            (t.last_hw, t.last_sent, t.engaged) = (Some(v), Some(v), true);
            true
        };
        if send && v != s.depth {
            out.push(MidiOut::Action(Action::FxDepth { deck, slot, v }));
        }
    }

    /// The control on `target` that was moved last.
    fn moved_last(&self, target: Target) -> Option<&Takeover> {
        self.takeover.get(&target)?.last()
    }

    /// The control on `trig` that drives `target`. One that hasn't been
    /// heard yet goes before the others.
    fn control(&mut self, target: Target, trig: Trigger) -> &mut Takeover {
        let controls = self.takeover.entry(target).or_default();
        let at = controls.iter().position(|t| t.trigger == trig);
        let at = at.unwrap_or_else(|| {
            controls.insert(0, Takeover::new(trig));
            0
        });
        &mut controls[at]
    }

    /// A reading from the control on `trig` that drives `target`: it's the
    /// one moved last from now on. If another was moved since this one was,
    /// and this one was left alone meanwhile, it's [`Takeover::back`]: the
    /// two may be one fader that sends another message with SHIFT held, so
    /// where it was before doesn't tell how far it has moved.
    fn heard(&mut self, target: Target, trig: Trigger) -> &mut Takeover {
        let now = self.now;
        let controls = self.takeover.entry(target).or_default();
        let at = controls.iter().position(|t| t.trigger == trig);
        let mut t = match at {
            Some(at) => controls.remove(at),
            None => Takeover::new(trig),
        };
        let since = &controls[at.unwrap_or(0)..];
        t.back = since.iter().any(|o| o.last_hw.is_some()) && now - t.at > CONTROL_STILL_US;
        t.at = now;
        controls.push(t);
        let last = controls.len() - 1;
        &mut controls[last]
    }

    /// Whether a control on `target` has set it from here.
    fn set_here(&self, target: Target) -> bool {
        let controls = self.takeover.get(&target);
        controls.is_some_and(|c| c.iter().any(|t| t.last_sent.is_some()))
    }

    /// The controls bound to any of `targets`.
    fn triggers(&self, targets: &[Target]) -> Vec<Trigger> {
        self.mapping
            .bindings
            .iter()
            .filter(|b| targets.contains(&b.target))
            .map(|b| b.trigger)
            .collect()
    }

    /// A DECK button gave its side to `deck`. The side's tempo fader drove
    /// the other deck meanwhile, so where it was for this one is forgotten:
    /// its next reading (both halves of it, if it's a 14-bit fader) only
    /// says where it is now. The coarse half seen last on this deck's
    /// channel is stale too, so a fine half on its own waits for a new one.
    /// A deck whose fader hasn't sent anything yet is taken to be 14-bit
    /// when another deck's is.
    fn deck_selected(&mut self, deck: u8) {
        self.sides[side_of(deck)] = deck;
        let tempo_cc = |b: &Binding| {
            matches!(b.target, Target::Tempo { .. } | Target::TempoShift { .. })
                && b.trigger.kind == MidiKind::Cc
        };
        let hires = self
            .mapping
            .bindings
            .iter()
            .filter(|b| tempo_cc(b))
            .any(|b| self.hires.contains(&(b.trigger.channel, b.trigger.number)));
        for b in &self.mapping.bindings {
            if tempo_cc(b) && b.target.deck() == Some(deck) {
                self.msb.remove(&(b.trigger.channel, b.trigger.number));
            }
        }
        let target = Target::Tempo { deck };
        for trig in self.triggers(&[target, Target::TempoShift { deck }]) {
            let fader = self.mapping.fader_behind(deck, trig);
            let t = self.control(target, fader);
            t.last_hw = None;
            t.past_limit = 0.0;
            t.curve = None;
            t.relearn = if hires { 2 } else { 1 };
            t.relearn_fine = false;
        }
    }

    /// Where the control currently is in the room, in 0..1 fader units.
    fn current(&self, target: Target, room: &RoomState, local: &LocalParams) -> f32 {
        match target {
            Target::Tempo { deck } => {
                ((room.decks[deck as usize].tempo - 1.0) / (2.0 * self.tempo_range(deck)) + 0.5)
                    .clamp(0.0, 1.0) as f32
            }
            Target::Volume { deck } => room.decks[deck as usize].volume,
            Target::Eq { deck, band } => room.decks[deck as usize].eq[band as usize],
            Target::Trim { deck } => room.decks[deck as usize].trim,
            Target::Filter { deck } => room.decks[deck as usize].filter,
            Target::Crossfader => room.crossfader,
            Target::CueMix => local.cue_mix,
            Target::HeadphoneLevel => local.hp_level,
            Target::MasterLevel => local.master_level,
            _ => 0.0,
        }
    }

    /// The value nobody has changed yet, so the hardware can take it directly.
    fn pristine(target: Target, current: f32) -> bool {
        if matches!(target, Target::FxDepth { .. } | Target::FxDepthAll { .. }) {
            // A running effect never jumps to the knob.
            return false;
        }
        let local = LocalParams::default();
        let default = match target {
            Target::Volume { .. } => 1.0,
            Target::CueMix => local.cue_mix,
            Target::HeadphoneLevel => local.hp_level,
            Target::MasterLevel => local.master_level,
            _ => 0.5,
        };
        (current - default).abs() < 1e-6
    }

    /// Whether the control on `trig`, which was just heard at `v`, is in
    /// control of `target`, now at `current`.
    fn pickup(&mut self, target: Target, trig: Trigger, v: f32, current: f32) -> bool {
        let untouched = !self.set_here(target);
        let t = self.control(target, trig);
        if t.engaged {
            if let Some(sent) = t.last_sent {
                if (current - sent).abs() > 0.02 {
                    t.engaged = false; // someone else moved it
                }
            }
        }
        if !t.engaged {
            let crossed = t
                .last_hw
                .filter(|h| !t.back || (v - h).abs() < CONTROL_STEP)
                .map(|h| (h - current).signum() != (v - current).signum())
                .unwrap_or(false);
            if (v - current).abs() < 0.04
                || crossed
                || (untouched && Self::pristine(target, current))
            {
                t.engaged = true;
            }
        }
        t.last_hw = Some(v);
        if t.engaged {
            t.last_sent = Some(v);
        }
        t.engaged
    }

    /// Desired state of every light we can drive: (status, note) -> on.
    pub fn leds(&self, room: &RoomState, local: &LocalParams) -> Vec<((u8, u8), bool)> {
        self.light_states(room, local)
            .into_iter()
            .map(|(key, on, _)| (key, on))
            .collect()
    }

    /// What to send every light we can drive: (status, note) -> value
    /// (127 lit and 0 unlit, unless the binding says otherwise).
    pub fn lights(&self, room: &RoomState, local: &LocalParams) -> Vec<((u8, u8), u8)> {
        self.light_states(room, local)
            .into_iter()
            .map(|(key, _, value)| (key, value))
            .collect()
    }

    /// Every light: (status, note), whether it's lit, and its value. A
    /// control's lights show what it does without SHIFT, and a pad shows
    /// its binding for the deck's pad mode (off if it has none).
    fn light_states(&self, room: &RoomState, local: &LocalParams) -> Vec<((u8, u8), bool, u8)> {
        let mut out: Vec<((u8, u8), bool, u8)> = Vec::new();
        // Lights with a binding in use: the first one sets the light, and a
        // later one only to light it.
        let mut in_use = HashSet::new();
        for b in &self.mapping.bindings {
            if b.trigger.kind != MidiKind::Note || b.shift {
                continue;
            }
            let Some(on) = self.lit(b, room, local) else {
                continue;
            };
            let key = (0x90 | b.trigger.channel, b.trigger.number);
            let i = match out.iter().position(|l| l.0 == key) {
                Some(i) => i,
                None => {
                    out.push((key, false, 0));
                    out.len() - 1
                }
            };
            if !self.in_mode(b) {
                continue;
            }
            let (lit, mut unlit) = b.light.unwrap_or((0x7F, 0x00));
            if let Target::KeyLockOrSync { deck } = b.target {
                // Dim only while key lock is on: dark with it off.
                if !room.decks[deck as usize].key_lock {
                    unlit = 0;
                }
            }
            if in_use.insert(key) || (on && !out[i].1) {
                let value = match b.target {
                    // A switch is sent where the room has it, as it says
                    // where it is.
                    Target::XfAssign { deck } => xf_value(room.xf_assign[deck as usize]),
                    _ if on => lit,
                    _ => unlit,
                };
                out[i] = (key, on, value);
            }
        }
        out
    }

    /// Whether a control's light is lit, if it has one.
    fn lit(&self, b: &Binding, room: &RoomState, local: &LocalParams) -> Option<bool> {
        let target = b.target;
        Some(match target {
            Target::Play { deck } => {
                let d = &room.decks[deck as usize];
                d.playing && !d.cue_preview
            }
            Target::Cue { deck } => {
                let d = &room.decks[deck as usize];
                d.track.is_some() && (!d.playing || d.cue_preview)
            }
            Target::HotCue { deck, slot } => {
                room.decks[deck as usize].hot_cues[slot as usize].is_some()
            }
            Target::Sync { deck } => room.decks[deck as usize].synced,
            Target::SyncMaster { deck } => room.master == Some(deck),
            Target::KeyLock { deck } => room.decks[deck as usize].key_lock,
            Target::KeySync { deck } => room.decks[deck as usize].key_synced,
            // Lit while key synced, and dim with key lock on (see
            // `light_states`). A light that can't be dim is lit for key lock.
            Target::KeyLockOrSync { deck } => {
                let d = &room.decks[deck as usize];
                d.key_synced || (d.key_lock && b.light.is_none_or(|(_, dim)| dim == 0))
            }
            Target::SweepFx { kind } => room.sweep_fx == Some(kind),
            Target::Pfl { deck } => local.pfl[deck as usize],
            // (Its value is the position: see `light_states`.)
            Target::XfAssign { deck } => room.xf_assign[deck as usize] != XfSide::Thru,
            Target::XfAssignSide { deck, side } => room.xf_assign[deck as usize] == side,
            Target::Vinyl { deck } => self.vinyl(deck),
            // Lit while looping; LOOP IN also while it waits for LOOP OUT.
            Target::LoopIn { deck } => {
                let d = &room.decks[deck as usize];
                d.looping || (d.loop_in.is_some() && d.loop_out.is_none())
            }
            Target::LoopOut { deck } | Target::Reloop { deck } => room.decks[deck as usize].looping,
            // The pad of the beat loop that's playing.
            Target::BeatLoop { deck, size } => {
                let d = &room.decks[deck as usize];
                d.looping
                    && d.loop_beats
                        .is_some_and(|b| (b - beat_loop_beats(size)).abs() < 1e-9)
            }
            // The pad of the roll that's held.
            Target::Roll { deck, size } => room.decks[deck as usize]
                .roll
                .is_some_and(|r| (r.beats - roll_beats(size)).abs() < 1e-9),
            // The deck's pad mode, and SHIFT while it's held.
            Target::PadMode { deck, mode } => self.pad_mode(deck) == mode,
            Target::Shift => self.shift_held(),
            // A DECK button, where Tandem keeps track of the decks (a
            // controller that does it itself lights its own): lit for the
            // deck the side is on, and one button for both decks while the
            // side is on deck C or D.
            Target::DeckSelect { deck } if self.mapping.bindings.iter().any(|x| x.layered) => {
                let shared = self.mapping.bindings.iter().any(|x| {
                    x.trigger == b.trigger
                        && matches!(x.target, Target::DeckSelect { deck: d } if d != deck)
                });
                self.sides[side_of(deck)] == deck && (!shared || deck >= 2)
            }
            // The slot on the deck the unit works, if it works one.
            Target::FxOn { unit, slot } => self.fx_unit_deck(unit).is_some_and(|d| {
                room.decks[d as usize]
                    .fx
                    .slots
                    .get(slot as usize)
                    .is_some_and(|s| s.on)
            }),
            _ => return None,
        })
    }

    /// Desired value of every FX unit's BEATS indicator: (status, CC) ->
    /// value, for the BEATS of the deck the unit works.
    pub fn fx_beat_lights(&self, room: &RoomState) -> Vec<((u8, u8), u8)> {
        self.mapping
            .fx_beat_lights
            .iter()
            .map(|l| {
                let value = self
                    .fx_unit_deck(l.unit)
                    .and_then(|d| l.values.get(room.decks[d as usize].fx.beats as usize))
                    .copied()
                    .unwrap_or(l.dark);
                ((0xB0 | l.channel, l.cc), value)
            })
            .collect()
    }

    /// Every FX unit's BEATS indicator, dark: for when Tandem lets go.
    pub fn fx_beat_lights_dark(&self) -> Vec<((u8, u8), u8)> {
        self.mapping
            .fx_beat_lights
            .iter()
            .map(|l| ((0xB0 | l.channel, l.cc), l.dark))
            .collect()
    }

    /// Desired value of every level meter: (status, CC) -> value.
    pub fn meters(&self, levels: &Levels) -> Vec<((u8, u8), u8)> {
        self.mapping
            .meters
            .iter()
            .map(|m| {
                let level = levels.channels[(m.deck as usize).min(DECKS - 1)];
                ((0xB0 | m.channel, m.cc), pioneer_meter_value(level))
            })
            .collect()
    }
}

/// A Pioneer channel meter's value (0–127) for a level.
///
/// Measured on a DDJ-FLX6, whose meters have five lights (two green, two
/// orange, red): they come on at values of about 37–40, 65–69, 85–88,
/// 101–106 and exactly 119. Each anchor below sits at the top of one of
/// those ranges, so each light comes on at a level the on-screen meter
/// marks too: green from -24 and -14 dBFS, orange from -8 and -3, and red
/// only over full scale. In between, the value climbs evenly in dB, so a
/// meter with more lights also climbs smoothly.
pub fn pioneer_meter_value(level: f32) -> u8 {
    let db = to_db(level);
    if db >= 0.0 {
        return 127;
    }
    let mut prev = PIONEER_METER[0];
    for &(at, v) in &PIONEER_METER[1..] {
        if db < at {
            let x = ((db - prev.0) / (at - prev.0)).clamp(0.0, 1.0);
            return (prev.1 + x * (v - prev.1)).floor() as u8;
        }
        prev = (at, v);
    }
    PIONEER_METER[PIONEER_METER.len() - 1].1 as u8
}

/// (dBFS, value) anchors for [`pioneer_meter_value`], below full scale.
const PIONEER_METER: [(f32, f32); 6] = [
    (-48.0, 0.0),
    (-24.0, 40.0),
    (-14.0, 69.0),
    (-8.0, 88.0),
    (-3.0, 106.0),
    (0.0, 118.0),
];

/// Mapping file name for a MIDI port. Windows prefixes ports with "2- " etc.,
/// which can change between sessions, so strip it.
pub fn mapping_key(port_name: &str) -> String {
    let trimmed = match port_name.split_once("- ") {
        Some((n, rest)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => rest,
        _ => port_name,
    };
    trimmed
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

/// A ready-made mapping for controllers we know, if this port is one.
pub fn builtin_preset(port_name: &str) -> Option<Mapping> {
    let n = port_name.to_uppercase();
    let letters: String = n.chars().filter(|c| c.is_alphanumeric()).collect();
    if letters.contains("SCLIVE4") {
        Some(denon_sc_live_4(port_name))
    } else if letters.contains("INPULSE200MK2") {
        // Not the first Inpulse 200 or the MK3: other labels, other maps.
        Some(hercules_inpulse_200_mk2(port_name))
    } else if n.contains("DDJ-FLX6") {
        Some(ddj_flx6(port_name))
    } else if n.contains("DDJ-FLX4") || n.contains("DDJ-400") {
        let mut m = ddj_flx4(port_name);
        if n.contains("DDJ-400") {
            // Holding BEAT SYNC sends a message of its own, and a short
            // press sends its one only when it's let go, so holding it never
            // presses SYNC first (Pioneer's DDJ-400 list). The FLX4 sends
            // 0x5C too, but no list says when it sends 0x58: left alone.
            for deck in 0..2 {
                m.bind(Trigger::note(deck, 0x5C), Target::SyncMaster { deck });
            }
        }
        Some(m)
    } else {
        None
    }
}

/// The DDJ-FLX4 and DDJ-400: the Pioneer DDJ layout on two decks. SHIFT +
/// LOAD is note 0x68 for deck 1 and 0x7A for deck 2, on channel 7 (Pioneer's
/// DDJ-400 MIDI list, and a transcription of its DDJ-FLX4 one in
/// ElHanko/mixxx-ddj-flx4-mapping; on the FLX6 those are SHIFT + VIEW and
/// VIEW).
fn ddj_flx4(device: &str) -> Mapping {
    let mut m = pioneer_ddj(device, "Pioneer DDJ-FLX4 / DDJ-400", 2, 720.0);
    for (deck, note) in [(0, 0x68), (1, 0x7A)] {
        m.bind(Trigger::note(6, note), Target::Eject { deck });
    }
    m
}

/// The DDJ-FLX6: the Pioneer DDJ layout on four decks, and its MASTER LEVEL
/// and HEADPHONE LEVEL knobs, 14-bit CCs on channel 7 (from Pioneer's FLX6
/// MIDI list; HEADPHONE LEVEL also recorded from one). SHIFT + LOAD is also
/// from the list: notes 0x58 and 0x59 on channel 7 for decks 1 and 2, but
/// 0x60 and 0x61 for decks 3 and 4.
///
/// Its DECK buttons switch a side between decks 1 and 3 (or 2 and 4), and
/// it says which deck has the side now: note 0x3C on the deck's channel,
/// on (127) for the deck it switched to and off for the other one (from
/// the MIDI list). It doesn't say where the tempo fader is.
///
/// It has a MASTER button of its own (note 0x5C on the deck's channel), and
/// SHIFT + BEAT SYNC is 0x5D: 0x60, SHIFT + BEAT SYNC on the two-deck
/// models, is SHIFT + MASTER here (from the MIDI list), and left alone.
fn ddj_flx6(device: &str) -> Mapping {
    // Large jogs: same resolution as the DDJ-SX family until calibrated.
    let mut m = pioneer_ddj(device, "Pioneer DDJ-FLX6", 4, 2048.0);
    for b in &mut m.bindings {
        if matches!(b.target, Target::SyncOff { .. }) {
            b.trigger.number = FLX6_SHIFT_SYNC;
        }
    }
    for deck in 0..4 {
        m.bind(Trigger::note(deck, 0x5C), Target::SyncMaster { deck });
    }
    m.bind(Trigger::cc(6, 0x08), Target::MasterLevel);
    m.bind(Trigger::cc(6, 0x0D), Target::HeadphoneLevel);
    for (deck, note) in [(0, 0x58), (1, 0x59), (2, 0x60), (3, 0x61)] {
        m.bind(Trigger::note(6, note), Target::Eject { deck });
    }
    for deck in 0..4 {
        m.bind(Trigger::note(deck, 0x3C), Target::DeckSelect { deck });
    }
    flx6_beat_fx(&mut m);
    m
}

/// The DDJ-FLX6's SHIFT + BEAT SYNC, and what its preset had it on before
/// preset 14: SHIFT + MASTER.
const FLX6_SHIFT_SYNC: u8 = 0x5D;
const FLX6_SHIFT_MASTER: u8 = 0x60;

/// The DDJ-FLX6's BEAT FX values for its BEATS lights (CC 0x64), for each
/// of [`FX_BEATS`]: 1/16 and 1/8 blink the 1/4 light, 3/4 is 0x21 (not in
/// Pioneer's list) and 2 lights 1 and 4. Measured on the unit; 0x03, 0x04
/// and 0x07–0x0A are also in Pioneer's list.
const FLX6_BEAT_LIGHTS: [u8; 11] = [
    0x01, 0x02, 0x03, 0x04, 0x21, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A,
];
/// A value that lights none of them (measured; 0x00's isn't known).
const FLX6_BEATS_DARK: u8 = 0x0B;

/// The DDJ-FLX6's Beat FX strip: two FX units, FX1 on MIDI channel 5 and
/// FX2 on channel 6, each three slots (recorded and light-probed on the
/// unit, and in Pioneer's MIDI list). Only the FLX6: the FLX4 and DDJ-400
/// share [`pioneer_ddj`] and their strips send other messages.
///
/// - FX SELECT moves one cursor across both units' slots: `0x70 + slot`,
///   on (127) for the slot selected and off for the old one, then the
///   LEVEL/DEPTH knob's position on the new slot's CC pair. Moving onto
///   the other unit also sends that unit's channel.
/// - LEVEL/DEPTH and ON/OFF send the selected slot's messages only: CC
///   `0x02 + 2 × slot` (14-bit, coarse half first) and note `0x47 + slot`.
///   The ON/OFF light flashes with 127 on that note and is steady with 0;
///   the unit ignores the other slots' notes.
/// - BEAT ◀ ▶: notes 0x06 and 0x07. The BEATS lights are CC 0x64.
/// - CH SELECT points the selected unit at a channel: notes 0x1C–0x1F for
///   CH1–4, 0x14 for MST, on (127) for the new one. Both units power on at
///   CH1, so both start on deck A.
///
/// SHIFT + ON/OFF (0x43), SHIFT + BEAT (0x66, 0x6B), MERGE FX, the PAD FX
/// pads and JOG CUTTER are left alone.
fn flx6_beat_fx(m: &mut Mapping) {
    for unit in 0..2u8 {
        let ch = 4 + unit;
        for slot in 0..FX_SLOTS as u8 {
            m.bind(Trigger::note(ch, 0x47 + slot), Target::FxOn { unit, slot });
            m.bind(
                Trigger::cc(ch, 0x02 + 2 * slot),
                Target::FxDepth { unit, slot },
            );
            m.bind(
                Trigger::note(ch, 0x70 + slot),
                Target::FxFocus { unit, slot },
            );
        }
        m.bind(Trigger::note(ch, 0x06), Target::FxBeatsDown { unit });
        m.bind(Trigger::note(ch, 0x07), Target::FxBeatsUp { unit });
        for deck in 0..4u8 {
            m.bind(
                Trigger::note(ch, 0x1C + deck),
                Target::FxAssign { unit, deck },
            );
        }
        m.bind(Trigger::note(ch, 0x14), Target::FxAssignNone { unit });
        m.fx_beat_lights.push(FxBeatLight {
            channel: ch,
            cc: 0x64,
            unit,
            values: FLX6_BEAT_LIGHTS.to_vec(),
            dark: FLX6_BEATS_DARK,
        });
    }
    m.fx_unit_decks = [Some(0), Some(0), Some(2), Some(3)];
}

/// Pioneer DDJ layout (DDJ-400 / FLX4 / FLX6 generation). Deck N and mixer
/// channel N use MIDI channel N; the crossfader, filters and browser use
/// channel 7; performance pads use channel 8 (deck 1), 10 (deck 2), 12
/// (deck 3), 14 (deck 4), with SHIFT on the next channel up. Decks 1–4
/// drive Tandem's decks A–D: on a four-deck controller, the DECK buttons
/// pick which one each side plays.
///
/// The pads send a different note range in each pad mode: HOT CUE 0x00,
/// PAD FX1 0x10, BEAT JUMP 0x20, SAMPLER 0x30, and with SHIFT + the mode
/// button KEYBOARD 0x40, PAD FX2 0x50, BEAT LOOP 0x60, KEY SHIFT 0x70
/// (recorded from a DDJ-FLX6). Tandem has no beat jump: the BEAT JUMP pads
/// roll.
fn pioneer_ddj(device: &str, name: &str, hw_decks: u8, ticks_per_rev: f32) -> Mapping {
    let mut m = Mapping::empty(device);
    m.preset = Some(name.to_string());
    m.preset_version = PRESET_VERSION;
    m.jog_ticks_per_rev = Some(ticks_per_rev);
    for hw in 0..hw_decks.min(DECKS as u8) {
        let ch = hw;
        let deck = hw;
        m.bind(Trigger::note(ch, 0x0B), Target::Play { deck });
        m.bind(Trigger::note(ch, 0x0C), Target::Cue { deck });
        m.bind(Trigger::note(ch, 0x48), Target::BackToStart { deck });
        m.bind(Trigger::note(ch, 0x58), Target::Sync { deck });
        m.bind(Trigger::note(ch, 0x60), Target::SyncOff { deck });
        m.bind(Trigger::note(ch, 0x36), Target::JogTouch { deck });
        // The jog wheel: its platter with a hand on top (and with the
        // controller's own vinyl mode off), and its edge. With SHIFT they
        // send 0x29 and 0x26, left alone.
        for cc in [0x22, 0x23] {
            m.bind(Trigger::cc(ch, cc), Target::JogPlatter { deck });
        }
        m.bind(Trigger::cc(ch, 0x21), Target::JogEdge { deck });
        m.bind(Trigger::cc(ch, 0x00), Target::Tempo { deck });
        // With SHIFT held, TEMPO sends CC 0x05 (fine half 0x25) instead.
        m.bind(Trigger::cc(ch, 0x05), Target::TempoShift { deck });
        m.bind(Trigger::note(6, 0x46 + hw), Target::Load { deck });
        // Loop section: IN, OUT, RELOOP/EXIT; SHIFT + IN is a 4-beat loop;
        // CUE/LOOP CALL ◀ / ▶ halve and double the loop.
        m.bind(Trigger::note(ch, 0x10), Target::LoopIn { deck });
        m.bind(Trigger::note(ch, 0x11), Target::LoopOut { deck });
        m.bind(Trigger::note(ch, 0x4D), Target::Reloop { deck });
        m.bind(Trigger::note(ch, 0x4C), Target::BeatLoop { deck, size: 4 });
        m.bind(Trigger::note(ch, 0x51), Target::LoopHalve { deck });
        m.bind(Trigger::note(ch, 0x53), Target::LoopDouble { deck });
        // Mixer channel N is deck N's channel.
        m.bind(Trigger::note(ch, 0x54), Target::Pfl { deck });
        m.bind(Trigger::cc(ch, 0x13), Target::Volume { deck });
        m.bind(Trigger::cc(ch, 0x04), Target::Trim { deck });
        m.bind(Trigger::cc(ch, 0x07), Target::Eq { deck, band: 2 });
        m.bind(Trigger::cc(ch, 0x0B), Target::Eq { deck, band: 1 });
        m.bind(Trigger::cc(ch, 0x0F), Target::Eq { deck, band: 0 });
        m.bind(Trigger::cc(6, 0x17 + hw), Target::Filter { deck });
        // Its level meter.
        m.meters.push(MeterLight {
            channel: ch,
            cc: 0x02,
            deck,
        });
        let pads = 7 + 2 * hw;
        for slot in 0..8u8 {
            m.bind(Trigger::note(pads, slot), Target::HotCue { deck, slot });
            m.bind(
                Trigger::note(pads + 1, slot),
                Target::HotCueClear { deck, slot },
            );
            // BEAT LOOP pad mode: ¼, ½, 1, 2, 4, 8, 16, 32 beats.
            m.bind(
                Trigger::note(pads, 0x60 + slot),
                Target::BeatLoop { deck, size: slot },
            );
            // BEAT JUMP pad mode: loop rolls while held, 1/16 to ½ beat on
            // the top row and 1 to 8 beats on the bottom.
            m.bind(
                Trigger::note(pads, 0x20 + slot),
                Target::Roll { deck, size: slot },
            );
        }
    }
    m.bind(Trigger::cc(6, 0x1F), Target::Crossfader);
    m.bind(Trigger::cc(6, 0x0C), Target::CueMix);
    // Browse section (Pioneer's DDJ-FLX6 MIDI list): turning the knob,
    // pressing it, and BACK. SHIFT + press/BACK (0x42, 0x66) and VIEW
    // (0x7A, 0x67, 0x68) are left alone.
    m.bind(Trigger::cc(6, 0x40), Target::Browse).rel = RelMode::TwosComplement;
    m.bind(Trigger::note(6, 0x41), Target::BrowsePress);
    m.bind(Trigger::note(6, 0x65), Target::BrowseBack);
    m
}

/// Lights on Denon controllers: buttons are dim at 1 and lit at 127.
const DENON_BUTTON: Option<(u8, u8)> = Some((127, 1));
/// Denon pads take a colour number, two bits each of red, green and blue
/// (red 48, green 12, blue 3, white 63, off 0). The hot cue pads light in
/// the colours the hot cues have on screen: red, orange, yellow, green,
/// cyan, blue, purple and pink.
const DENON_HOT_CUES: [u8; 8] = [48, 56, 60, 12, 15, 3, 35, 51];
/// Beat loop pads: white while playing, otherwise dark green.
const DENON_BEAT_LOOP_PAD: Option<(u8, u8)> = Some((63, 4));
/// Roll pads: white while held, otherwise dark violet.
const DENON_ROLL_PAD: Option<(u8, u8)> = Some((63, 17));

/// Denon SC Live 4, in computer mode. Denon publishes no MIDI list for it:
/// this comes from two Traktor mappings for it, Mixxx's Denon Prime 4
/// mapping (the same family and messages) and Mixxx's one for the SC Live 4,
/// and a DJ's check of the DECK buttons on the unit (PLAY, CUE, LOAD, DECK,
/// the faders of mixer channels 3 and 4, and the left jog wheel's screen:
/// `docs/controllers/denon-sc-live-4.md`). The rest hasn't been tried on it.
///
/// The left side sends on MIDI channel 5, for decks A and C, and the right
/// side on channel 6, for B and D. DECK (note 0x1F) changes nothing a side
/// sends, so the two decks take turns on its controls and Tandem keeps track
/// of which it's on, which the jog wheel screens show. Mixer channels 1 to 4
/// are decks A to D, on channels 1 to 4, and LOAD, the browse section,
/// crossfader, MASTER, the headphone knobs and the Sweep FX buttons are on
/// channel 16.
///
/// The pads send notes 0x0F–0x16 in every pad mode, and SHIFT doesn't
/// change what anything sends, so Tandem keeps track of both: SHIFT (note
/// 0x1C on either side) is [`Target::Shift`], and the pad mode buttons HOT
/// CUE (0x0B), LOOP (0x0C) and ROLL (0x0D) are [`Target::PadMode`]: hot
/// cues (SHIFT + pad clears one), beat loops of ¼ to 32 beats, and loop
/// rolls of 1/16 to 8 beats. SLICER (0x0E) is left alone: Tandem has no
/// slicer, so pressing it keeps the pads as they were.
///
/// KEY LOCK (note 0x22) works as in Engine OS ([`Target::KeyLockOrSync`]):
/// a tap is key lock, holding it key sync, and SHIFT + it releases key
/// sync. Preset version 15 adds it.
///
/// The crossfader assign arrows below each mixer channel are
/// [`Target::XfAssign`] on note 0x0F of the channel's MIDI channel, which
/// says where the channel is (0 left, 1 THRU, 2 right) and is sent the
/// room's back. That's Mixxx's reading, taken from its Prime 4 mapping and
/// not seen on an SC Live 4. Preset version 16 adds it.
///
/// VINYL (note 0x23) is [`Target::Vinyl`] for the deck the side is on: it
/// keeps no state of its own, so Tandem does, and lights it. Preset version
/// 16 adds it.
fn denon_sc_live_4(device: &str) -> Mapping {
    let mut m = Mapping::empty(device);
    m.preset = Some("Denon SC Live 4".to_string());
    m.preset_version = PRESET_VERSION;
    // Mixxx's mappings for it and the Prime 4 count 1000 a turn; calibrate
    // to be sure.
    m.jog_ticks_per_rev = Some(1000.0);
    for side in 0..2u8 {
        let ch = 4 + side;
        m.bind(Trigger::note(ch, 0x1C), Target::Shift).light = DENON_BUTTON;
        // One DECK button for both of the side's decks: each press goes to
        // the one it isn't on.
        for deck in [side, side + 2] {
            m.bind(Trigger::note(ch, 0x1F), Target::DeckSelect { deck })
                .light = DENON_BUTTON;
        }
        // The jog wheel's screen: the number, and the box and the word
        // "DECK" around it.
        m.deck_displays.push(DeckDisplay {
            side,
            channel: ch,
            note: 0x38,
            frame: vec![0x35, 0x36, 0x37],
        });
    }
    for deck in 0..4u8 {
        let side = deck % 2;
        let ch = 4 + side;
        let first = m.bindings.len();
        m.bind(Trigger::note(ch, 0x0A), Target::Play { deck }).light = DENON_BUTTON;
        m.bind(Trigger::note(ch, 0x09), Target::Cue { deck }).light = DENON_BUTTON;
        m.bind(Trigger::note(ch, 0x09), Target::BackToStart { deck })
            .shift = true;
        m.bind(Trigger::note(ch, 0x08), Target::Sync { deck }).light = DENON_BUTTON;
        m.bind(Trigger::note(ch, 0x08), Target::SyncOff { deck })
            .shift = true;
        // KEY LOCK / KEY SYNC, as in Engine OS: a tap is key lock, holding
        // it half a second turns key sync on, and SHIFT + it releases key
        // sync. Note 0x22, let go with velocity 0, and its light takes 127,
        // 1 (dim) or 0, by Mixxx's mapping (written on a unit; not seen
        // here, and 0 being dark is a guess).
        m.bind(Trigger::note(ch, 0x22), Target::KeyLockOrSync { deck })
            .light = DENON_BUTTON;
        m.bind(Trigger::note(ch, 0x22), Target::KeySyncOff { deck })
            .shift = true;
        m.bind(Trigger::note(ch, 0x21), Target::JogTouch { deck });
        // VINYL: vinyl mode on or off for the deck the side is on. Note
        // 0x23, a button whose state the software keeps, lit as the others
        // (Mixxx's and Traktor's mappings; not seen here). Since preset 16.
        m.bind(Trigger::note(ch, 0x23), Target::Vinyl { deck })
            .light = DENON_BUTTON;
        // Turning the jog wheel: one message for its platter and its edge,
        // and the touch sensor tells them apart. Which message isn't known:
        // Traktor's mapping reads CC 0x36, counting, and Mixxx's the wheel's
        // position on CCs 0x11 and 0x31. Whichever it sends moves the deck
        // once (see `MidiEngine::jog`).
        m.bind(Trigger::cc(ch, 0x36), Target::Jog { deck }).rel = RelMode::TwosComplement;
        m.bind(Trigger::cc(ch, 0x11), Target::Jog { deck }).rel =
            RelMode::Absolute14 { fine: 0x31 };
        m.bind(Trigger::note(ch, 0x1D), Target::BendDown { deck });
        m.bind(Trigger::note(ch, 0x1E), Target::BendUp { deck });
        // SHIFT + PITCH BEND −/+ make the pitch fader reach less far or
        // further, as on the unit without a computer (Engine OS's guide) and
        // in Mixxx's mapping, which stops at the ends too.
        m.bind(Trigger::note(ch, 0x1D), Target::TempoRangeDown { deck })
            .shift = true;
        m.bind(Trigger::note(ch, 0x1E), Target::TempoRangeUp { deck })
            .shift = true;
        // The pitch fader's coarse half (its fine half, CC 0x4B, isn't on
        // CC 0x1F + 32, so Tandem reads it as 7-bit). Its value rises
        // towards +, as on Pioneers.
        m.bind(Trigger::cc(ch, 0x1F), Target::Tempo { deck });
        m.bind(Trigger::cc(ch, 0x1F), Target::TempoShift { deck })
            .shift = true;
        m.bind(Trigger::note(15, 0x01 + side), Target::Load { deck });
        m.bind(Trigger::note(15, 0x01 + side), Target::Eject { deck })
            .shift = true;
        // Loop section: IN, OUT, and pushing the loop knob makes a 4-beat
        // loop (Engine's auto loop).
        m.bind(Trigger::note(ch, 0x25), Target::LoopIn { deck })
            .light = DENON_BUTTON;
        m.bind(Trigger::note(ch, 0x26), Target::LoopOut { deck })
            .light = DENON_BUTTON;
        m.bind(Trigger::note(ch, 0x27), Target::BeatLoop { deck, size: 4 });
        // Mixer channels 1 to 4.
        let mx = deck;
        m.bind(Trigger::cc(mx, 0x03), Target::Trim { deck });
        m.bind(Trigger::cc(mx, 0x04), Target::Eq { deck, band: 2 });
        m.bind(Trigger::cc(mx, 0x06), Target::Eq { deck, band: 1 });
        m.bind(Trigger::cc(mx, 0x08), Target::Eq { deck, band: 0 });
        m.bind(Trigger::cc(mx, 0x0B), Target::Filter { deck });
        m.bind(Trigger::cc(mx, 0x0E), Target::Volume { deck });
        m.bind(Trigger::note(mx, 0x0D), Target::Pfl { deck }).light = DENON_BUTTON;
        // The crossfader assign arrows below the channel: the channel says
        // where it is on note 0x0F, 0 left, 1 THRU and 2 right, by Mixxx's
        // mapping (its Prime 4's, whose switch has three positions), and is
        // sent the room's the same way, for the arrows' lights. Not seen on
        // a unit. (Since preset 16.)
        m.bind(Trigger::note(mx, 0x0F), Target::XfAssign { deck });
        // Pad mode buttons, and the pads in each mode.
        for (note, mode) in [
            (0x0B, PadMode::HotCues),
            (0x0C, PadMode::BeatLoops),
            (0x0D, PadMode::Rolls),
        ] {
            m.bind(Trigger::note(ch, note), Target::PadMode { deck, mode })
                .light = DENON_BUTTON;
        }
        for i in 0..8u8 {
            let pad = Trigger::note(ch, 0x0F + i);
            let b = m.bind(pad, Target::HotCue { deck, slot: i });
            b.mode = Some(PadMode::HotCues);
            b.light = Some((DENON_HOT_CUES[i as usize], 0));
            let b = m.bind(pad, Target::HotCueClear { deck, slot: i });
            b.mode = Some(PadMode::HotCues);
            b.shift = true;
            let b = m.bind(pad, Target::BeatLoop { deck, size: i });
            b.mode = Some(PadMode::BeatLoops);
            b.light = DENON_BEAT_LOOP_PAD;
            let b = m.bind(pad, Target::Roll { deck, size: i });
            b.mode = Some(PadMode::Rolls);
            b.light = DENON_ROLL_PAD;
        }
        // All but the mixer channel take turns.
        for b in &mut m.bindings[first..] {
            b.layered = b.target.takes_turns();
        }
    }
    m.bind(Trigger::cc(15, 0x0E), Target::Crossfader);
    m.bind(Trigger::cc(15, 0x12), Target::CueMix);
    m.bind(Trigger::cc(15, 0x14), Target::MasterLevel);
    m.bind(Trigger::cc(15, 0x13), Target::HeadphoneLevel);
    m.bind(Trigger::cc(15, 0x05), Target::Browse).rel = RelMode::TwosComplement;
    m.bind(Trigger::note(15, 0x06), Target::BrowsePress);
    // The Sweep FX buttons, for the whole mixer: what the SWEEP FX knobs
    // (CC 0x0B, the channels' filter) work. Pressed 127, let go with a note
    // on of 0; lit 127 when chosen and 1 (dim) otherwise. From Mixxx's
    // mapping, written on a unit; not seen here yet. (Since preset 15.)
    for (note, kind) in [
        (0x15, SweepFx::Filter),
        (0x16, SweepFx::Echo),
        (0x17, SweepFx::Noise),
        (0x18, SweepFx::WashOut),
    ] {
        m.bind(Trigger::note(15, note), Target::SweepFx { kind })
            .light = DENON_BUTTON;
    }
    m
}

/// Hercules DJControl Inpulse 200 MK2. Hercules publishes no MIDI list for
/// it: this comes from a djay mapping learned on one, two programs written
/// against one, MIDI recorded from one, and Hercules' list for the first
/// Inpulse 200, whose messages the MK2 kept under new labels. It hasn't
/// been tried on the unit yet, and four things are inferred from its
/// siblings, not shown for the MK2: SHIFT + tempo fader, SHIFT + BROWSER,
/// the tempo fader's direction and the jog's ticks per turn. Where each
/// message came from and how sure it is:
/// docs/controllers/hercules-djcontrol-inpulse-200-mk2.md.
///
/// Global controls send on MIDI channel 1, the left deck on channel 2 and
/// the right deck on channel 3, driving decks A and B. A deck's controls
/// move three channels up while its SHIFT is held, so each SHIFT function
/// is a message of its own. The pads send on channel 7 (left) and 8
/// (right), a different note range in each pad mode, which the unit keeps
/// track of itself: HOT CUE 0x00, STEMS 0x10, FX 0x20, SAMPLER 0x30, each
/// + 8 with SHIFT. Only the hot cue pads have something to do here.
///
/// Every fader and knob is 14-bit, fine half on CC + 32. The unit has no
/// level meters, and its lights are plain: 127 lit, 0 off.
fn hercules_inpulse_200_mk2(device: &str) -> Mapping {
    let mut m = Mapping::empty(device);
    m.preset = Some("Hercules DJControl Inpulse 200 MK2".to_string());
    m.preset_version = PRESET_VERSION;
    // The first Inpulse 200's figure (Mixxx's mapping); calibrate to be
    // sure, with a hand on top: the ring may count more slowly.
    m.jog_ticks_per_rev = Some(248.0);
    for side in 0..2u8 {
        let ch = 1 + side;
        let shift = 4 + side;
        let deck = side;
        m.bind(Trigger::note(ch, 0x07), Target::Play { deck });
        m.bind(Trigger::note(ch, 0x06), Target::Cue { deck });
        m.bind(Trigger::note(shift, 0x06), Target::BackToStart { deck });
        m.bind(Trigger::note(ch, 0x05), Target::Sync { deck });
        m.bind(Trigger::note(shift, 0x05), Target::SyncOff { deck });
        // The platter: turned with a hand on top (CC 0x0A, with the touch
        // sensor's note) or by its ring (CC 0x09).
        m.bind(Trigger::note(ch, 0x08), Target::JogTouch { deck });
        m.bind(Trigger::cc(ch, 0x0A), Target::JogPlatter { deck })
            .rel = RelMode::TwosComplement;
        m.bind(Trigger::cc(ch, 0x09), Target::JogEdge { deck }).rel = RelMode::TwosComplement;
        // The tempo fader's value falls towards +, the bottom end.
        m.bind(Trigger::cc(ch, 0x08), Target::Tempo { deck }).invert = true;
        m.bind(Trigger::cc(shift, 0x08), Target::TempoShift { deck })
            .invert = true;
        m.bind(Trigger::note(ch, 0x0D), Target::Load { deck });
        m.bind(Trigger::note(shift, 0x0D), Target::Eject { deck });
        // Loop section: LOOP is a 4-beat loop, on and off; ½ and X2 halve
        // and double it; with SHIFT they are IN and OUT.
        m.bind(Trigger::note(ch, 0x03), Target::BeatLoop { deck, size: 4 });
        m.bind(Trigger::note(ch, 0x09), Target::LoopHalve { deck });
        m.bind(Trigger::note(ch, 0x0A), Target::LoopDouble { deck });
        m.bind(Trigger::note(shift, 0x09), Target::LoopIn { deck });
        m.bind(Trigger::note(shift, 0x0A), Target::LoopOut { deck });
        // SHIFT + LOOP is VINYL, as in Hercules' manual and other software:
        // vinyl mode on or off. Its light is on the SHIFT layer, so the unit
        // shows it while SHIFT is held. Since preset 16.
        m.bind(Trigger::note(shift, 0x03), Target::Vinyl { deck });
        // Mixer channel: GAIN, a two-band EQ, FILTER, headphone cue.
        m.bind(Trigger::cc(ch, 0x00), Target::Volume { deck });
        m.bind(Trigger::cc(ch, 0x05), Target::Trim { deck });
        m.bind(Trigger::cc(ch, 0x04), Target::Eq { deck, band: 2 });
        m.bind(Trigger::cc(ch, 0x02), Target::Eq { deck, band: 0 });
        m.bind(Trigger::cc(ch, 0x01), Target::Filter { deck });
        m.bind(Trigger::note(ch, 0x0C), Target::Pfl { deck });
        // Four pads, in HOT CUE mode; SHIFT + pad clears.
        let pads = 6 + side;
        for slot in 0..4u8 {
            m.bind(Trigger::note(pads, slot), Target::HotCue { deck, slot });
            m.bind(
                Trigger::note(pads, 0x08 + slot),
                Target::HotCueClear { deck, slot },
            );
        }
    }
    m.bind(Trigger::cc(0, 0x00), Target::Crossfader);
    // MASTER and HEADPHONES also turn the unit's own outputs up and down.
    m.bind(Trigger::cc(0, 0x03), Target::MasterLevel);
    m.bind(Trigger::cc(0, 0x04), Target::HeadphoneLevel);
    m.bind(Trigger::cc(0, 0x01), Target::Browse).rel = RelMode::TwosComplement;
    m.bind(Trigger::note(0, 0x00), Target::BrowsePress);
    // SHIFT + pressing BROWSER.
    m.bind(Trigger::note(3, 0x00), Target::BrowseBack);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> MidiEngine {
        MidiEngine::new(Mapping::empty("test"), 0.08)
    }

    #[test]
    fn learn_then_play() {
        let mut e = engine();
        let room = RoomState::default();
        let local = LocalParams::default();
        e.learn = Some(Target::Play { deck: 0 });
        let out = e.handle(&[0x90, 11, 127], &room, &local);
        assert!(matches!(out[0], MidiOut::Learned(_)));
        let out = e.handle(&[0x90, 11, 127], &room, &local);
        assert_eq!(out, vec![MidiOut::Action(Action::Play { deck: 0 })]);
    }

    #[test]
    fn learn_ignores_messages_of_the_wrong_kind() {
        let mut e = engine();
        let (room, local) = (RoomState::default(), LocalParams::default());
        e.learn = Some(Target::Jog { deck: 0 });
        // Touching the platter sends a note first: not a jog turn.
        assert!(e.handle(&[0x90, 0x36, 127], &room, &local).is_empty());
        assert_eq!(e.learn, Some(Target::Jog { deck: 0 }));
        // Nor is one message enough to tell how it counts.
        for _ in 0..7 {
            assert!(e.handle(&[0xb0, 0x22, 65], &room, &local).is_empty());
        }
        let out = e.handle(&[0xb0, 0x22, 65], &room, &local);
        assert!(matches!(&out[0], MidiOut::Learned(b) if b.trigger == Trigger::cc(0, 0x22)));
        // A fader's fine half (CC 32+) is never learned on its own.
        e.handle(&[0xb0, 0x13, 10], &room, &local);
        e.learn = Some(Target::Volume { deck: 0 });
        assert!(e.handle(&[0xb0, 0x33, 5], &room, &local).is_empty());
        let out = e.handle(&[0xb0, 0x13, 11], &room, &local);
        assert!(matches!(&out[0], MidiOut::Learned(b) if b.trigger == Trigger::cc(0, 0x13)));
    }

    #[test]
    fn soft_takeover_waits_for_pickup() {
        let mut e = engine();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        room.decks[0].volume = 0.9; // someone already set it
        e.mapping
            .bind(Trigger::cc(0, 19), Target::Volume { deck: 0 });
        // Hardware fader is at the bottom: ignored.
        assert!(e.handle(&[0xb0, 19, 0], &room, &local).is_empty());
        assert!(e.handle(&[0xb0, 19, 60], &room, &local).is_empty());
        // Reaches the room value: picks up.
        assert_eq!(e.handle(&[0xb0, 19, 115], &room, &local).len(), 1);
        room.decks[0].volume = 115.0 / 127.0;
        assert_eq!(e.handle(&[0xb0, 19, 120], &room, &local).len(), 1);
        room.decks[0].volume = 120.0 / 127.0;
        // Partner pulls the fader down to 0.2: we release until we cross it again.
        room.decks[0].volume = 0.2;
        assert!(e.handle(&[0xb0, 19, 110], &room, &local).is_empty());
        assert_eq!(e.handle(&[0xb0, 19, 20], &room, &local).len(), 1);
    }

    #[test]
    fn untouched_controls_take_over_immediately() {
        let mut e = engine();
        let (room, local) = (RoomState::default(), LocalParams::default());
        e.mapping.bind(Trigger::cc(6, 0x1F), Target::Crossfader);
        // Crossfader still at its default centre: the hardware position wins.
        assert_eq!(
            e.handle(&[0xb6, 0x1F, 0], &room, &local),
            vec![MidiOut::Action(Action::Crossfader { v: 0.0 })]
        );
    }

    #[test]
    fn fourteen_bit_faders_and_jog() {
        let mut e = engine();
        let (room, local) = (RoomState::default(), LocalParams::default());
        e.mapping.bind(Trigger::cc(0, 0), Target::Tempo { deck: 0 });
        e.mapping
            .bind(Trigger::cc(0, 0x21), Target::Jog { deck: 0 });
        let _ = e.handle(&[0xb0, 0, 64], &room, &local);
        let out = e.handle(&[0xb0, 32, 0], &room, &local);
        match &out[..] {
            [MidiOut::Action(Action::Tempo { tempo, .. })] => assert!((tempo - 1.0).abs() < 0.001),
            other => panic!("{other:?}"),
        }
        // Once known as 14-bit, the coarse half is combined with the last fine half.
        let out = e.handle(&[0xb0, 0, 65], &room, &local);
        match &out[..] {
            [MidiOut::Action(Action::Tempo { tempo, .. })] => {
                let want = 1.0 + ((65.0 * 128.0) / 16383.0 - 0.5) * 0.16;
                assert!((tempo - want).abs() < 1e-6, "{tempo} vs {want}");
            }
            other => panic!("{other:?}"),
        }
        // Paused deck: the jog searches through the track.
        assert!(e.handle(&[0xb0, 0x21, 66], &room, &local).is_empty());
        assert!(matches!(e.flush(None)[..], [Action::Nudge { .. }]));
    }

    #[test]
    fn jog_scratches_while_touched() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let local = LocalParams::default();
        let mut room = RoomState::default();
        room.decks[0].track = Some(crate::model::TrackId([1; 32]));
        let out = e.handle(&[0x90, 0x36, 127], &room, &local);
        assert_eq!(
            out,
            vec![MidiOut::Action(Action::JogTouch {
                deck: 0,
                down: true,
                spin: 0.0,
            })]
        );
        room.decks[0].scratching = true;
        // Jog messages are gathered and sent as one movement per flush.
        assert!(e.handle(&[0xb0, 0x22, 64 + 10], &room, &local).is_empty());
        assert!(e.handle(&[0xb0, 0x22, 64 + 6], &room, &local).is_empty());
        match &e.flush(None)[..] {
            [Action::Nudge { delta, .. }] => {
                assert!((delta - 16.0 / 2048.0 * SECONDS_PER_TURN).abs() < 1e-12)
            }
            other => panic!("{other:?}"),
        }
        assert!(e.flush(None).is_empty());
        // Let go a while after the hand stopped: no spin.
        let out = e.handle_at(&[0x80, 0x36, 0], 100_000, &room, &local);
        assert_eq!(
            out,
            vec![MidiOut::Action(Action::JogTouch {
                deck: 0,
                down: false,
                spin: 0.0,
            })]
        );
        // Deck 3 on the FLX6 is deck C.
        room.decks[2].track = Some(crate::model::TrackId([2; 32]));
        let out = e.handle(&[0x92, 0x36, 127], &room, &local);
        assert_eq!(
            out,
            vec![MidiOut::Action(Action::JogTouch {
                deck: 2,
                down: true,
                spin: 0.0,
            })]
        );
    }

    /// The last 30 ms of a hard backspin on a DDJ-FLX6 before the hand let
    /// go (CC 0x22, two messages every 2 ms, as Windows delivers them).
    const FLX6_BACKSPIN: [u8; 30] = [
        0x2C, 0x2B, 0x2C, 0x2B, 0x2C, 0x2B, 0x2B, 0x2B, 0x2B, 0x2B, 0x2A, 0x2B, 0x2A, 0x2A, 0x2B,
        0x2A, 0x2A, 0x2A, 0x2B, 0x2A, 0x2A, 0x2A, 0x2B, 0x2A, 0x2B, 0x2A, 0x2B, 0x2B, 0x2B, 0x2B,
    ];

    /// Touch, play the recorded backspin and let go (at 30 ms). Returns what
    /// letting go sent.
    fn backspin(e: &mut MidiEngine, room: &mut RoomState) -> Vec<MidiOut> {
        let local = LocalParams::default();
        room.decks[0].scratching = false;
        e.handle_at(&[0x90, 0x36, 127], 0, room, &local);
        room.decks[0].scratching = true;
        for (i, &v) in FLX6_BACKSPIN.iter().enumerate() {
            let t = (i as i64 / 2) * 2_000;
            assert!(e.handle_at(&[0xb0, 0x22, v], t, room, &local).is_empty());
        }
        let out = e.handle_at(&[0x90, 0x36, 0], 30_000, room, &local);
        room.decks[0].scratching = false;
        out
    }

    #[test]
    fn letting_go_mid_backspin_passes_on_the_hands_speed() {
        // The user's FLX6 measures 6387 ticks a turn.
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 6387.0), 0.08);
        let mut room = RoomState::default();
        room.decks[0].track = Some(crate::model::TrackId([1; 32]));
        let out = backspin(&mut e, &mut room);
        // Movement not sent yet goes out first, then the release with the
        // hand's speed: about 6x normal speed, backwards.
        match &out[..] {
            [MidiOut::Action(Action::Nudge { delta, .. }), MidiOut::Action(Action::JogTouch {
                down: false, spin, ..
            })] => {
                assert!(*delta < 0.0);
                assert!(*spin < -5.5 && *spin > -6.5, "let go at {spin}x");
            }
            other => panic!("{other:?}"),
        }
        assert!(e.flush(None).is_empty());
    }

    #[test]
    fn a_platter_let_go_turns_on_by_itself_without_moving_the_deck() {
        let local = LocalParams::default();
        for playing in [false, true] {
            let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 6387.0), 0.08);
            let mut room = RoomState::default();
            room.decks[0].track = Some(crate::model::TrackId([1; 32]));
            room.decks[0].playing = playing;
            backspin(&mut e, &mut room);
            e.flush(Some(0.025));
            // The platter spins on for 0.4 s after the hand left it (the
            // record's own spin is the room model's job): no search, no bend.
            for ms in 31..430 {
                let out = e.handle_at(&[0xb0, 0x21, 35], ms * 1_000, &room, &local);
                assert!(out.is_empty());
                if ms % 5 == 0 {
                    let acts = e.flush((ms % 25 == 0).then_some(0.025));
                    assert!(acts.is_empty(), "playing {playing}: {acts:?}");
                }
            }
            // Once it has been still for a moment, the jog works as usual.
            e.handle_at(&[0xb0, 0x21, 70], 500_000, &room, &local);
            let acts = e.flush(Some(0.025));
            if playing {
                assert!(
                    matches!(acts[..], [Action::Bend { bend, .. }] if bend > 0.0),
                    "{acts:?}"
                );
            } else {
                assert!(
                    matches!(acts[..], [Action::Nudge { delta, .. }] if delta > 0.0),
                    "{acts:?}"
                );
            }
        }
    }

    #[test]
    fn letting_go_of_a_still_record_leaves_the_cue_alone() {
        // Lifting the hand flicks an FLX6 platter about 400 ticks on (seen in
        // recordings): a paused deck must not search with it.
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 6387.0), 0.08);
        let local = LocalParams::default();
        let mut room = RoomState::default();
        room.decks[0].track = Some(crate::model::TrackId([1; 32]));
        e.handle_at(&[0x90, 0x36, 127], 0, &room, &local);
        room.decks[0].scratching = true;
        let out = e.handle_at(&[0x90, 0x36, 0], 500_000, &room, &local);
        assert!(
            matches!(out[..], [MidiOut::Action(Action::JogTouch { down: false, spin, .. })] if spin == 0.0)
        );
        room.decks[0].scratching = false;
        for ms in 520..720 {
            e.handle_at(&[0xb0, 0x21, 66], ms * 1_000, &room, &local);
        }
        assert!(e.flush(None).is_empty());
    }

    #[test]
    fn jog_ring_bends_speed_only_while_turning() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let local = LocalParams::default();
        let mut room = RoomState::default();
        room.decks[0].track = Some(crate::model::TrackId([1; 32]));
        room.decks[0].playing = true;
        // A gentle nudge: ~0.25 turns per second for 25 ms (13 ticks).
        for _ in 0..13 {
            e.handle(&[0xb0, 0x21, 65], &room, &local);
        }
        let bend = match &e.flush(Some(0.025))[..] {
            [Action::Bend { bend, .. }] => *bend,
            other => panic!("{other:?}"),
        };
        assert!(
            bend > 0.005 && bend < 0.03,
            "gentle nudge bent speed by {bend}"
        );
        // Ring stops: the bend falls back to exactly zero within a few updates.
        let mut last = bend;
        for _ in 0..6 {
            for a in e.flush(Some(0.025)) {
                if let Action::Bend { bend, .. } = a {
                    last = bend;
                }
            }
        }
        assert_eq!(last, 0.0);
    }

    #[test]
    fn flx6_decks_and_mixer_channels_3_and_4_are_decks_c_and_d() {
        let m = pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0);
        let target = |t: Trigger| m.bindings.iter().find(|b| b.trigger == t).map(|b| b.target);
        assert_eq!(
            target(Trigger::note(2, 0x0B)),
            Some(Target::Play { deck: 2 })
        );
        assert_eq!(
            target(Trigger::note(3, 0x0B)),
            Some(Target::Play { deck: 3 })
        );
        assert_eq!(
            target(Trigger::note(2, 0x54)),
            Some(Target::Pfl { deck: 2 })
        );
        assert_eq!(
            target(Trigger::cc(3, 0x13)),
            Some(Target::Volume { deck: 3 })
        );
        assert_eq!(
            target(Trigger::cc(6, 0x19)),
            Some(Target::Filter { deck: 2 })
        );
        assert_eq!(
            target(Trigger::note(6, 0x49)),
            Some(Target::Load { deck: 3 })
        );
        assert_eq!(
            target(Trigger::note(11, 0x00)),
            Some(Target::HotCue { deck: 2, slot: 0 }),
            "deck 3's pads"
        );
        // Every deck control, on all four decks.
        for d in 0..4 {
            let n = m
                .bindings
                .iter()
                .filter(|b| b.target.deck() == Some(d))
                .count();
            assert_eq!(
                n,
                m.bindings
                    .iter()
                    .filter(|b| b.target.deck() == Some(0))
                    .count()
            );
        }
        // A two-deck controller only has A and B.
        let small = pioneer_ddj("DDJ-FLX4", "test", 2, 720.0);
        assert!(small
            .bindings
            .iter()
            .all(|b| b.target.deck().is_none_or(|d| d < 2)));
    }

    /// The FLX6 mapping as preset version 6 (Tandem v0.8) saved it: decks 3
    /// and 4 drove A and B, and mixer channels 3 and 4 weren't mapped.
    fn flx6_v6() -> Mapping {
        let mut m = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        m.preset_version = 6;
        let mixer = |t: &Target| {
            matches!(
                t,
                Target::Pfl { .. }
                    | Target::Volume { .. }
                    | Target::Trim { .. }
                    | Target::Eq { .. }
                    | Target::Filter { .. }
            )
        };
        m.bindings
            .retain(|b| !(b.target.deck().is_some_and(|d| d >= 2) && mixer(&b.target)));
        // SHIFT + TEMPO came with preset version 9, and the roll pads
        // with 10.
        m.bindings
            .retain(|b| !matches!(b.target, Target::TempoShift { .. } | Target::Roll { .. }));
        for b in &mut m.bindings {
            if let Some(d) = b.target.deck() {
                b.target = b.target.with_deck(d % 2);
            }
            // The platter and the edge were one target until version 14.
            if let Target::JogPlatter { deck } | Target::JogEdge { deck } = b.target {
                b.target = Target::Jog { deck };
            }
        }
        m.meters.retain(|l| l.deck < 2);
        m
    }

    #[test]
    fn saved_v6_mappings_move_decks_3_and_4_to_c_and_d() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        let mut saved = flx6_v6();
        saved.jog_ticks_per_rev = Some(6387.0);
        // The DJ put deck 3's first pad on PLAY: that stays as it is.
        let custom = Trigger::note(11, 0x00);
        saved.bindings.retain(|b| b.trigger != custom);
        saved.bind(custom, Target::Play { deck: 0 });
        let moved_and_added = saved.upgrade_from(&preset);
        // The jog wheels' 3 messages on each channel become the platter's and
        // the edge's. 41 controls on each of decks 3 and 4 (less the custom
        // pad) move; 7 mixer controls on each of channels 3 and 4, and their meters, are
        // new, and so are SHIFT + TEMPO and 8 roll pads on all four decks.
        assert_eq!(moved_and_added, 4 * 3 + 2 * 41 - 1 + 2 * 7 + 2 + 4 + 4 * 8);
        assert_eq!(saved.preset_version, PRESET_VERSION);
        assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
        assert_eq!(saved.meters, preset.meters);
        let mut want: Vec<_> = preset
            .bindings
            .iter()
            .filter(|b| b.trigger != custom)
            .map(|b| (b.trigger, b.target))
            .chain([(custom, Target::Play { deck: 0 })])
            .collect();
        let mut got: Vec<_> = saved
            .bindings
            .iter()
            .map(|b| (b.trigger, b.target))
            .collect();
        let key = |x: &(Trigger, Target)| format!("{x:?}");
        want.sort_by_key(key);
        got.sort_by_key(key);
        assert_eq!(got, want);
        // Saved again, it's left alone.
        assert_eq!(saved.upgrade_from(&preset), 0);
    }

    #[test]
    fn saved_preset_mappings_gain_new_controls() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        // A mapping saved before SYNC existed, with a calibrated jog and one
        // custom binding on a pad.
        let mut saved = preset.clone();
        saved.preset_version = 0;
        saved.jog_ticks_per_rev = Some(6387.0);
        saved
            .bindings
            .retain(|b| !matches!(b.target, Target::Sync { .. } | Target::SyncOff { .. }));
        saved.bindings.retain(|b| b.trigger != Trigger::note(7, 0));
        saved.bind(Trigger::note(7, 0), Target::Play { deck: 0 });
        let added = saved.upgrade_from(&preset);
        assert_eq!(added, 8, "SYNC and SHIFT+SYNC on decks 1-4");
        assert!(saved
            .bindings
            .iter()
            .any(|b| b.trigger == Trigger::note(0, 0x58)));
        assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
        let pad1: Vec<_> = saved
            .bindings
            .iter()
            .filter(|b| b.trigger == Trigger::note(7, 0))
            .collect();
        assert_eq!(pad1.len(), 1, "custom binding kept, not doubled");
        assert_eq!(saved.upgrade_from(&preset), 0, "only once");
    }

    #[test]
    fn shift_sync_turns_sync_off_and_returns_to_the_fader() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let local = LocalParams::default();
        let mut room = RoomState::default();
        // Tempo fader physically at +4% (fader 0.75 with an 8% range).
        let _ = e.handle(&[0xb0, 0x00, 96], &room, &local);
        let _ = e.handle(&[0xb0, 0x20, 0], &room, &local);
        room.decks[0].synced = true;
        room.decks[0].tempo = 0.93; // sync pulled it elsewhere
        let out = e.handle(&[0x90, 0x60, 127], &room, &local);
        assert_eq!(out[0], MidiOut::Action(Action::Sync { deck: 0, on: false }));
        match out[1] {
            MidiOut::Action(Action::Tempo { tempo, .. }) => {
                assert!((tempo - 1.04).abs() < 0.001, "{tempo}")
            }
            ref other => panic!("{other:?}"),
        }
    }

    /// Feed MIDI to the engine and apply what it sends to the room, the
    /// way the app does. Returns the tempos it sent.
    fn drive(e: &mut MidiEngine, room: &mut RoomState, msgs: &[[u8; 3]]) -> Vec<f64> {
        let local = LocalParams::default();
        let mut tempos = Vec::new();
        for m in msgs {
            for o in e.handle(m, room, &local) {
                if let MidiOut::Action(a) = o {
                    if let Action::Tempo { tempo, .. } = a {
                        tempos.push(tempo);
                    }
                    let seq = room.decks[0].gen + room.decks[1].gen + tempos.len() as u64;
                    room.apply(&crate::model::Event {
                        time: 1_000_000 + seq as i64 * 1000,
                        origin: 1,
                        seq,
                        action: a,
                    });
                }
            }
        }
        tempos
    }

    #[test]
    fn tempo_fader_responds_at_once_after_sync() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        for (d, bpm) in [(0, 128.0), (1, 115.0)] {
            let deck = &mut room.decks[d];
            deck.track = Some(crate::model::TrackId([d as u8 + 1; 32]));
            deck.duration = 300.0;
            deck.grid = crate::grid::BeatGrid::new(0.0, bpm);
        }
        // Both tempo faders sit at 0%.
        let centre = [
            [0xb0, 0x00, 64],
            [0xb0, 0x20, 0],
            [0xb1, 0x00, 64],
            [0xb1, 0x20, 0],
        ];
        drive(&mut e, &mut room, &centre);
        room.decks[0].tempo = 1.0;
        room.decks[1].tempo = 1.0;

        // SYNC deck A onto deck B: 128 -> 115 BPM, far below where the fader is.
        let out = e.handle(&[0x90, 0x58, 127], &room, &LocalParams::default());
        let [MidiOut::Action(a)] = &out[..] else {
            panic!("{out:?}")
        };
        room.apply(&crate::model::Event {
            time: 2_000_000,
            origin: 1,
            seq: 99,
            action: a.clone(),
        });
        let synced = room.decks[0].tempo;
        assert!((synced - 115.0 / 128.0).abs() < 1e-9);
        assert!(e.waiting_for_pickup().is_empty());

        // Nudge the fader up 1%: the very first message moves the tempo by 1%,
        // and deck B (still in sync) comes along.
        let step = 0.01 / 0.16 * 16383.0;
        let up = (8192.0 + step) as u16;
        let tempos = drive(
            &mut e,
            &mut room,
            &[
                [0xb0, 0x00, (up >> 7) as u8],
                [0xb0, 0x20, (up & 0x7f) as u8],
            ],
        );
        assert!(!tempos.is_empty(), "the fader must respond straight away");
        let moved = room.decks[0].tempo - synced;
        assert!((moved - 0.01).abs() < 0.0002, "moved {moved}");
        assert!((room.decks[1].tempo * 115.0 - room.decks[0].tempo * 128.0).abs() < 1e-6);

        // Deck B's own fader also moves from where sync left it, no jump.
        let b_before = room.decks[1].tempo;
        let tempos = drive(&mut e, &mut room, &[[0xb1, 0x00, 63], [0xb1, 0x20, 0]]);
        assert!(!tempos.is_empty());
        let moved = room.decks[1].tempo - b_before;
        assert!(
            (moved + 0.16 * 128.0 / 16383.0).abs() < 0.0002,
            "moved {moved}"
        );

        // Back to the centre: deck A returns to its synced tempo (B carried it).
        let a_before = room.decks[0].tempo;
        drive(&mut e, &mut room, &[[0xb0, 0x00, 64], [0xb0, 0x20, 0]]);
        assert!((room.decks[0].tempo - (a_before - 0.01)).abs() < 0.0002);

        // SYNC off (plain SYNC press): back to the track's own BPM, whatever
        // the fader says, and B keeps the tempo it was carried to, and its
        // SYNC.
        let b_before = room.decks[1].tempo;
        drive(&mut e, &mut room, &[[0x90, 0x58, 127]]);
        assert!(!room.decks[0].synced && room.decks[1].synced);
        let kept = room.decks[0].tempo;
        assert_eq!((kept, room.decks[1].tempo), (1.0, b_before));
        drive(
            &mut e,
            &mut room,
            &[
                [0xb0, 0x00, (up >> 7) as u8],
                [0xb0, 0x20, (up & 0x7f) as u8],
            ],
        );
        assert!((room.decks[0].tempo - kept - 0.01).abs() < 0.0002);

        // SHIFT + SYNC puts the deck back on the fader (+1%), and from then on
        // the fader sets the tempo directly again.
        drive(&mut e, &mut room, &[[0x90, 0x60, 127]]);
        assert!((room.decks[0].tempo - 1.01).abs() < 0.0002);
        drive(&mut e, &mut room, &[[0xb0, 0x00, 72], [0xb0, 0x20, 0]]);
        let want = 1.0 + (72.0 * 128.0 / 16383.0 - 0.5) * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 1e-9);
    }

    /// A DDJ-FLX6 tempo fader on MIDI channel `ch` moving from `from` to
    /// `to` (14-bit positions) in `steps` moves, sent the way the FLX6 sends
    /// it: the coarse half on CC `cc`, then the fine half on CC `cc + 32`,
    /// every time (checked against a recording). CC 0x00 is the plain
    /// fader, CC 0x05 the fader with SHIFT held.
    fn fader(ch: u8, cc: u8, from: u16, to: u16, steps: i32) -> Vec<[u8; 3]> {
        (1..=steps)
            .flat_map(|i| {
                let p = (from as i32 + (to as i32 - from as i32) * i / steps) as u16;
                [
                    [0xB0 | ch, cc, (p >> 7) as u8],
                    [0xB0 | ch, cc + 32, (p & 0x7F) as u8],
                ]
            })
            .collect()
    }

    const TOP: u16 = 16383;
    const CENTRE: u16 = 8192;
    const BOTTOM: u16 = 0;

    /// Deck `d`'s tempo after each MSB/LSB pair (the controller sends the
    /// pair together; in between, the coarse half sits with the old fine half).
    fn tempo_after_pairs(
        e: &mut MidiEngine,
        room: &mut RoomState,
        d: usize,
        msgs: &[[u8; 3]],
    ) -> Vec<f64> {
        msgs.chunks(2)
            .map(|pair| {
                drive(e, room, pair);
                room.decks[d].tempo
            })
            .collect()
    }

    /// Two decks with tracks and beatgrids (128 and 115 BPM), both tempo
    /// faders seen at the centre.
    fn two_decks(e: &mut MidiEngine) -> RoomState {
        let mut room = RoomState::default();
        for (d, bpm) in [(0, 128.0), (1, 115.0)] {
            let deck = &mut room.decks[d];
            deck.track = Some(crate::model::TrackId([d as u8 + 1; 32]));
            deck.duration = 300.0;
            deck.grid = crate::grid::BeatGrid::new(0.0, bpm);
        }
        drive(e, &mut room, &fader(0, 0x00, CENTRE, CENTRE, 1));
        drive(e, &mut room, &fader(1, 0x00, CENTRE, CENTRE, 1));
        room
    }

    #[test]
    fn shift_tempo_moves_the_fader_not_the_tempo() {
        // The DJ's report: move the tempo fader down, SHIFT + move it back
        // up to 0: nothing happens. Move it down again: lower still.
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, CENTRE, 1));
        let centre = room.decks[0].tempo;
        assert!((centre - 1.0).abs() < 1e-5);

        // Down to the bottom: -8%.
        let down = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, CENTRE, BOTTOM, 37));
        assert!(down.windows(2).all(|w| w[1] < w[0]));
        assert!((room.decks[0].tempo - 0.92).abs() < 1e-9);

        // SHIFT + back up to the centre: no tempo change at all.
        let shifted = fader(0, 0x05, BOTTOM, CENTRE, 37);
        assert!(drive(&mut e, &mut room, &shifted).is_empty());
        assert_eq!(room.decks[0].tempo, 0.92);
        let hw = e.hardware_tempo(0).unwrap();
        assert!((hw - 1.0).abs() < 1e-5, "the fader is at the centre: {hw}");

        // Down again: from -8% to -16%, smoothly, starting at once.
        let down = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, CENTRE, BOTTOM, 37));
        assert!(down[0] < 0.92 && down[0] > 0.91, "first move: {}", down[0]);
        assert!(down.windows(2).all(|w| w[1] < w[0] && w[0] - w[1] < 0.005));
        let want = 0.92 - (centre - 0.92);
        assert!((room.decks[0].tempo - want).abs() < 1e-9);

        // And back up, all the way: the fader is 8% above the deck now.
        tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, BOTTOM, TOP, 37));
        assert!((room.decks[0].tempo - (want + 0.16)).abs() < 1e-9);
        // Deck B and the others never moved.
        assert!(room.decks[1..].iter().all(|d| d.tempo == 1.0));
    }

    #[test]
    fn shift_tempo_goes_on_to_the_rooms_limit() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        // Top to bottom, SHIFT back to the top, again and again: 16% a
        // time, down to the room's limit (stopped), and no further.
        drive(&mut e, &mut room, &fader(0, 0x00, TOP, TOP, 1));
        assert!((room.decks[0].tempo - 1.08).abs() < 1e-9);
        for want in [0.92, 0.76, 0.60, 0.44, 0.28, 0.12, 0.0, 0.0] {
            let tempos = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, TOP, BOTTOM, 20));
            assert!(tempos.iter().all(|&t| t >= TEMPO_MIN));
            assert!((room.decks[0].tempo - want).abs() < 1e-9, "{want}");
            drive(&mut e, &mut room, &fader(0, 0x05, BOTTOM, TOP, 20));
        }
        // Pushing on against the limit, with the fine halves all over the
        // place, leaves the tempo exactly there.
        let pushed = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, TOP, BOTTOM, 37));
        assert!(pushed.iter().all(|&t| t == TEMPO_MIN), "{pushed:?}");
        drive(&mut e, &mut room, &fader(0, 0x05, BOTTOM, TOP, 20));
        // Coming back starts at once: the moves past the limit aren't owed
        // back (beyond one coarse step, 1/128 of the fader's travel).
        let up_1pct = (TOP as f64 - 0.01 / 0.16 * 16383.0).round() as u16;
        drive(&mut e, &mut room, &fader(0, 0x00, TOP, up_1pct, 1));
        assert_eq!(room.decks[0].tempo, TEMPO_MIN);
        drive(&mut e, &mut room, &fader(0, 0x00, up_1pct, TOP, 1));
        assert!((room.decks[0].tempo - 0.01).abs() < 1e-4);
        // The same upwards, to double speed.
        drive(&mut e, &mut room, &fader(0, 0x05, TOP, BOTTOM, 20));
        for _ in 0..14 {
            drive(&mut e, &mut room, &fader(0, 0x00, BOTTOM, TOP, 20));
            drive(&mut e, &mut room, &fader(0, 0x05, TOP, BOTTOM, 20));
        }
        assert_eq!(room.decks[0].tempo, TEMPO_MAX);
    }

    #[test]
    fn a_quick_move_onto_the_decks_tempo_doesnt_grab_it() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        // Fader at -2%, then SHIFT up to the centre: the deck is 2% below it.
        const MINUS_2: u16 = 6144;
        drive(&mut e, &mut room, &fader(0, 0x00, MINUS_2, MINUS_2, 1));
        let at_minus_2 = room.decks[0].tempo;
        assert!((at_minus_2 - 0.98).abs() < 1e-4);
        drive(&mut e, &mut room, &fader(0, 0x05, MINUS_2, CENTRE, 10));
        // One quick move straight back to -2%: the fader now reads the
        // deck's tempo, but it moved 2%, so the tempo moves 2%.
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, MINUS_2, 1));
        let quick = room.decks[0].tempo;
        assert!((quick - (at_minus_2 - 0.02)).abs() < 1e-4, "{quick}");

        // SHIFT-moving the fader exactly onto the deck's tempo puts it back
        // on the fader: from then on it sets the tempo directly.
        let on = ((quick - 1.0) / 0.16 + 0.5) * 16383.0;
        drive(
            &mut e,
            &mut room,
            &fader(0, 0x05, MINUS_2, on.round() as u16, 5),
        );
        assert_eq!(room.decks[0].tempo, quick);
        drive(
            &mut e,
            &mut room,
            &fader(0, 0x00, on.round() as u16, 2000, 5),
        );
        let want = 1.0 + (2000.0 / 16383.0 - 0.5) * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 1e-9);
    }

    #[test]
    fn shift_sync_after_shift_tempo_goes_to_where_the_fader_is() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = two_decks(&mut e);
        // -4% on the fader, then SHIFT moves the fader to +4%.
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 10));
        drive(&mut e, &mut room, &fader(0, 0x05, 4096, 12288, 10));
        assert!((room.decks[0].tempo - 0.96).abs() < 1e-4);
        // Right-clicking SYNC on screen uses the same position.
        assert!((e.hardware_tempo(0).unwrap() - 1.04).abs() < 1e-4);
        // SYNC, then SHIFT + SYNC: back on the fader, at +4%.
        drive(&mut e, &mut room, &[[0x90, 0x58, 127]]);
        assert!(room.decks[0].synced);
        drive(&mut e, &mut room, &[[0x90, 0x60, 127]]);
        assert!(!room.decks[0].synced);
        assert!((room.decks[0].tempo - 1.04).abs() < 1e-4);
        // The fader sets the tempo directly again.
        drive(&mut e, &mut room, &fader(0, 0x00, 12288, 10000, 3));
        let want = 1.0 + (10000.0 / 16383.0 - 0.5) * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 1e-9);
    }

    #[test]
    fn flx6_deck_switch_doesnt_make_the_tempo_jump() {
        // The DJ's report: move the fader on deck 1, switch to deck 3 and
        // move it there, switch back: deck 1's first move jumped, by as far
        // as the fader went on deck 3.
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut room = two_decks(&mut e);
        let at = |p: u16| 1.0 + (p as f64 / 16383.0 - 0.5) * 0.16;
        let left = |deck: u8| [[0x90 | deck, 0x3C, 0x7F], [0x90 | (deck ^ 2), 0x3C, 0x00]];
        // Deck A to -4%, on the fader.
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 10));
        let a = room.decks[0].tempo;
        assert!((a - at(4096)).abs() < 1e-9);

        // DECK: the left side plays deck C (nobody has touched it). Up to
        // +4%: C starts from 0% and moves by as much as the fader does
        // after its first reading, which only says where the fader is.
        assert!(drive(&mut e, &mut room, &left(2)).is_empty());
        let up = fader(2, 0x00, 4096, 12288, 10);
        let c = tempo_after_pairs(&mut e, &mut room, 2, &up);
        assert_eq!(c[0], 1.0, "switching alone changes nothing");
        assert!(
            c.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] < 0.01),
            "{c:?}"
        );
        let first = 4096 + (12288 - 4096) / 10;
        assert!((room.decks[2].tempo - (1.0 + at(12288) - at(first))).abs() < 1e-6);
        assert_eq!(room.decks[0].tempo, a, "deck A stays put");

        // DECK again: back to deck A. The fader is at +4% now, A at -4%.
        // A lone fine half first (its coarse half is the one from before
        // the switch) changes nothing either.
        assert!(drive(&mut e, &mut room, &left(0)).is_empty());
        assert!(drive(&mut e, &mut room, &[[0xB0, 0x20, 0x11]]).is_empty());
        let a_moves = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, 12288, 14000, 5));
        assert_eq!(a_moves[0], a, "no jump");
        assert!(a_moves
            .windows(2)
            .all(|w| w[1] > w[0] && w[1] - w[0] < 0.005));
        let first = 12288 + (14000 - 12288) / 5;
        assert!((room.decks[0].tempo - (a + at(14000) - at(first))).abs() < 1e-6);
        assert_eq!(room.decks[2].tempo, c[9], "deck C stays put");
        // The fader position is known again: SHIFT + SYNC puts A on it.
        drive(&mut e, &mut room, &[[0x90, 0x5D, 127]]);
        assert!((room.decks[0].tempo - at(14000)).abs() < 1e-6);
    }

    /// Something a DJ at another booth did.
    fn partner(room: &mut RoomState, action: Action) {
        room.apply(&crate::model::Event {
            time: 900_000,
            origin: 2,
            seq: 1,
            action,
        });
    }

    /// SYNC on and off again on deck A, by the partner, and off on B.
    fn sync_and_off(room: &mut RoomState) {
        partner(room, Action::Sync { deck: 0, on: true });
        assert!(room.decks[0].synced && room.decks[1].synced);
        partner(room, Action::Sync { deck: 0, on: false });
        assert!(!room.decks[0].synced && room.decks[1].synced);
        assert_eq!(room.decks[0].tempo, 1.0);
        partner(room, Action::Sync { deck: 1, on: false });
        assert!(!room.decks[1].synced);
    }

    /// How far (in tempo) a 14-bit fader moves between two positions.
    fn travel(from: u16, to: u16) -> f64 {
        (to as f64 - from as f64) / 16383.0 * 0.16
    }

    /// +3% and +4% on an 8% tempo fader.
    const PLUS_3: u16 = 11264;
    const PLUS_4: u16 = 12288;

    #[test]
    fn after_sync_off_the_fader_moves_the_tempo_by_as_much_as_it_moves() {
        // The fader on A at +3%, A synced, SYNC off: A plays at 0%, and
        // pushing the fader up 1% from +3% gives +1%.
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut room = two_decks(&mut e);
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, PLUS_3, 10));
        assert!((room.decks[0].tempo - 1.03).abs() < 1e-4, "on the fader");
        drive(&mut e, &mut room, &[[0x90, 0x58, 127], [0x90, 0x58, 0]]);
        assert!(room.decks[0].synced && room.decks[1].synced);
        assert!((room.decks[0].tempo - 115.0 / 128.0).abs() < 1e-4);
        drive(&mut e, &mut room, &[[0x90, 0x58, 127], [0x90, 0x58, 0]]);
        assert_eq!(room.decks[0].tempo, 1.0, "irrespective of the fader");
        let up = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, PLUS_3, PLUS_4, 8));
        assert!(
            up.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] < 0.002) && up[0] < 1.002,
            "{up:?}"
        );
        assert!((room.decks[0].tempo - 1.0 - travel(PLUS_3, PLUS_4)).abs() < 1e-9);
        // All the way down: no jump onto the fader on the way past 0%.
        let down = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, PLUS_4, BOTTOM, 60));
        assert!(down.windows(2).all(|w| w[1] < w[0] && w[0] - w[1] < 0.003));
        assert!((room.decks[0].tempo - 1.0 - travel(PLUS_3, BOTTOM)).abs() < 1e-9);

        // With the fader exactly on 0% it's on the fader, as ever.
        let mut room = two_decks(&mut e);
        sync_and_off(&mut room);
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, PLUS_3, 10));
        assert!((room.decks[0].tempo - 1.0 - travel(CENTRE, PLUS_3)).abs() < 1e-4);
    }

    #[test]
    fn a_fader_not_heard_from_yet_doesnt_make_the_tempo_jump_after_sync_off() {
        let room = || {
            let mut e = MidiEngine::new(Mapping::empty("test"), 0.08);
            let mut room = two_decks(&mut e);
            room.decks[0].tempo = 1.0;
            room
        };
        // A deck nobody has touched takes the fader where it is.
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut untouched = room();
        drive(&mut e, &mut untouched, &fader(0, 0x00, PLUS_3, PLUS_3, 1));
        assert!((untouched.decks[0].tempo - 1.03).abs() < 1e-4);

        for same_bpm in [false, true] {
            // Synced and off again (even if it never changed the tempo): the
            // first reading, coarse half and fine half, only says where the
            // fader is.
            let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
            let mut room = room();
            if same_bpm {
                room.decks[1].grid = room.decks[0].grid;
            }
            sync_and_off(&mut room);
            // 0x2A40 has a fine half of its own: 0x40.
            let first = fader(0, 0x00, 0x2A40, 0x2A40, 1);
            assert!(drive(&mut e, &mut room, &first).is_empty());
            assert_eq!(room.decks[0].tempo, 1.0);
            assert!((e.hardware_tempo(0).unwrap() - 1.0 - travel(CENTRE, 0x2A40)).abs() < 1e-4);
            drive(&mut e, &mut room, &fader(0, 0x00, 0x2A40, 0x3000, 4));
            assert!((room.decks[0].tempo - 1.0 - travel(0x2A40, 0x3000)).abs() < 1e-9);
        }

        // The same from a 7-bit fader (the SC Live 4's pitch fader).
        let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08);
        let mut seven = room();
        sync_and_off(&mut seven);
        assert!(drive(&mut e, &mut seven, &[[0xB4, 0x1F, 90]]).is_empty());
        drive(&mut e, &mut seven, &[[0xB4, 0x1F, 91], [0xB4, 0x1F, 92]]);
        let moved = (centred(92) - centred(90)) as f64 * 0.16;
        assert!((seven.decks[0].tempo - 1.0 - moved).abs() < 1e-6);
    }

    #[test]
    fn a_deck_switch_after_sync_off_doesnt_make_the_tempo_jump() {
        let left = |deck: u8| [[0x90 | deck, 0x3C, 0x7F], [0x90 | (deck ^ 2), 0x3C, 0x00]];
        for heard in [true, false] {
            // `heard`: A's fader had been at -4% before. Either way the
            // fader goes up to +4% driving deck C, with SYNC on and off on
            // deck A meanwhile.
            let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
            let mut room = two_decks(&mut MidiEngine::new(Mapping::empty("test"), 0.08));
            if heard {
                drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 10));
            }
            drive(&mut e, &mut room, &left(2));
            if heard {
                drive(&mut e, &mut room, &fader(2, 0x00, 4096, PLUS_4, 10));
            }
            sync_and_off(&mut room);
            drive(&mut e, &mut room, &left(0));
            // The first reading only says where it is (both halves, even if
            // no tempo fader has sent any before).
            let first = fader(0, 0x00, 0x3040, 0x3040, 1);
            assert!(drive(&mut e, &mut room, &first).is_empty(), "{heard}");
            assert_eq!(room.decks[0].tempo, 1.0);
            let on = tempo_after_pairs(&mut e, &mut room, 0, &fader(0, 0x00, 0x3040, 0x3400, 5));
            assert!(
                (on[4] - 1.0 - travel(0x3040, 0x3400)).abs() < 1e-9,
                "{on:?}"
            );
        }
    }

    #[test]
    fn flx6_master_buttons() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut room = two_decks(&mut e);
        let local = LocalParams::default();
        let master = |room: &RoomState, e: &MidiEngine| -> Vec<u8> {
            let lights = e.leds(room, &local);
            (0..4)
                .filter(|ch| lights.contains(&((0x90 | ch, 0x5C), true)))
                .collect()
        };
        assert_eq!(master(&room, &e), [0u8; 0]);
        // MASTER on deck 1, then on deck 2: its light moves.
        drive(&mut e, &mut room, &[[0x90, 0x5C, 127], [0x90, 0x5C, 0]]);
        assert_eq!((room.master, master(&room, &e)), (Some(0), vec![0]));
        drive(&mut e, &mut room, &[[0x91, 0x5C, 127], [0x91, 0x5C, 0]]);
        assert_eq!((room.master, master(&room, &e)), (Some(1), vec![1]));
        // Deck 3 has no track: nothing.
        drive(&mut e, &mut room, &[[0x92, 0x5C, 127], [0x92, 0x5C, 0]]);
        assert_eq!(room.master, Some(1));
        // SYNC on the master, which nobody follows: nothing. On deck 1: both
        // SYNC lights come on.
        let sync = |room: &RoomState, e: &MidiEngine| -> Vec<u8> {
            let lights = e.leds(room, &local);
            (0..4)
                .filter(|ch| lights.contains(&((0x90 | ch, 0x58), true)))
                .collect()
        };
        drive(&mut e, &mut room, &[[0x91, 0x58, 127], [0x91, 0x58, 0]]);
        assert_eq!(sync(&room, &e), [0u8; 0]);
        drive(&mut e, &mut room, &[[0x90, 0x58, 127], [0x90, 0x58, 0]]);
        assert_eq!((sync(&room, &e), master(&room, &e)), (vec![0, 1], vec![1]));
        // SHIFT + MASTER is nothing here; SHIFT + SYNC turns sync off, on
        // that deck only.
        drive(&mut e, &mut room, &[[0x90, 0x60, 127], [0x90, 0x60, 0]]);
        assert_eq!(sync(&room, &e), [0, 1]);
        drive(&mut e, &mut room, &[[0x90, 0x5D, 127], [0x90, 0x5D, 0]]);
        assert_eq!(sync(&room, &e), [1]);
        drive(&mut e, &mut room, &[[0x91, 0x5D, 127], [0x91, 0x5D, 0]]);
        assert_eq!(sync(&room, &e), [0u8; 0]);
    }

    #[test]
    fn saved_flx6_mappings_gain_master_and_the_right_shift_sync() {
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        let off = |b: &Binding| matches!(b.target, Target::SyncOff { .. });
        let made = |m: &mut Mapping| {
            m.bindings
                .retain(|b| !matches!(b.target, Target::SyncMaster { .. }));
            for b in m.bindings.iter_mut().filter(|b| off(b)) {
                b.trigger.number = 0x60;
            }
        };
        // Saved by preset 13: four MASTER buttons are new, and the four
        // SHIFT + SYNCs move.
        let mut saved = preset.clone();
        saved.preset_version = 13;
        made(&mut saved);
        let before = saved.clone();
        assert_eq!(saved.upgrade_from(&preset), 4 + 4);
        assert!(lacks(&saved, &preset).is_empty() && lacks(&preset, &saved).is_empty());
        assert_eq!(saved.upgrade_from(&preset), 0, "only once");

        // What the DJ changed stays: deck 1's SHIFT + MASTER on something
        // else, deck 2's SHIFT + SYNC (they'd found it) on something else,
        // deck 3's sync off learned on another button, deck 4's MASTER.
        let mut dj = before.clone();
        dj.bindings
            .retain(|b| !(off(b) && matches!(b.target.deck(), Some(0 | 2))));
        dj.bind(Trigger::note(0, 0x60), Target::BackToStart { deck: 0 });
        dj.bind(Trigger::note(1, 0x5D), Target::Play { deck: 1 });
        dj.bind(Trigger::note(2, 0x22), Target::SyncOff { deck: 2 });
        dj.bind(Trigger::note(3, 0x5C), Target::Reloop { deck: 3 });
        dj.upgrade_from(&preset);
        let does = |ch: u8, note: u8| -> Vec<Target> {
            dj.bindings
                .iter()
                .filter(|b| b.trigger == Trigger::note(ch, note))
                .map(|b| b.target)
                .collect()
        };
        assert_eq!(does(0, 0x60), [Target::BackToStart { deck: 0 }]);
        assert_eq!(does(0, 0x5D), [Target::SyncOff { deck: 0 }]);
        assert_eq!(does(1, 0x5D), [Target::Play { deck: 1 }]);
        assert_eq!(
            does(1, 0x60),
            [Target::SyncOff { deck: 1 }],
            "nowhere to go"
        );
        assert_eq!(does(2, 0x22), [Target::SyncOff { deck: 2 }]);
        assert_eq!(does(3, 0x5D), [Target::SyncOff { deck: 3 }]);
        assert_eq!(does(3, 0x60), []);
        assert_eq!(does(3, 0x5C), [Target::Reloop { deck: 3 }]);
        for ch in 0..3 {
            assert_eq!(does(ch, 0x5C), [Target::SyncMaster { deck: ch }]);
        }

        // From preset 6, where decks 3 and 4 still drove A and B.
        let mut old = flx6_v6();
        old.upgrade_from(&preset);
        for deck in 0..4 {
            let to = |t: Target| old.bindings.iter().find(|b| b.target == t).unwrap().trigger;
            assert_eq!(to(Target::SyncOff { deck }), Trigger::note(deck, 0x5D));
            assert_eq!(to(Target::SyncMaster { deck }), Trigger::note(deck, 0x5C));
        }
        assert!(!old.bindings.iter().any(|b| b.trigger.number == 0x60
            && b.trigger.kind == MidiKind::Note
            && b.trigger.channel < 4));
    }

    #[test]
    fn two_deck_pioneers_keep_their_shift_sync_and_the_ddj_400_has_a_long_press() {
        let bound = |name: &str, note: u8| -> Vec<Target> {
            let m = builtin_preset(name).unwrap();
            m.bindings
                .iter()
                .filter(|b| b.trigger == Trigger::note(1, note))
                .map(|b| b.target)
                .collect()
        };
        for name in ["DDJ-400", "DDJ-FLX4"] {
            assert_eq!(bound(name, 0x58), [Target::Sync { deck: 1 }], "{name}");
            assert_eq!(bound(name, 0x60), [Target::SyncOff { deck: 1 }], "{name}");
            assert_eq!(bound(name, 0x5D), [], "{name}");
        }
        assert_eq!(bound("DDJ-400", 0x5C), [Target::SyncMaster { deck: 1 }]);
        assert_eq!(bound("DDJ-FLX4", 0x5C), []);
        // Saved DDJ-400 mappings gain it, and keep SHIFT + SYNC where it is.
        let preset = builtin_preset("DDJ-400").unwrap();
        let mut saved = preset.clone();
        saved.preset_version = 13;
        saved
            .bindings
            .retain(|b| !matches!(b.target, Target::SyncMaster { .. }));
        assert_eq!(saved.upgrade_from(&preset), 2);
        assert!(lacks(&saved, &preset).is_empty() && lacks(&preset, &saved).is_empty());
    }

    #[test]
    fn master_can_be_learned_where_no_preset_has_it() {
        for name in ["SC LIVE 4", "DJControl Inpulse 200 Mk2"] {
            let mut e = MidiEngine::new(builtin_preset(name).unwrap(), 0.08);
            let target = Target::SyncMaster { deck: 0 };
            assert_eq!(e.mapping.binding_for(target), None, "{name}");
            e.learn = Some(target);
            send(&mut e, [0x94, 0x30, 127]);
            assert_eq!(
                send(&mut e, [0x94, 0x30, 127]),
                act(Action::Master { deck: 0 }),
                "{name}"
            );
        }
    }

    #[test]
    fn shift_tempo_on_synced_decks() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = two_decks(&mut e);
        // A syncs to B: B is the master, A plays at B's 115 BPM.
        drive(&mut e, &mut room, &[[0x90, 0x58, 127]]);
        assert_eq!(room.master, Some(1));
        let locked = |room: &RoomState| {
            (room.decks[0].tempo * 128.0 - room.decks[1].tempo * 115.0).abs() < 1e-6
        };
        let synced = room.decks[0].tempo;
        assert!(locked(&room));

        // A's fader down 4%: A moves 4% and carries the master.
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 15));
        assert!((room.decks[0].tempo - (synced - 0.04)).abs() < 1e-4);
        assert!(locked(&room));
        // SHIFT + A's fader back to the centre: neither deck moves.
        let before = (room.decks[0].tempo, room.decks[1].tempo);
        assert!(drive(&mut e, &mut room, &fader(0, 0x05, 4096, CENTRE, 15)).is_empty());
        assert_eq!((room.decks[0].tempo, room.decks[1].tempo), before);
        // Down 4% again: both go lower still, still locked.
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 15));
        assert!((room.decks[0].tempo - (synced - 0.08)).abs() < 1e-4);
        assert!(locked(&room));

        // The master's own fader: SHIFT down, then up 2% from where B is.
        let b = room.decks[1].tempo;
        assert!(drive(&mut e, &mut room, &fader(1, 0x05, CENTRE, 0, 15)).is_empty());
        drive(&mut e, &mut room, &fader(1, 0x00, 0, 2048, 15));
        assert!((room.decks[1].tempo - (b + 0.02)).abs() < 1e-4);
        assert!(locked(&room));
        assert!(room.decks[0].synced);
    }

    #[test]
    fn shift_tempo_then_the_partner_moves_the_deck() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        let partner = |room: &mut RoomState, tempo: f64| {
            room.apply(&crate::model::Event {
                time: 5_000_000,
                origin: 2,
                seq: 1,
                action: Action::Tempo { deck: 0, tempo },
            })
        };
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 10));
        drive(&mut e, &mut room, &fader(0, 0x05, 4096, CENTRE, 10));
        // The partner sets the deck to +2% on their screen. Moving our
        // fader down 2% starts from there.
        partner(&mut room, 1.02);
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 6144, 10));
        assert!((room.decks[0].tempo - 1.0).abs() < 1e-4);
        // The partner puts the deck where our fader sits: it's on the fader
        // again, and sets the tempo directly.
        let here = e.hardware_tempo(0).unwrap();
        partner(&mut room, here);
        drive(&mut e, &mut room, &fader(0, 0x00, 6144, 3000, 10));
        let want = 1.0 + (3000.0 / 16383.0 - 0.5) * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 1e-9);
    }

    #[test]
    fn learned_shift_tempo_and_a_controller_that_cant_tell() {
        let (room, local) = (RoomState::default(), LocalParams::default());
        // Learn SHIFT + tempo fader from the FLX6's shifted pair.
        let mut e = engine();
        e.learn = Some(Target::TempoShift { deck: 0 });
        let out = e.handle(&[0xb0, 0x05, 70], &room, &local);
        assert!(matches!(&out[0], MidiOut::Learned(b) if b.trigger == Trigger::cc(0, 0x05)));
        assert!(e.handle(&[0xb0, 0x25, 3], &room, &local).is_empty());

        // A controller that sends the same message with SHIFT held: if both
        // get learned on it, it stays a plain tempo fader.
        let mut e = engine();
        e.mapping
            .bind(Trigger::cc(0, 0x1F), Target::TempoShift { deck: 0 });
        e.mapping
            .bind(Trigger::cc(0, 0x1F), Target::Tempo { deck: 0 });
        let mut room = RoomState::default();
        drive(&mut e, &mut room, &[[0xb0, 0x1F, 64]]);
        drive(&mut e, &mut room, &[[0xb0, 0x1F, 30]]);
        let want = 1.0 + (centred(30) as f64 - 0.5) * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 1e-6);
    }

    #[test]
    fn saved_v7_and_v8_mappings_gain_shift_tempo() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        let browse = |t: &Target| matches!(t, Target::BrowsePress | Target::BrowseBack);
        let shift_tempo = |t: &Target| matches!(t, Target::TempoShift { .. });
        // Saved by preset 8 (v0.11.2 to v0.11.4): SHIFT + TEMPO on all four
        // decks. Saved by preset 7: also the browse knob's press and BACK.
        for (version, added) in [(8, 4), (7, 4 + 2)] {
            let mut saved = preset.clone();
            saved.preset_version = version;
            saved.jog_ticks_per_rev = Some(6387.0);
            saved
                .bindings
                .retain(|b| !shift_tempo(&b.target) && (version > 7 || !browse(&b.target)));
            assert_eq!(saved.upgrade_from(&preset), added, "preset {version}");
            assert_eq!(saved.preset_version, PRESET_VERSION);
            assert_eq!(saved.bindings.len(), preset.bindings.len());
            for deck in 0..4 {
                let b = saved.binding_for(Target::TempoShift { deck }).unwrap();
                assert_eq!(b.trigger, Trigger::cc(deck, 0x05));
            }
            assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
            assert_eq!(saved.upgrade_from(&preset), 0, "only once");
            // And it works: SHIFT + TEMPO moves the fader, not the tempo.
            let mut e = MidiEngine::new(saved, 0.08);
            let mut room = RoomState::default();
            drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, BOTTOM, 10));
            assert!(drive(&mut e, &mut room, &fader(0, 0x05, BOTTOM, CENTRE, 10)).is_empty());
            drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, 4096, 10));
            assert!(
                (room.decks[0].tempo - 0.88).abs() < 1e-4,
                "preset {version}"
            );
        }
    }

    #[test]
    fn leds_follow_the_room() {
        let e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        room.decks[1].playing = true;
        room.decks[0].hot_cues[2] = Some(1.0);
        let leds = e.leds(&room, &LocalParams::default());
        let on = |k: (u8, u8)| leds.iter().find(|(kk, _)| *kk == k).map(|x| x.1);
        assert_eq!(on((0x91, 0x0B)), Some(true)); // deck B play
        assert_eq!(on((0x90, 0x0B)), Some(false)); // deck A play
        assert_eq!(on((0x97, 0x02)), Some(true)); // deck A pad 3
        assert_eq!(on((0x97, 0x03)), Some(false));
    }

    #[test]
    fn shift_cue_and_held_pads() {
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        let act = |a| vec![MidiOut::Action(a)];
        // SHIFT + CUE on deck 2, and on deck 4: back to the start.
        let start = |deck| act(Action::Seek { deck, pos: 0.0 });
        assert_eq!(e.handle(&[0x91, 0x48, 127], &room, &local), start(1));
        assert!(e.handle(&[0x91, 0x48, 0], &room, &local).is_empty());
        assert_eq!(e.handle(&[0x93, 0x48, 127], &room, &local), start(3));
        // Pads report their release too, for gated hot cues.
        assert_eq!(
            e.handle(&[0x97, 0x02, 127], &room, &local),
            act(Action::HotCue { deck: 0, slot: 2 })
        );
        assert_eq!(
            e.handle(&[0x87, 0x02, 0], &room, &local),
            act(Action::HotCueUp { deck: 0, slot: 2 })
        );
        // SHIFT + pad still clears, and its release does nothing.
        assert_eq!(
            e.handle(&[0x98, 0x02, 127], &room, &local),
            act(Action::ClearHotCue { deck: 0, slot: 2 })
        );
        assert!(e.handle(&[0x98, 0x02, 0], &room, &local).is_empty());
    }

    #[test]
    fn flx6_loop_controls_as_recorded() {
        // Messages recorded from a DDJ-FLX6 with Tandem's MIDI monitor.
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        let act = |a| vec![MidiOut::Action(a)];
        let mut press = |msg: [u8; 3]| {
            let out = e.handle(&msg, &room, &local);
            // Every button and pad's release does nothing.
            assert!(e.handle(&[msg[0], msg[1], 0], &room, &local).is_empty());
            out
        };
        // Quantized unless the DJ turned it off.
        let loop_in = |deck| Action::LoopIn {
            deck,
            quantize: true,
        };
        assert_eq!(press([0x90, 0x10, 0x7F]), act(loop_in(0)));
        assert_eq!(
            press([0x90, 0x11, 0x7F]),
            act(Action::LoopOut {
                deck: 0,
                quantize: true
            })
        );
        assert_eq!(press([0x90, 0x4D, 0x7F]), act(Action::Reloop { deck: 0 }));
        assert_eq!(
            press([0x90, 0x4C, 0x7F]),
            act(Action::BeatLoop {
                deck: 0,
                beats: 4.0
            }),
            "SHIFT + IN"
        );
        assert_eq!(
            press([0x90, 0x51, 0x7F]),
            act(Action::LoopHalve { deck: 0 })
        );
        assert_eq!(
            press([0x90, 0x53, 0x7F]),
            act(Action::LoopDouble { deck: 0 })
        );
        assert_eq!(press([0x91, 0x10, 0x7F]), act(loop_in(1)));
        assert_eq!(press([0x91, 0x4D, 0x7F]), act(Action::Reloop { deck: 1 }));
        // BEAT LOOP pads (SHIFT + BEAT JUMP): ¼ to 32 beats.
        for (i, beats) in BEAT_LOOPS.iter().enumerate() {
            let pad = 0x60 + i as u8;
            assert_eq!(
                press([0x97, pad, 0x7F]),
                act(Action::BeatLoop {
                    deck: 0,
                    beats: *beats
                })
            );
            assert_eq!(
                press([0x99, pad, 0x7F]),
                act(Action::BeatLoop {
                    deck: 1,
                    beats: *beats
                })
            );
        }
        // Left alone: SHIFT + OUT, SHIFT + RELOOP/EXIT, SHIFT + ◀/▶, and
        // SHIFT + BEAT JUMP pads.
        for msg in [
            [0x90, 0x77, 0x7F],
            [0x90, 0x50, 0x7F],
            [0x90, 0x61, 0x7F],
            [0x90, 0x62, 0x7F],
            [0x98, 0x20, 0x7F],
            [0x9E, 0x27, 0x7F],
        ] {
            assert!(press(msg).is_empty(), "{msg:02X?}");
        }
        // Quantize turned off in Settings: IN and OUT go to the playhead.
        e.quantize_loops = false;
        assert_eq!(
            e.handle(&[0x90, 0x10, 0x7F], &room, &local),
            act(Action::LoopIn {
                deck: 0,
                quantize: false
            })
        );
    }

    #[test]
    fn flx6_beat_jump_pads_roll_while_held() {
        // Pioneer's MIDI list: BEAT JUMP pads 1–8 send notes 0x20–0x27 on
        // the pad channel (8, 10, 12, 14 for decks 1–4), 0x7F pressed and
        // 0x00 let go.
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        let roll = |deck, beats, on| vec![MidiOut::Action(Action::Roll { deck, beats, on })];
        for (deck, status) in [(0u8, 0x97u8), (1, 0x99), (2, 0x9B), (3, 0x9D)] {
            for (i, beats) in ROLLS.iter().enumerate() {
                let pad = 0x20 + i as u8;
                assert_eq!(
                    e.handle(&[status, pad, 0x7F], &room, &local),
                    roll(deck, *beats, true),
                    "deck {deck} pad {}",
                    i + 1
                );
                assert_eq!(
                    e.handle(&[status, pad, 0x00], &room, &local),
                    roll(deck, *beats, false)
                );
            }
        }
        assert_eq!(ROLLS[0], 1.0 / 16.0, "top row, short to long");
        assert_eq!(ROLLS[7], 8.0);
        // Two pads held: the latest rolls, and letting go of it goes back
        // to the other one's size.
        let half = [0x97, 0x23, 0x7F];
        let quarter = [0x97, 0x22, 0x7F];
        let up = |m: [u8; 3]| [m[0], m[1], 0];
        assert_eq!(e.handle(&half, &room, &local), roll(0, 0.5, true));
        assert_eq!(e.handle(&quarter, &room, &local), roll(0, 0.25, true));
        assert_eq!(e.handle(&up(quarter), &room, &local), roll(0, 0.5, true));
        assert_eq!(e.handle(&up(half), &room, &local), roll(0, 0.5, false));
        // Let go of the earlier one first: the latest keeps rolling.
        assert_eq!(e.handle(&half, &room, &local), roll(0, 0.5, true));
        assert_eq!(e.handle(&quarter, &room, &local), roll(0, 0.25, true));
        assert!(e.handle(&up(half), &room, &local).is_empty());
        assert_eq!(e.handle(&up(quarter), &room, &local), roll(0, 0.25, false));
        // A note-off message lets go too; a release never pressed does nothing.
        assert_eq!(
            e.handle(&[0x99, 0x24, 0x7F], &room, &local),
            roll(1, 1.0, true)
        );
        assert_eq!(
            e.handle(&[0x89, 0x24, 0x40], &room, &local),
            roll(1, 1.0, false)
        );
        assert!(e.handle(&[0x89, 0x24, 0x40], &room, &local).is_empty());
    }

    #[test]
    fn roll_pads_light_while_held() {
        let e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        let on = |room: &RoomState, k: (u8, u8)| {
            let leds = e.leds(room, &LocalParams::default());
            leds.iter().find(|(kk, _)| *kk == k).map(|x| x.1)
        };
        room.decks[0] = crate::model::DeckState {
            track: Some(crate::model::TrackId([1; 32])),
            duration: 100.0,
            playing: true,
            ..Default::default()
        };
        room.apply(&crate::model::Event {
            time: 1_000_000,
            origin: 1,
            seq: 1,
            action: Action::Roll {
                deck: 0,
                beats: 0.5,
                on: true,
            },
        });
        assert!(room.decks[0].roll.is_some());
        assert_eq!(on(&room, (0x97, 0x23)), Some(true), "pad 4: ½ beat");
        for k in [(0x97, 0x22), (0x97, 0x24), (0x99, 0x23), (0x9B, 0x23)] {
            assert_eq!(on(&room, k), Some(false), "{k:02X?}");
        }
        room.decks[0].roll = None;
        assert_eq!(on(&room, (0x97, 0x23)), Some(false));
    }

    #[test]
    fn saved_v7_v8_and_v9_mappings_gain_the_roll_pads() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        let rolls = |t: &Target| matches!(t, Target::Roll { .. });
        let shift_tempo = |t: &Target| matches!(t, Target::TempoShift { .. });
        let browse = |t: &Target| matches!(t, Target::BrowsePress | Target::BrowseBack);
        // Saved by preset 9 (v0.11.5 and v0.11.6): just the roll pads are
        // new. Preset 8: SHIFT + TEMPO on all four decks too. Preset 7: and
        // the browse knob's press and BACK.
        for (version, added) in [(9, 32), (8, 32 + 4), (7, 32 + 4 + 2)] {
            let mut saved = preset.clone();
            saved.preset_version = version;
            saved.jog_ticks_per_rev = Some(6387.0);
            saved.bindings.retain(|b| {
                !rolls(&b.target)
                    && (version > 8 || !shift_tempo(&b.target))
                    && (version > 7 || !browse(&b.target))
            });
            // The DJ learned deck 2's BEAT JUMP pad 8 onto PLAY: that stays.
            let custom = Trigger::note(9, 0x27);
            saved.bind(custom, Target::Play { deck: 1 });
            assert_eq!(saved.upgrade_from(&preset), added - 1, "preset {version}");
            assert_eq!(saved.preset_version, PRESET_VERSION);
            assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
            assert_eq!(saved.bindings.len(), preset.bindings.len());
            let at = |t: Trigger| {
                saved
                    .bindings
                    .iter()
                    .filter(|b| b.trigger == t)
                    .map(|b| b.target)
                    .collect::<Vec<_>>()
            };
            assert_eq!(at(custom), [Target::Play { deck: 1 }]);
            assert_eq!(
                at(Trigger::note(13, 0x20)),
                [Target::Roll { deck: 3, size: 0 }]
            );
            assert_eq!(saved.upgrade_from(&preset), 0, "only once");
            // And they roll.
            let mut e = MidiEngine::new(saved, 0.08);
            let (room, local) = (RoomState::default(), LocalParams::default());
            assert_eq!(
                e.handle(&[0x97, 0x23, 0x7F], &room, &local),
                vec![MidiOut::Action(Action::Roll {
                    deck: 0,
                    beats: 0.5,
                    on: true
                })]
            );
        }
        // Two-deck Pioneers get them on A and B.
        let small = pioneer_ddj("DDJ-FLX4", "test", 2, 720.0);
        assert_eq!(
            small.bindings.iter().filter(|b| rolls(&b.target)).count(),
            16
        );
    }

    #[test]
    fn saved_v4_mappings_gain_the_loop_controls() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        let mut saved = preset.clone();
        saved.preset_version = 4;
        saved.bindings.retain(|b| {
            !matches!(
                b.target,
                Target::LoopIn { .. }
                    | Target::LoopOut { .. }
                    | Target::Reloop { .. }
                    | Target::LoopHalve { .. }
                    | Target::LoopDouble { .. }
                    | Target::BeatLoop { .. }
            )
        });
        // Six loop buttons and eight pads on each of the four hardware decks.
        assert_eq!(saved.upgrade_from(&preset), 4 * (6 + 8));
        assert_eq!(saved.bindings.len(), preset.bindings.len());
    }

    #[test]
    fn saved_v5_mappings_gain_the_level_meters() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        let mut json = serde_json::to_value(&preset).unwrap();
        json["preset_version"] = 5.into();
        json.as_object_mut().unwrap().remove("meters");
        let mut saved: Mapping = serde_json::from_value(json).unwrap();
        assert!(saved.meters.is_empty());
        assert_eq!(saved.upgrade_from(&preset), 4);
        assert_eq!(saved.meters, preset.meters);
        assert_eq!(saved.bindings.len(), preset.bindings.len());
    }

    #[test]
    fn flx6_browse_section() {
        // Messages from Pioneer's DDJ-FLX6 MIDI list, section 4 (BROWSE),
        // all on MIDI channel 7.
        let mut e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        let mut h = |msg: [u8; 3]| e.handle(&msg, &room, &local);
        // Turning: 1/127 style.
        assert_eq!(h([0xB6, 0x40, 0x01]), vec![MidiOut::Browse(1)]);
        assert_eq!(h([0xB6, 0x40, 0x03]), vec![MidiOut::Browse(3)]);
        assert_eq!(h([0xB6, 0x40, 0x7F]), vec![MidiOut::Browse(-1)]);
        // Pressing the knob, and BACK; their releases do nothing.
        assert_eq!(h([0x96, 0x41, 0x7F]), vec![MidiOut::BrowsePress]);
        assert!(h([0x96, 0x41, 0x00]).is_empty());
        assert!(h([0x86, 0x41, 0x00]).is_empty());
        assert_eq!(h([0x96, 0x65, 0x7F]), vec![MidiOut::BrowseBack]);
        assert!(h([0x96, 0x65, 0x00]).is_empty());
        // LOAD still loads the selected track, on all four decks.
        for deck in 0..4 {
            assert_eq!(
                h([0x96, 0x46 + deck, 0x7F]),
                vec![MidiOut::LoadSelected(deck)]
            );
        }
        // Left alone: SHIFT + turn, SHIFT + press, SHIFT + BACK, VIEW.
        for msg in [
            [0xB6, 0x64, 0x01],
            [0x96, 0x42, 0x7F],
            [0x96, 0x66, 0x7F],
            [0x96, 0x7A, 0x7F],
            [0x96, 0x67, 0x7F],
            [0x96, 0x68, 0x7F],
        ] {
            assert!(h(msg).is_empty(), "{msg:02X?}");
        }
    }

    #[test]
    fn saved_v7_mappings_gain_the_browse_press_and_back() {
        let preset = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        let new = |t: &Target| matches!(t, Target::BrowsePress | Target::BrowseBack);
        let mut saved = preset.clone();
        saved.preset_version = 7;
        saved.jog_ticks_per_rev = Some(6387.0);
        saved.bindings.retain(|b| !new(&b.target));
        assert_eq!(saved.upgrade_from(&preset), 2);
        assert_eq!(saved.bindings.len(), preset.bindings.len());
        assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
        let mut e = MidiEngine::new(saved, 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        assert_eq!(
            e.handle(&[0x96, 0x41, 0x7F], &room, &local),
            vec![MidiOut::BrowsePress]
        );
        assert_eq!(
            e.handle(&[0x96, 0x65, 0x7F], &room, &local),
            vec![MidiOut::BrowseBack]
        );

        // A DJ who had put BACK on something else keeps it.
        let mut saved = preset.clone();
        saved.preset_version = 7;
        saved.bindings.retain(|b| !new(&b.target));
        saved.bind(Trigger::note(6, 0x65), Target::Play { deck: 0 });
        assert_eq!(saved.upgrade_from(&preset), 1);
        let back: Vec<_> = saved
            .bindings
            .iter()
            .filter(|b| b.trigger == Trigger::note(6, 0x65))
            .map(|b| b.target)
            .collect();
        assert_eq!(back, vec![Target::Play { deck: 0 }]);
    }

    #[test]
    fn browse_press_and_back_can_be_learned() {
        // A Denon SC Live 4 (user mapping): browse push is note 0x06 on
        // channel 16.
        let mut e = engine();
        let (room, local) = (RoomState::default(), LocalParams::default());
        assert!(Target::all().contains(&Target::BrowsePress));
        assert!(Target::all().contains(&Target::BrowseBack));
        e.learn = Some(Target::BrowsePress);
        let out = e.handle(&[0x9F, 0x06, 0x7F], &room, &local);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == Trigger::note(15, 0x06)),
            "{out:?}"
        );
        assert!(e.handle(&[0x8F, 0x06, 0x00], &room, &local).is_empty());
        assert_eq!(
            e.handle(&[0x9F, 0x06, 0x7F], &room, &local),
            vec![MidiOut::BrowsePress]
        );
    }

    #[test]
    fn level_meters_follow_the_channels() {
        let e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let db = |db: f32| 10f32.powf(db / 20.0);
        let levels = Levels {
            channels: [db(-6.0), 0.0, db(-20.0), db(1.0)],
            master: [db(-3.0); 2],
        };
        let out = e.meters(&levels);
        // Mixer channels 1–4 show decks A–D.
        assert_eq!(
            out,
            vec![
                ((0xB0, 0x02), pioneer_meter_value(db(-6.0))),
                ((0xB1, 0x02), 0),
                ((0xB2, 0x02), pioneer_meter_value(db(-20.0))),
                ((0xB3, 0x02), 127),
            ]
        );
        // A two-deck controller has two.
        let e = MidiEngine::new(pioneer_ddj("DDJ-FLX4", "test", 2, 720.0), 0.08);
        assert_eq!(e.meters(&levels).len(), 2);
        // The FLX6's lights come on at 37–40, 65–69, 85–88, 101–106 and
        // 119 (measured): count them at a level.
        let lights = |db_fs: f32| {
            let v = pioneer_meter_value(db(db_fs));
            [(37, 40), (65, 69), (85, 88), (101, 106), (119, 119)]
                .iter()
                .map(|&(lo, hi)| {
                    assert!(v < lo || v >= hi, "{db_fs} dB: {v} is ambiguous");
                    (v >= hi) as u8
                })
                .sum::<u8>()
        };
        for (db_fs, want) in [
            (-60.0, 0),
            (-26.0, 0),
            (-24.0, 1),
            (-16.0, 1),
            (-14.0, 2),
            (-9.0, 2),
            (-8.0, 3),
            (-5.0, 3),
            (-3.0, 4),
            (-0.01, 4),
            (0.0, 5),
            (6.0, 5),
        ] {
            assert_eq!(lights(db_fs), want, "{db_fs} dB");
        }
        assert_eq!(pioneer_meter_value(0.0), 0);
        assert_eq!(pioneer_meter_value(1.0), 127);
        let mut last = 0;
        for i in 0..600 {
            let v = pioneer_meter_value(db(-60.0 + i as f32 * 0.1));
            assert!(v >= last && v <= 118);
            last = v;
        }
    }

    #[test]
    fn loop_lights() {
        let e = MidiEngine::new(pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0), 0.08);
        let mut room = RoomState::default();
        let on = |room: &RoomState, k: (u8, u8)| {
            let leds = e.leds(room, &LocalParams::default());
            leds.iter().find(|(kk, _)| *kk == k).map(|x| x.1)
        };
        // LOOP IN pressed: its light waits for LOOP OUT.
        room.decks[0].loop_in = Some(10.0);
        assert_eq!(on(&room, (0x90, 0x10)), Some(true));
        assert_eq!(on(&room, (0x90, 0x11)), Some(false));
        // A 4-beat loop playing: IN, OUT, RELOOP/EXIT and pad 5 light up.
        room.decks[0].loop_out = Some(12.0);
        room.decks[0].looping = true;
        room.decks[0].loop_beats = Some(4.0);
        for k in [(0x90, 0x10), (0x90, 0x11), (0x90, 0x4D), (0x97, 0x64)] {
            assert_eq!(on(&room, k), Some(true), "{k:02X?}");
        }
        assert_eq!(on(&room, (0x97, 0x63)), Some(false));
        assert_eq!(on(&room, (0x99, 0x64)), Some(false), "deck B");
        assert_eq!(on(&room, (0x9B, 0x64)), Some(false), "deck C");
        room.decks[2] = room.decks[0];
        assert_eq!(on(&room, (0x9B, 0x64)), Some(true), "deck C");
        assert_eq!(on(&room, (0x92, 0x4D)), Some(true), "deck C");
        // Left the loop: all off.
        room.decks[0].looping = false;
        for k in [(0x90, 0x10), (0x90, 0x11), (0x90, 0x4D), (0x97, 0x64)] {
            assert_eq!(on(&room, k), Some(false), "{k:02X?}");
        }
    }

    /// HEADPHONE LEVEL on a DDJ-FLX6 turned down to zero and back up, as
    /// recorded: (MSB on CC 0x0D, LSB on CC 0x2D), channel 7.
    #[rustfmt::skip]
    const FLX6_HEADPHONE_SWEEP: [(u8, u8); 85] = [
        (0x16, 0x40), (0x13, 0x39), (0x0E, 0x0E), (0x0A, 0x67), (0x08, 0x11), (0x05, 0x5C),
        (0x04, 0x5A), (0x03, 0x68), (0x02, 0x76), (0x02, 0x25), (0x01, 0x74), (0x01, 0x43),
        (0x01, 0x12), (0x00, 0x62), (0x00, 0x31), (0x00, 0x00), (0x00, 0x31), (0x00, 0x62),
        (0x01, 0x33), (0x02, 0x35), (0x03, 0x27), (0x03, 0x78), (0x04, 0x7A), (0x06, 0x0D),
        (0x07, 0x40), (0x0A, 0x46), (0x0D, 0x1C), (0x0F, 0x72), (0x13, 0x5A), (0x16, 0x40),
        (0x19, 0x05), (0x1D, 0x2E), (0x20, 0x24), (0x23, 0x0A), (0x27, 0x54), (0x2B, 0x3C),
        (0x2F, 0x04), (0x33, 0x6E), (0x36, 0x23), (0x38, 0x27), (0x3A, 0x2C), (0x3B, 0x6F),
        (0x3D, 0x53), (0x40, 0x49), (0x42, 0x7E), (0x45, 0x53), (0x49, 0x5C), (0x4C, 0x42),
        (0x4F, 0x59), (0x53, 0x00), (0x55, 0x25), (0x58, 0x0A), (0x5C, 0x03), (0x5E, 0x38),
        (0x60, 0x0B), (0x62, 0x10), (0x62, 0x41), (0x62, 0x71), (0x60, 0x3C), (0x5D, 0x15),
        (0x59, 0x3D), (0x53, 0x00), (0x4E, 0x67), (0x49, 0x6C), (0x42, 0x2C), (0x3D, 0x22),
        (0x38, 0x48), (0x31, 0x39), (0x2C, 0x4E), (0x28, 0x56), (0x23, 0x4B), (0x1F, 0x74),
        (0x1C, 0x0B), (0x16, 0x0F), (0x12, 0x06), (0x0D, 0x6D), (0x08, 0x42), (0x06, 0x2D),
        (0x05, 0x1B), (0x03, 0x68), (0x02, 0x56), (0x02, 0x25), (0x01, 0x23), (0x00, 0x41),
        (0x00, 0x00),
    ];

    /// 14-bit knob moves on channel 7: MSB on `cc`, then LSB on `cc + 32`.
    fn knob(cc: u8, moves: &[(u8, u8)]) -> Vec<[u8; 3]> {
        moves
            .iter()
            .flat_map(|&(msb, lsb)| [[0xB6, cc, msb], [0xB6, cc + 32, lsb]])
            .collect()
    }

    /// Plays messages in as the MIDI thread does, applying this booth's
    /// levels to `local` as the session would. Returns every output.
    fn play_levels(e: &mut MidiEngine, local: &mut LocalParams, msgs: &[[u8; 3]]) -> Vec<MidiOut> {
        let room = RoomState::default();
        let mut all = Vec::new();
        for m in msgs {
            for o in e.handle(m, &room, local) {
                match o {
                    MidiOut::MasterLevel(v) => local.master_level = v,
                    MidiOut::HeadphoneLevel(v) => local.hp_level = v,
                    _ => {}
                }
                all.push(o);
            }
        }
        all
    }

    #[test]
    fn flx6_level_knobs_set_this_booths_levels() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut local = LocalParams::default();
        // The recorded HEADPHONE LEVEL sweep: down to zero, up to about
        // three quarters, and back down.
        let out = play_levels(&mut e, &mut local, &knob(0x0D, &FLX6_HEADPHONE_SWEEP));
        assert!(out.len() >= 2 * 84, "every move counts: {}", out.len());
        assert!(
            out.iter().all(|o| matches!(o, MidiOut::HeadphoneLevel(_))),
            "only this booth's headphone level, never the room: {out:?}"
        );
        let levels: Vec<f32> = out
            .iter()
            .map(|o| match o {
                MidiOut::HeadphoneLevel(v) => *v,
                _ => unreachable!(),
            })
            .collect();
        let top = levels.iter().cloned().fold(0.0, f32::max);
        let want = ((0x62 << 7) | 0x71) as f32 / 16383.0;
        assert!((top - want).abs() < 1e-6, "{top} vs {want}: 14-bit");
        assert_eq!(local.hp_level, 0.0);
        assert_eq!(local.master_level, LocalParams::default().master_level);

        // MASTER LEVEL, per Pioneer's list: CC 0x08 and 0x28.
        let out = play_levels(
            &mut e,
            &mut local,
            &knob(0x08, &[(0x40, 0x00), (0x7F, 0x7F)]),
        );
        assert!(out.iter().all(|o| matches!(o, MidiOut::MasterLevel(_))));
        assert_eq!(local.master_level, 1.0);
        let out = play_levels(&mut e, &mut local, &knob(0x08, &[(0x20, 0x00)]));
        assert_eq!(out.last(), Some(&MidiOut::MasterLevel(4096.0 / 16383.0)));

        // Moved on screen: the knob picks it up again once it gets there.
        local.master_level = 0.6;
        assert!(play_levels(&mut e, &mut local, &knob(0x08, &[(0x30, 0x00)])).is_empty());
        assert_eq!(e.waiting_for_pickup(), vec![Target::MasterLevel]);
        let out = play_levels(&mut e, &mut local, &knob(0x08, &[(0x50, 0x00)]));
        assert!(!out.is_empty());
        assert!((local.master_level - (0x50 << 7) as f32 / 16383.0).abs() < 1e-6);
        assert!(e.waiting_for_pickup().is_empty());
    }

    #[test]
    fn level_knobs_leave_the_controllers_own_sound_card_to_it() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut local = LocalParams::default();
        // The master plays through the FLX6, the headphones through a headset.
        e.card = ControllerCard::find(
            Some("DDJ-FLX6"),
            Some("Line (DDJ-FLX6)"),
            Some("Speakers (G733 Gaming Headset)"),
        );
        assert_eq!(
            e.card,
            ControllerCard {
                master: true,
                phones: false,
                phones_mix: false,
            }
        );
        // The FLX6 turns its own output down: Tandem's level stays put.
        let master = knob(0x08, &[(0x10, 0x00), (0x08, 0x00)]);
        assert!(play_levels(&mut e, &mut local, &master).is_empty());
        assert_eq!(local.master_level, LocalParams::default().master_level);
        assert!(e.waiting_for_pickup().is_empty(), "nothing to pick up");
        let out = play_levels(&mut e, &mut local, &knob(0x0D, &[(0x20, 0x00)]));
        assert!(matches!(out.last(), Some(MidiOut::HeadphoneLevel(_))));
        // The master moved to the PC's speakers: the knob sets it again.
        e.card = ControllerCard::find(
            Some("DDJ-FLX6"),
            Some("Speakers (Realtek(R) Audio)"),
            Some("Speakers (G733 Gaming Headset)"),
        );
        assert_eq!(e.card, ControllerCard::default());
        play_levels(&mut e, &mut local, &master);
        assert_eq!(local.master_level, (0x08 << 7) as f32 / 16383.0);
    }

    #[test]
    fn phones_mix_knob_leaves_a_controller_that_mixes_its_own_alone() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut local = LocalParams::default();
        // HEADPHONE MIX, per Pioneer's list: CC 0x0C and 0x2C on channel 7.
        let mix = knob(0x0C, &[(0x7F, 0x7F)]);
        // Headphones on the FLX6's jack: its knob blends them in hardware.
        e.card = ControllerCard::find(
            Some("DDJ-FLX6"),
            Some("Line (DDJ-FLX6)"),
            Some("Line (DDJ-FLX6)"),
        );
        e.card.phones_mix = true;
        assert!(play_levels(&mut e, &mut local, &mix)
            .iter()
            .all(|o| !matches!(o, MidiOut::CueMix(_))));
        // Headphones on a headset: the knob sets Tandem's mix.
        e.card = ControllerCard::find(
            Some("DDJ-FLX6"),
            Some("Line (DDJ-FLX6)"),
            Some("Speakers (G733 Gaming Headset)"),
        );
        let out = play_levels(&mut e, &mut local, &mix);
        assert!(
            out.iter().any(|o| matches!(o, MidiOut::CueMix(_))),
            "{out:?}"
        );
    }

    #[test]
    fn controllers_that_mix_their_own_headphones() {
        // Windows names the FLX6's sound card like this.
        assert_eq!(mixes_own_phones("Line (2- DDJ-FLX6)"), Some("DDJ-FLX6"));
        assert_eq!(mixes_own_phones("Speakers (DDJ-FLX4)"), Some("DDJ-FLX4"));
        assert_eq!(mixes_own_phones("DDJ-400"), Some("DDJ-400"));
        assert_eq!(mixes_own_phones("Speakers (G733 Gaming Headset)"), None);
        // Not known to: its knob still sets Tandem's mix.
        assert_eq!(mixes_own_phones("Speakers (SC LIVE 4)"), None);
    }

    #[test]
    fn controller_sound_cards_by_name() {
        // Names as Windows shows them for a DDJ-FLX6 and the user's other cards.
        assert!(is_controller_card("DDJ-FLX6", "Line (DDJ-FLX6)"));
        assert!(is_controller_card("2- DDJ-FLX6", "Line (DDJ-FLX6)"));
        assert!(is_controller_card("DDJ-FLX6", "Speakers (2- DDJ-FLX6)"));
        assert!(!is_controller_card(
            "DDJ-FLX6",
            "Speakers (G733 Gaming Headset)"
        ));
        assert!(!is_controller_card(
            "DDJ-FLX6",
            "CABLE Input (VB-Audio Virtual Cable)"
        ));
        assert!(!is_controller_card("DDJ-FLX4", "Line (DDJ-FLX6)"));
        assert!(is_controller_card("SC LIVE 4", "Speakers (SC LIVE 4)"));
        assert!(is_controller_card(
            "Mixtrack Pro FX MIDI 1",
            "Speakers (Mixtrack Pro FX)"
        ));
        // A generic interface isn't every USB sound card.
        assert!(!is_controller_card(
            "USB MIDI",
            "Speakers (USB Audio Device)"
        ));
        assert_eq!(
            ControllerCard::find(None, Some("Line (DDJ-FLX6)"), None),
            ControllerCard::default()
        );
    }

    #[test]
    fn saved_v7_to_v11_flx6_mappings_gain_the_level_knobs() {
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        assert_eq!(preset.preset_version, PRESET_VERSION);
        let level = |t: &Target| matches!(t, Target::MasterLevel | Target::HeadphoneLevel);
        let rolls = |t: &Target| matches!(t, Target::Roll { .. });
        let shift_tempo = |t: &Target| matches!(t, Target::TempoShift { .. });
        let browse = |t: &Target| matches!(t, Target::BrowsePress | Target::BrowseBack);
        let deck_select = |t: &Target| matches!(t, Target::DeckSelect { .. });
        // Saved by preset 11 (v0.11.9 to v0.11.13): the four DECK messages
        // are new (see `flx6_deck_switch_doesnt_make_the_tempo_jump`).
        let mut saved = preset.clone();
        saved.preset_version = 11;
        saved.bindings.retain(|b| !deck_select(&b.target));
        assert_eq!(saved.upgrade_from(&preset), 4);
        assert_eq!(saved.bindings.len(), preset.bindings.len());
        // Preset 10 (v0.11.7 and v0.11.8): and the two knobs. Preset 9: the
        // roll pads too. Preset 8: and SHIFT + TEMPO on all four decks.
        // Preset 7: and the browse knob's press and BACK.
        for (version, added) in [
            (10, 4 + 2),
            (9, 4 + 2 + 32),
            (8, 4 + 2 + 32 + 4),
            (7, 4 + 2 + 32 + 4 + 2),
        ] {
            let mut saved = preset.clone();
            saved.preset_version = version;
            saved.jog_ticks_per_rev = Some(6387.0);
            saved.bindings.retain(|b| {
                !level(&b.target)
                    && !deck_select(&b.target)
                    && (version > 9 || !rolls(&b.target))
                    && (version > 8 || !shift_tempo(&b.target))
                    && (version > 7 || !browse(&b.target))
            });
            let mut custom = saved.clone();
            assert_eq!(saved.upgrade_from(&preset), added, "preset {version}");
            assert_eq!(saved.preset_version, PRESET_VERSION);
            assert_eq!(saved.bindings.len(), preset.bindings.len());
            assert_eq!(
                saved.binding_for(Target::MasterLevel).map(|b| b.trigger),
                Some(Trigger::cc(6, 0x08))
            );
            assert_eq!(
                saved.binding_for(Target::HeadphoneLevel).map(|b| b.trigger),
                Some(Trigger::cc(6, 0x0D))
            );
            assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
            assert_eq!(saved.upgrade_from(&preset), 0, "only once");
            // A DJ who'd put HEADPHONE LEVEL's CC on something else keeps it.
            custom.bind(Trigger::cc(6, 0x0D), Target::CueMix);
            assert_eq!(custom.upgrade_from(&preset), added - 1, "preset {version}");
            assert_eq!(custom.binding_for(Target::HeadphoneLevel), None);
            // And the knob works.
            let mut e = MidiEngine::new(saved, 0.08);
            let mut local = LocalParams::default();
            play_levels(&mut e, &mut local, &knob(0x08, &[(0x20, 0x00)]));
            assert_eq!(local.master_level, (0x20 << 7) as f32 / 16383.0);
        }
        // Two-deck Pioneers don't get them (their knobs may not send MIDI),
        // but keep everything else the family has.
        let small = builtin_preset("DDJ-FLX4").unwrap();
        assert!(!small.bindings.iter().any(|b| level(&b.target)));
        assert!(!small.bindings.iter().any(|b| deck_select(&b.target)));
        assert_eq!(
            small.bindings.iter().filter(|b| rolls(&b.target)).count(),
            16
        );
        assert!(small.binding_for(Target::BrowsePress).is_some());
        // The FLX6 is the family's four-deck layout plus the two knobs, the
        // four DECK messages, SHIFT + LOAD, the four MASTERs and the Beat FX
        // strip's 32, with SHIFT + SYNC on a note of its own.
        let family = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        assert_eq!(
            preset.bindings.len(),
            family.bindings.len() + 2 + 4 + 4 + 4 + 32
        );
        assert!(family
            .bindings
            .iter()
            .filter(|b| !matches!(b.target, Target::SyncOff { .. }))
            .all(|b| preset.bindings.contains(b)));
    }

    #[test]
    fn beat_loop_labels() {
        let labels: Vec<String> = BEAT_LOOPS.iter().map(|b| beats_label(*b)).collect();
        assert_eq!(labels, ["¼", "½", "1", "2", "4", "8", "16", "32"]);
        let labels: Vec<String> = ROLLS.iter().map(|b| beats_label(*b)).collect();
        assert_eq!(labels, ["1/16", "1/8", "¼", "½", "1", "2", "4", "8"]);
        assert_eq!(
            Target::Roll { deck: 1, size: 0 }.label(),
            "Deck B · Roll 1/16"
        );
        assert_eq!(beats_label(0.125), "1/8");
        assert_eq!(beats_label(64.0), "64");
    }

    #[test]
    fn port_name_keys() {
        assert_eq!(mapping_key("2- DDJ-FLX4"), "DDJ-FLX4");
        assert_eq!(mapping_key("DDJ-400"), "DDJ-400");
        assert_eq!(mapping_key("Mixtrack Pro FX"), "Mixtrack_Pro_FX");
        assert!(builtin_preset("DDJ-FLX6").is_some());
        assert!(builtin_preset("Mixtrack Pro FX").is_none());
        for port in ["SC LIVE 4", "2- SC LIVE 4", "SC Live 4 MIDI"] {
            let p = builtin_preset(port).expect(port);
            assert_eq!(p.preset.as_deref(), Some("Denon SC Live 4"));
        }
        assert_eq!(mapping_key("2- SC LIVE 4"), "SC_LIVE_4");
        assert!(builtin_preset("SC LIVE 2").is_none());
    }

    fn sc_live_4() -> MidiEngine {
        MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08)
    }

    /// Plays SC Live 4 messages; the left side sends on MIDI channel 5
    /// (0x94 note on, 0xB4 CC) and the right side on channel 6.
    fn send(e: &mut MidiEngine, msg: [u8; 3]) -> Vec<MidiOut> {
        e.handle(&msg, &RoomState::default(), &LocalParams::default())
    }

    fn act(a: Action) -> Vec<MidiOut> {
        vec![MidiOut::Action(a)]
    }

    fn roll(deck: u8, beats: f64, on: bool) -> Vec<MidiOut> {
        act(Action::Roll { deck, beats, on })
    }

    /// Presses and lets go of a button (Denon lets go with velocity 0).
    fn tap(e: &mut MidiEngine, status: u8, note: u8) -> Vec<MidiOut> {
        let mut out = send(e, [status, note, 0x7F]);
        out.extend(send(e, [status, note, 0x00]));
        out
    }

    #[test]
    fn sc_live_4_roll_mode_pads_roll() {
        let mut e = sc_live_4();
        // Every deck starts on hot cues.
        assert_eq!(
            tap(&mut e, 0x94, 0x0F),
            [
                MidiOut::Action(Action::HotCue { deck: 0, slot: 0 }),
                MidiOut::Action(Action::HotCueUp { deck: 0, slot: 0 }),
            ]
        );
        // ROLL (note 0x0D) on the left: its pads roll 1/16 to 8 beats
        // while held.
        assert!(tap(&mut e, 0x94, 0x0D).is_empty());
        assert_eq!(e.pad_mode(0), PadMode::Rolls);
        for (i, beats) in ROLLS.iter().enumerate() {
            let pad = 0x0F + i as u8;
            assert_eq!(
                send(&mut e, [0x94, pad, 0x7F]),
                roll(0, *beats, true),
                "pad {}",
                i + 1
            );
            assert_eq!(send(&mut e, [0x94, pad, 0x00]), roll(0, *beats, false));
        }
        // Two pads held: the latest rolls, and letting go of it goes back
        // to the other one's size. A note off lets go too.
        assert_eq!(send(&mut e, [0x94, 0x12, 0x7F]), roll(0, 0.5, true));
        assert_eq!(send(&mut e, [0x94, 0x11, 0x7F]), roll(0, 0.25, true));
        assert_eq!(send(&mut e, [0x94, 0x11, 0x00]), roll(0, 0.5, true));
        assert_eq!(send(&mut e, [0x84, 0x12, 0x40]), roll(0, 0.5, false));
        // The right side keeps its own mode: still hot cues.
        assert_eq!(e.pad_mode(1), PadMode::HotCues);
        assert_eq!(
            send(&mut e, [0x95, 0x0F, 0x7F]),
            act(Action::HotCue { deck: 1, slot: 0 })
        );
        send(&mut e, [0x95, 0x0F, 0x00]);
        // ROLL on the right rolls deck B.
        tap(&mut e, 0x95, 0x0D);
        assert_eq!(send(&mut e, [0x95, 0x16, 0x7F]), roll(1, 8.0, true));
        assert_eq!(send(&mut e, [0x95, 0x16, 0x00]), roll(1, 8.0, false));
        // LOOP on the left: beat loops of ¼ to 32 beats.
        tap(&mut e, 0x94, 0x0C);
        assert_eq!(e.pad_mode(0), PadMode::BeatLoops);
        for (i, beats) in BEAT_LOOPS.iter().enumerate() {
            let pad = 0x0F + i as u8;
            let beats = *beats;
            assert_eq!(
                tap(&mut e, 0x94, pad),
                act(Action::BeatLoop { deck: 0, beats })
            );
        }
        // SLICER isn't mapped: the pads stay as they were.
        assert!(tap(&mut e, 0x94, 0x0E).is_empty());
        assert_eq!(e.pad_mode(0), PadMode::BeatLoops);
        // HOT CUE: hot cues again; the right side still rolls.
        tap(&mut e, 0x94, 0x0B);
        assert_eq!(
            send(&mut e, [0x94, 0x16, 0x7F]),
            act(Action::HotCue { deck: 0, slot: 7 })
        );
        assert_eq!(send(&mut e, [0x95, 0x12, 0x7F]), roll(1, 0.5, true));
    }

    /// Everything `a` does that `b` doesn't, lights included.
    fn lacks(a: &Mapping, b: &Mapping) -> Vec<String> {
        a.bindings
            .iter()
            .filter(|x| !b.bindings.contains(x))
            .map(|x| format!("{} on {}", x.target.label(), x.label()))
            .collect()
    }

    #[test]
    fn sc_live_4_deck_switches_each_side() {
        let mut e = sc_live_4();
        for side in 0..2u8 {
            let (notes, ccs) = (0x94 + side, 0xB4 + side);
            for deck in [side, side + 2, side, side + 2] {
                assert_eq!(e.side_deck(side as usize), deck);
                assert_eq!(tap(&mut e, notes, 0x0A), act(Action::Play { deck }));
                assert_eq!(
                    tap(&mut e, notes, 0x09),
                    [
                        MidiOut::Action(Action::CueDown { deck }),
                        MidiOut::Action(Action::CueUp { deck }),
                    ]
                );
                // LOAD sends the same on both decks too.
                assert_eq!(
                    tap(&mut e, 0x9F, 1 + side),
                    [MidiOut::LoadSelected(deck)],
                    "deck {deck}"
                );
                assert_eq!(
                    tap(&mut e, notes, 0x0F)[0],
                    MidiOut::Action(Action::HotCue { deck, slot: 0 })
                );
                // The jog wheel, with the deck stopped.
                assert!(send(&mut e, [ccs, 0x36, 1]).is_empty(), "gathered");
                let turned = e.flush(None);
                assert!(
                    matches!(turned[..], [Action::Nudge { deck: d, .. }] if d == deck),
                    "deck {deck}: {turned:?}"
                );
                assert_eq!(tap(&mut e, notes, 0x1F), []);
            }
            // The other side stayed where it was.
            assert_eq!(e.side_deck(1 - side as usize), 1 - side);
        }
        // The mixer's four channels are the four decks', whatever the sides
        // are on.
        for deck in 0..4u8 {
            assert!(
                send(&mut e, [0xB0 + deck, 0x0E, 0x7F]).iter().all(
                    |o| matches!(o, MidiOut::Action(Action::Volume { deck: d, .. }) if *d == deck)
                ),
                "deck {deck}"
            );
            assert_eq!(
                send(&mut e, [0x90 + deck, 0x0D, 0x7F]),
                [MidiOut::TogglePfl(deck)]
            );
        }
        // Each deck keeps its own pad mode.
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(e.pad_mode(0), PadMode::Rolls);
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(
            tap(&mut e, 0x94, 0x0F)[0],
            MidiOut::Action(Action::HotCue { deck: 2, slot: 0 })
        );
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(send(&mut e, [0x94, 0x0F, 0x7F]), roll(0, 1.0 / 16.0, true));
        // Let go on deck C, a pad pressed on deck A lets go on A.
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(send(&mut e, [0x94, 0x0F, 0x00]), roll(0, 1.0 / 16.0, false));
    }

    #[test]
    fn sc_live_4_deck_doesnt_make_the_tempo_jump() {
        let mut e = sc_live_4();
        let mut room = RoomState::default();
        let local = LocalParams::default();
        room.decks[2].tempo = 1.03;
        // Deck A's tempo fader ends up near the top.
        for v in [64, 80, 100, 120] {
            e.handle(&[0xB4, 0x1F, v], &room, &local);
        }
        e.handle(&[0x94, 0x1F, 0x7F], &room, &local);
        e.handle(&[0x94, 0x1F, 0x00], &room, &local);
        // Deck C: the first reading only says where the fader is.
        assert!(e.handle(&[0xB4, 0x1F, 118], &room, &local).is_empty());
        let out = e.handle(&[0xB4, 0x1F, 116], &room, &local);
        let [MidiOut::Action(Action::Tempo { deck: 2, tempo })] = out[..] else {
            panic!("{out:?}");
        };
        let moved = (centred(118) - centred(116)) as f64 * 0.16;
        assert!((tempo - (1.03 - moved)).abs() < 1e-6, "{tempo}");
    }

    #[test]
    fn sc_live_4_lights_follow_deck() {
        let mut e = sc_live_4();
        let mut room = RoomState::default();
        room.decks[2].playing = true;
        let light = |e: &MidiEngine, key: (u8, u8)| {
            e.lights(&room, &LocalParams::default())
                .into_iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v)
        };
        // PLAY (deck A stopped, C playing) and DECK itself.
        assert_eq!(light(&e, (0x94, 0x0A)), Some(1));
        assert_eq!(light(&e, (0x94, 0x1F)), Some(1));
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(light(&e, (0x94, 0x0A)), Some(127));
        assert_eq!(light(&e, (0x94, 0x1F)), Some(127));
        assert_eq!(light(&e, (0x95, 0x1F)), Some(1));
    }

    /// VINYL (note 0x23 on the side's channel) turns vinyl mode on and off
    /// for the deck the side is on, and for no other: each deck has its
    /// own, the room hears nothing of it, and the button's light follows.
    #[test]
    fn sc_live_4_vinyl_buttons() {
        let mut e = sc_live_4();
        let room = RoomState::default();
        let light = |e: &MidiEngine, key: (u8, u8)| {
            e.lights(&room, &LocalParams::default())
                .into_iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v)
        };
        let modes = |e: &MidiEngine| [0, 1, 2, 3].map(|d| e.vinyl(d));
        // Every deck starts in vinyl mode, as the mapping says: lit.
        assert_eq!(modes(&e), [true; 4]);
        assert_eq!(light(&e, (0x94, 0x23)), Some(127));
        assert_eq!(light(&e, (0x95, 0x23)), Some(127));
        // The left VINYL: deck A off, and only deck A. Dim.
        assert!(tap(&mut e, 0x94, 0x23).is_empty());
        assert_eq!(modes(&e), [false, true, true, true]);
        assert_eq!(light(&e, (0x94, 0x23)), Some(1));
        assert_eq!(light(&e, (0x95, 0x23)), Some(127));
        // The left side on deck C: the light shows C's, and VINYL works C.
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(light(&e, (0x94, 0x23)), Some(127));
        assert!(tap(&mut e, 0x94, 0x23).is_empty());
        assert_eq!(modes(&e), [false, true, false, true]);
        assert_eq!(light(&e, (0x94, 0x23)), Some(1));
        // The right VINYL: deck B, then on deck D, deck D.
        tap(&mut e, 0x95, 0x23);
        assert_eq!(modes(&e), [false, false, false, true]);
        tap(&mut e, 0x95, 0x1F);
        tap(&mut e, 0x95, 0x23);
        assert_eq!(modes(&e), [false; 4]);
        // Pressed again: on again.
        tap(&mut e, 0x95, 0x23);
        assert_eq!(modes(&e), [false, false, false, true]);
        assert_eq!(light(&e, (0x95, 0x23)), Some(127));
        // The left side back on deck A: A's light, still dim.
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(light(&e, (0x94, 0x23)), Some(1));
    }

    /// With a deck's vinyl mode off, a hand on top of its jog wheel doesn't
    /// take hold of the record: turning it bends a playing deck and
    /// searches a paused one. The deck beside it still scratches.
    #[test]
    fn vinyl_mode_off_only_nudges_that_deck() {
        for playing in [true, false] {
            let mut e = sc_live_4();
            tap(&mut e, 0x94, 0x23);
            assert!(!e.vinyl(0) && e.vinyl(1));
            let mut room = jog_room(playing);
            // Deck A: a hand on top, the wheel turned, the hand lifted.
            let mut msgs = vec![(0, [0x94, 0x21, 0x7F])];
            msgs.extend(ccs(1_000, 4_000, 4, 0x36, &[1; 100]));
            msgs.push((410_000, [0x94, 0x21, 0x00]));
            let acts = jogged(&mut e, &mut room, &msgs, 10_000);
            assert!(
                !acts
                    .iter()
                    .any(|(_, a)| matches!(a, Action::JogTouch { .. })),
                "playing {playing}: {acts:?}"
            );
            assert!(!room.decks[0].scratching);
            assert_eq!(bend_peak(&acts) > 0.0, playing, "playing {playing}");
            assert_eq!(moved(&acts) > 0.0, !playing, "playing {playing}");
            // Deck B, in vinyl mode: the same hand holds the record.
            let mut msgs = vec![(500_000, [0x95, 0x21, 0x7F])];
            msgs.extend(ccs(501_000, 4_000, 5, 0x36, &[1; 100]));
            msgs.push((910_000, [0x95, 0x21, 0x00]));
            let acts = jogged(&mut e, &mut room, &msgs, 10_000);
            assert!(
                acts.iter().any(|(_, a)| matches!(
                    a,
                    Action::JogTouch {
                        deck: 1,
                        down: true,
                        ..
                    }
                )),
                "playing {playing}: {acts:?}"
            );
            assert!(moved(&acts) > 0.0, "playing {playing}");
        }
    }

    /// The Vinyl mode setting puts every deck in it, and is where every
    /// deck starts when Tandem starts or a controller connects.
    #[test]
    fn the_vinyl_mode_setting_is_every_decks_and_where_they_start() {
        let mut m = builtin_preset("SC LIVE 4").unwrap();
        m.vinyl = false;
        let modes = |e: &MidiEngine| [0, 1, 2, 3].map(|d| e.vinyl(d));
        let mut e = MidiEngine::new(m.clone(), 0.08);
        assert_eq!(modes(&e), [false; 4]);
        e.set_vinyl(2, true);
        assert_eq!(modes(&e), [false, false, true, false]);
        e.set_vinyl_all(true);
        assert!(e.mapping.vinyl);
        assert_eq!(modes(&e), [true; 4]);
        e.set_vinyl(1, false);
        e.load(m);
        assert_eq!(modes(&e), [false; 4]);
    }

    /// Saved SC Live 4 and Inpulse 200 MK2 mappings pick up VINYL by
    /// themselves (preset 16), but not on a button the DJ has on something
    /// else. (The SC Live 4's 4 + 4: preset 16 also brings its crossfader
    /// assigns.)
    #[test]
    fn saved_mappings_gain_vinyl() {
        for (port, n) in [("SC LIVE 4", 4 + 4), ("DJControl Inpulse 200 Mk2", 2)] {
            let preset = builtin_preset(port).unwrap();
            let mut saved = preset_15(port);
            saved.jog_ticks_per_rev = Some(1012.0);
            assert_eq!(saved.upgrade_from(&preset), n, "{port}");
            assert_eq!(lacks(&preset, &saved), [] as [String; 0], "{port}");
            assert_eq!(lacks(&saved, &preset), [] as [String; 0], "{port}");
            assert_eq!(saved.preset_version, PRESET_VERSION);
            assert_eq!(saved.jog_ticks_per_rev, Some(1012.0));
            assert_eq!(saved.upgrade_from(&preset), 0, "only once");
        }
        // The Pioneers have nothing new at 16.
        for port in ["DDJ-FLX6", "DDJ-FLX4"] {
            let preset = builtin_preset(port).unwrap();
            let mut saved = preset.clone();
            saved.preset_version = 15;
            assert_eq!(saved.upgrade_from(&preset), 0, "{port}");
            assert_eq!(saved, preset);
        }
        // The left VINYL learned as RELOOP (on both of the side's decks, as
        // Learn makes it): kept, and the right side's VINYL added (and the 4
        // crossfader assigns).
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let mut custom = sc_live_4_preset_15();
        for deck in [0, 2] {
            custom
                .bind(Trigger::note(4, 0x23), Target::Reloop { deck })
                .layered = true;
        }
        assert_eq!(custom.upgrade_from(&preset), 2 + 4);
        let mut e = MidiEngine::new(custom, 0.08);
        assert_eq!(tap(&mut e, 0x94, 0x23), act(Action::Reloop { deck: 0 }));
        assert!(e.vinyl(0));
        tap(&mut e, 0x95, 0x23);
        assert!(!e.vinyl(1));
    }

    #[test]
    fn jog_screens_show_the_sides_decks() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let displays = &preset.deck_displays;
        let mut pace = DeckDisplayPace::default();
        let frame = |ch: u8| [0x35, 0x36, 0x37].map(|cc| [0xB0 | ch, cc, 0x7F]);
        let shown = |ch: u8, n: u8| {
            let mut v = frame(ch).to_vec();
            v.push([0x90 | ch, 0x38, n]);
            v
        };
        // What the check sent the unit, which showed it.
        assert_eq!(
            shown(4, 3),
            crate::deck_check::jog_screen_deck(4, 3)
                .iter()
                .map(|m| [m[0], m[1], m[2]])
                .collect::<Vec<_>>()
        );
        // Connecting: both screens, and their numbers again.
        let both = [shown(4, 1), shown(5, 2)].concat();
        assert_eq!(pace.due(10.0, displays, [0, 1]), both);
        assert_eq!(pace.due(10.1, displays, [0, 1]), [] as [[u8; 3]; 0]);
        assert_eq!(
            pace.due(10.16, displays, [0, 1]),
            [[0x94, 0x38, 1], [0x95, 0x38, 2]]
        );
        assert_eq!(pace.due(10.5, displays, [0, 1]), [] as [[u8; 3]; 0]);
        // DECK on the left: that screen at once, and its number again.
        assert_eq!(pace.due(10.6, displays, [2, 1]), shown(4, 3));
        assert_eq!(pace.due(10.76, displays, [2, 1]), [[0x94, 0x38, 3]]);
        // Every second, everything, once.
        assert_eq!(pace.due(11.0, displays, [2, 1]), shown(5, 2));
        assert_eq!(pace.due(11.2, displays, [2, 1]), [] as [[u8; 3]; 0]);
        assert_eq!(pace.due(11.6, displays, [2, 1]), shown(4, 3));
        // The check wrote to them: all again.
        pace.forget();
        assert_eq!(
            pace.due(11.7, displays, [2, 1]),
            [shown(4, 3), shown(5, 2)].concat()
        );
        // Letting go turns them off, once.
        let dark = pace.dark(displays);
        assert_eq!(dark.len(), 8);
        assert!(dark.iter().all(|m| m[2] == 0));
        assert!(pace.dark(displays).is_empty());
    }

    /// As saved on the unit the DECK button check was first run on: mixer
    /// channels 3 and 4 mapped, and the left DECK button learned as deck D's
    /// Play (it would have kept DECK off).
    #[test]
    fn saved_sc_live_4_mappings_gain_decks_c_and_d() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let mut saved = sc_live_4_preset_13();
        assert_eq!(saved.bindings.len(), 122);
        // Untouched: the preset as it is now.
        let mut plain = saved.clone();
        assert!(plain.upgrade_from(&preset) > 0);
        assert_eq!(lacks(&preset, &plain), [] as [String; 0]);
        assert_eq!(lacks(&plain, &preset), [] as [String; 0]);
        assert_eq!(plain.deck_displays, preset.deck_displays);
        assert_eq!(plain.upgrade_from(&preset), 0, "only once");
        // As that DJ had it, calibrated.
        for b in &sc_live_4_preset_15().bindings {
            if b.target.part() == Part::Channel && b.target.deck().is_some_and(|d| d >= 2) {
                saved.bindings.push(Binding {
                    light: None,
                    ..b.clone()
                });
            }
        }
        saved.bind(Trigger::note(4, 0x1F), Target::Play { deck: 3 });
        saved.jog_ticks_per_rev = Some(1012.0);
        assert_eq!(saved.bindings.len(), 137);
        assert!(saved.upgrade_from(&preset) > 0);
        assert_eq!(lacks(&preset, &saved), [] as [String; 0]);
        assert_eq!(lacks(&saved, &preset), [] as [String; 0]);
        assert_eq!(saved.jog_ticks_per_rev, Some(1012.0));
        let mut e = MidiEngine::new(saved, 0.08);
        assert_eq!(tap(&mut e, 0x94, 0x1F), [], "DECK plays nothing");
        assert_eq!(tap(&mut e, 0x94, 0x0A), act(Action::Play { deck: 2 }));
    }

    /// The SC Live 4's Sweep FX buttons choose what every channel's SWEEP FX
    /// knob works, for the whole mixer: a press chooses one, a press on the
    /// one chosen turns sweep FX off. The chosen one is lit, the others dim.
    /// They're the mixer's: DECK doesn't change them.
    #[test]
    fn sc_live_4_sweep_fx_buttons_choose_what_the_knobs_do() {
        let mut e = sc_live_4();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        assert_eq!(room.sweep_fx, Some(SweepFx::Filter), "as Engine OS starts");
        let mut t = 1_000_000;
        let mut press = |e: &mut MidiEngine, room: &RoomState, note: u8| {
            t += 100_000;
            let mut out = e.handle_at(&[0x9F, note, 0x7F], t, room, &local);
            // Let go with a note on of velocity 0: nothing more.
            let up = e.handle_at(&[0x9F, note, 0x00], t + 50_000, room, &local);
            assert_eq!(up, []);
            out.extend(up);
            out
        };
        let sweep = |kind: Option<SweepFx>| act(Action::SweepFx { kind });
        let lights = |e: &MidiEngine, room: &RoomState| -> Vec<Option<u8>> {
            let all = e.lights(room, &local);
            (0x15..=0x18)
                .map(|n| all.iter().find(|l| l.0 == (0x9F, n)).map(|l| l.1))
                .collect()
        };
        assert_eq!(lights(&e, &room), [Some(127), Some(1), Some(1), Some(1)]);
        for (note, kind) in [
            (0x16, SweepFx::Echo),
            (0x17, SweepFx::Noise),
            (0x18, SweepFx::WashOut),
            (0x15, SweepFx::Filter),
        ] {
            assert_eq!(press(&mut e, &room, note), sweep(Some(kind)), "{kind:?}");
            room.sweep_fx = Some(kind);
            let lit: Vec<Option<u8>> = (0x15..=0x18)
                .map(|n| Some(if n == note { 127 } else { 1 }))
                .collect();
            assert_eq!(lights(&e, &room), lit, "{kind:?}");
        }
        // The one chosen again: off, every light dim.
        assert_eq!(press(&mut e, &room, 0x15), sweep(None));
        room.sweep_fx = None;
        assert_eq!(lights(&e, &room), [Some(1); 4]);
        assert_eq!(press(&mut e, &room, 0x16), sweep(Some(SweepFx::Echo)));
        room.sweep_fx = Some(SweepFx::Echo);
        // Either side on deck C or D, or SHIFT held: the same buttons.
        for side in [0x94, 0x95] {
            let deck_button = e.handle_at(&[side, 0x1F, 0x7F], 9_000_000, &room, &local);
            assert_eq!(deck_button, []);
            e.handle_at(&[side, 0x1F, 0x00], 9_000_000, &room, &local);
        }
        assert_eq!(e.side_decks(), [2, 3]);
        assert_eq!(press(&mut e, &room, 0x18), sweep(Some(SweepFx::WashOut)));
        e.handle_at(&[0x94, 0x1C, 0x7F], 9_000_000, &room, &local);
        assert_eq!(press(&mut e, &room, 0x16), sweep(None));
        e.handle_at(&[0x94, 0x1C, 0x00], 9_000_000, &room, &local);
        // The knobs are the channels' filter knobs, as they were: CC 0x0B on
        // mixer channels 1 to 4.
        for mx in 0..4u8 {
            assert_eq!(
                e.handle_at(&[0xB0 | mx, 0x0B, 0x00], 9_000_000, &room, &local),
                act(Action::Filter { deck: mx, v: 0.0 })
            );
        }
    }

    #[test]
    fn sweep_fx_buttons_can_be_learned() {
        let all = Target::all();
        for kind in SweepFx::ALL {
            let t = Target::SweepFx { kind };
            assert_eq!(all.iter().filter(|&&x| x == t).count(), 1, "{t:?}");
            assert_eq!(
                (t.kind(), t.deck(), t.unit()),
                (TargetKind::Button, None, None)
            );
            assert_eq!(t.group(), (Part::Mixer, None));
            assert!(t.label().contains(kind.label()), "{}", t.label());
        }
        // In the mixer's group, before the crossfader.
        let first = all
            .iter()
            .position(|&t| {
                t == Target::SweepFx {
                    kind: SweepFx::Filter,
                }
            })
            .unwrap();
        assert_eq!(all[first + 4], Target::Crossfader);
        let mut e = engine();
        let (room, local) = (RoomState::default(), LocalParams::default());
        e.learn = Some(Target::SweepFx {
            kind: SweepFx::Noise,
        });
        let out = e.handle(&[0x90, 0x30, 0x7F], &room, &local);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == Trigger::note(0, 0x30)),
            "{out:?}"
        );
        e.handle(&[0x80, 0x30, 0x00], &room, &local);
        assert_eq!(
            e.handle(&[0x90, 0x30, 0x7F], &room, &local),
            act(Action::SweepFx {
                kind: Some(SweepFx::Noise)
            })
        );
        // Learned lights are plain: lit while chosen.
        let mut noisy = room;
        noisy.sweep_fx = Some(SweepFx::Noise);
        assert_eq!(e.lights(&noisy, &local), [((0x90, 0x30), 0x7F)]);
        assert_eq!(e.lights(&room, &local), [((0x90, 0x30), 0)]);
    }

    /// A DJ's saved SC Live 4 mapping (preset 14) picks up the Sweep FX
    /// buttons by itself, and keeps what the DJ has on any of them.
    #[test]
    fn saved_sc_live_4_mappings_gain_the_sweep_fx_buttons() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        assert_eq!(preset.preset_version, 16);
        let mut plain = sc_live_4_preset_14();
        // The 4 buttons; preset 15 also brought 8 for KEY LOCK (and SHIFT +
        // it) and 8 for SHIFT + PITCH BEND (the tempo range), and preset 16
        // the 4 crossfader assigns and 4 for VINYL.
        assert_eq!(plain.upgrade_from(&preset), 4 + 16 + 4 + 4);
        assert_eq!(lacks(&preset, &plain), [] as [String; 0]);
        assert_eq!(lacks(&plain, &preset), [] as [String; 0]);
        assert_eq!(plain.preset_version, PRESET_VERSION);
        assert_eq!(plain.upgrade_from(&preset), 0, "only once");
        // A DJ who put BACK on ECHO's button, added a control of their
        // own, and calibrated the jog wheels.
        let mut saved = sc_live_4_preset_14();
        saved.bind(Trigger::note(15, 0x16), Target::BrowseBack);
        saved.bind(Trigger::note(4, 0x40), Target::LoopHalve { deck: 0 });
        saved.jog_ticks_per_rev = Some(1012.0);
        let mine = saved.clone();
        assert_eq!(saved.upgrade_from(&preset), 3 + 16 + 4 + 4);
        assert_eq!(saved.jog_ticks_per_rev, Some(1012.0));
        assert_eq!(
            lacks(&mine, &saved),
            [] as [String; 0],
            "nothing taken away"
        );
        let mut e = MidiEngine::new(saved, 0.08);
        assert_eq!(tap(&mut e, 0x9F, 0x16), [MidiOut::BrowseBack]);
        assert_eq!(tap(&mut e, 0x94, 0x40), act(Action::LoopHalve { deck: 0 }));
        for (note, kind) in [
            (0x15, None),
            (0x17, Some(SweepFx::Noise)),
            (0x18, Some(SweepFx::WashOut)),
        ] {
            assert_eq!(tap(&mut e, 0x9F, note), act(Action::SweepFx { kind }));
        }
        // The other presets have nothing new at 15: an upgrade gives back
        // only what the DJ took away (as every bump does).
        for port in ["DDJ-FLX6", "DDJ-FLX4", "DJControl Inpulse 200 Mk2"] {
            let preset = builtin_preset(port).unwrap();
            let mut saved = preset.clone();
            saved.preset_version = 14;
            assert_eq!(saved.upgrade_from(&preset), 0, "{port}");
            assert_eq!(saved, preset);
        }
    }

    /// Story 6, AC1 and AC4: the arrows below each mixer channel say where
    /// the channel is on note 0x0F of its MIDI channel (Mixxx's reading: 0
    /// left, 1 THRU, 2 right), and are sent the room's position back the
    /// same way, whoever changed it (these arrows, the mouse, another DJ).
    #[test]
    fn sc_live_4_crossfader_assign_arrows() {
        let mut e = sc_live_4();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        let assign = |deck: u8, side: XfSide| act(Action::XfAssign { deck, side });
        for deck in 0..4u8 {
            for (v, side) in [
                (0x00, XfSide::A),
                (0x01, XfSide::Thru),
                (0x02, XfSide::B),
                (0x01, XfSide::Thru),
                (0x00, XfSide::A),
            ] {
                assert_eq!(
                    e.handle(&[0x90 | deck, 0x0F, v], &room, &local),
                    assign(deck, side),
                    "channel {} sent {v}",
                    deck + 1
                );
            }
        }
        // A note off is a 0 too: the left.
        assert_eq!(
            e.handle(&[0x82, 0x0F, 0x40], &room, &local),
            assign(2, XfSide::A)
        );
        // SHIFT held, or both sides on decks C and D: still the channel's
        // own (a mixer channel doesn't take turns).
        e.handle(&[0x94, 0x1C, 0x7F], &room, &local);
        assert_eq!(
            e.handle(&[0x91, 0x0F, 0x01], &room, &local),
            assign(1, XfSide::Thru)
        );
        e.handle(&[0x94, 0x1C, 0x00], &room, &local);
        for side in [0x94, 0x95] {
            tap(&mut e, side, 0x1F);
        }
        assert_eq!(e.side_decks(), [2, 3]);
        assert_eq!(
            e.handle(&[0x90, 0x0F, 0x02], &room, &local),
            assign(0, XfSide::B)
        );
        // The pads' note 0x0F, on the sides' channels, is still the pads'.
        assert!(matches!(
            &tap(&mut e, 0x94, 0x0F)[..],
            [MidiOut::Action(Action::HotCue { deck: 2, slot: 0 }), ..]
        ));
        // The lights: the room's position, on the same note.
        let lights = |e: &MidiEngine, room: &RoomState| -> Vec<Option<u8>> {
            let all = e.lights(room, &local);
            (0..4u8)
                .map(|mx| all.iter().find(|l| l.0 == (0x90 | mx, 0x0F)).map(|l| l.1))
                .collect()
        };
        assert_eq!(
            lights(&e, &room),
            [Some(0), Some(2), Some(0), Some(2)],
            "A and C start on the left, B and D on the right"
        );
        for (deck, side, now) in [
            (0, XfSide::Thru, [1, 2, 0, 2]),
            (1, XfSide::A, [1, 0, 0, 2]),
            (3, XfSide::Thru, [1, 0, 0, 1]),
            (2, XfSide::B, [1, 0, 2, 1]),
        ] {
            room.xf_assign[deck] = side;
            assert_eq!(lights(&e, &room), now.map(Some), "deck {deck} {side:?}");
        }
    }

    #[test]
    fn crossfader_assign_switch_values() {
        let read: Vec<XfSide> = [0, 1, 2, 3, 42, 43, 64, 85, 86, 127]
            .into_iter()
            .map(xf_side)
            .collect();
        use XfSide::*;
        assert_eq!(read, [A, Thru, B, A, A, Thru, Thru, Thru, B, B]);
        for side in XfSide::ALL {
            assert_eq!(xf_side(xf_value(side)), side);
        }
        // A switch sent as a CC: 0, 64 and 127.
        let mut m = Mapping::empty("test");
        m.bind(Trigger::cc(0, 0x40), Target::XfAssign { deck: 3 });
        let mut e = MidiEngine::new(m, 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        for (v, side) in [(0, A), (64, Thru), (127, B)] {
            assert_eq!(
                e.handle(&[0xB0, 0x40, v], &room, &local),
                act(Action::XfAssign { deck: 3, side })
            );
        }
        // Its light is the note's only: a CC has none.
        assert_eq!(e.lights(&room, &local), []);
    }

    /// Another controller's assign buttons, one for each side: learned in
    /// the channel's group, each puts the channel on its side, and again
    /// through. Lit while the channel is on its side.
    #[test]
    fn crossfader_assign_buttons_can_be_learned() {
        let all = Target::all();
        for d in 0..DECKS as u8 {
            let i = all
                .iter()
                .position(|&t| t == Target::Pfl { deck: d })
                .unwrap();
            let left = Target::XfAssignSide {
                deck: d,
                side: XfSide::A,
            };
            let right = Target::XfAssignSide {
                deck: d,
                side: XfSide::B,
            };
            assert_eq!(
                all[i + 1..i + 4],
                [Target::XfAssign { deck: d }, left, right]
            );
            for t in [Target::XfAssign { deck: d }, left, right] {
                assert_eq!(all.iter().filter(|&&x| x == t).count(), 1, "{t:?}");
                assert_eq!(t.kind(), TargetKind::Button);
                assert_eq!(t.group(), (Part::Channel, Some(d)));
                assert!(!t.takes_turns());
                assert!(t.label().contains(deck_letter(d as usize)), "{}", t.label());
            }
        }
        let mut e = engine();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        for (note, side) in [(0x30, XfSide::A), (0x31, XfSide::B)] {
            e.learn = Some(Target::XfAssignSide { deck: 1, side });
            let out = e.handle(&[0x90, note, 0x7F], &room, &local);
            assert!(
                matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == Trigger::note(0, note)),
                "{out:?}"
            );
            e.handle(&[0x80, note, 0x00], &room, &local);
        }
        let press = |e: &mut MidiEngine, room: &RoomState, note: u8| {
            let out = e.handle(&[0x90, note, 0x7F], room, &local);
            assert_eq!(e.handle(&[0x80, note, 0x00], room, &local), []);
            out
        };
        let lights = |e: &MidiEngine, room: &RoomState| {
            let mut all = e.lights(room, &LocalParams::default());
            all.sort();
            all.into_iter().map(|l| l.1).collect::<Vec<u8>>()
        };
        let assign = |side: XfSide| act(Action::XfAssign { deck: 1, side });
        // Deck B starts on the right.
        assert_eq!(lights(&e, &room), [0, 0x7F]);
        for (note, side, lit) in [
            (0x30, XfSide::A, [0x7F, 0]),
            (0x30, XfSide::Thru, [0, 0]),
            (0x31, XfSide::B, [0, 0x7F]),
            (0x31, XfSide::Thru, [0, 0]),
            (0x30, XfSide::A, [0x7F, 0]),
            (0x31, XfSide::B, [0, 0x7F]),
        ] {
            assert_eq!(press(&mut e, &room, note), assign(side), "{note:#x}");
            room.xf_assign[1] = side;
            assert_eq!(lights(&e, &room), lit, "{side:?}");
        }
        // The switch can be learned from a note too.
        e.learn = Some(Target::XfAssign { deck: 0 });
        let out = e.handle(&[0x90, 0x40, 0x02], &room, &local);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == Trigger::note(0, 0x40)),
            "{out:?}"
        );
        assert_eq!(
            e.handle(&[0x90, 0x40, 0x01], &room, &local),
            act(Action::XfAssign {
                deck: 0,
                side: XfSide::Thru
            })
        );
    }

    /// A DJ's saved SC Live 4 mapping (preset 15) picks up the crossfader
    /// assign by itself, and keeps what the DJ has on any of its notes.
    #[test]
    fn saved_sc_live_4_mappings_gain_the_crossfader_assign() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        assert_eq!(preset.preset_version, 16);
        let mut plain = sc_live_4_preset_15();
        // The 4 assigns, and preset 16's 4 VINYL bindings.
        assert_eq!(plain.upgrade_from(&preset), 4 + 4);
        assert_eq!(lacks(&preset, &plain), [] as [String; 0]);
        assert_eq!(lacks(&plain, &preset), [] as [String; 0]);
        assert_eq!(plain.preset_version, PRESET_VERSION);
        assert_eq!(plain.upgrade_from(&preset), 0, "only once");
        // A DJ who put BACK on channel 2's note 0x0F.
        let mut saved = sc_live_4_preset_15();
        saved.bind(Trigger::note(1, 0x0F), Target::BrowseBack);
        let mine = saved.clone();
        assert_eq!(saved.upgrade_from(&preset), 3 + 4);
        assert_eq!(
            lacks(&mine, &saved),
            [] as [String; 0],
            "nothing taken away"
        );
        let mut e = MidiEngine::new(saved, 0.08);
        assert_eq!(tap(&mut e, 0x91, 0x0F), [MidiOut::BrowseBack]);
        assert_eq!(
            send(&mut e, [0x93, 0x0F, 0x01]),
            act(Action::XfAssign {
                deck: 3,
                side: XfSide::Thru
            })
        );
        // The other presets have nothing new at 16.
        for port in [
            "DDJ-FLX6",
            "DDJ-FLX4",
            "DDJ-400",
            "DJControl Inpulse 200 Mk2",
        ] {
            let preset = builtin_preset(port).unwrap();
            let mut saved = preset.clone();
            saved.preset_version = 15;
            assert_eq!(saved.upgrade_from(&preset), 0, "{port}");
            assert_eq!(saved, preset);
        }
    }

    #[test]
    fn sc_live_4_upgrades_keep_what_the_dj_changed() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        // A control moved, one changed, one added, and the right DECK button
        // used for something that isn't on deck C or D.
        let mut saved = sc_live_4_preset_13();
        let at = |t: Trigger| move |b: &Binding| b.trigger == t;
        saved.bindings.retain(|b| !at(Trigger::note(4, 0x1D))(b));
        saved.bind(Trigger::note(4, 0x1D), Target::LoopHalve { deck: 0 });
        saved.bind(Trigger::note(4, 0x06), Target::Reloop { deck: 0 });
        saved.bind(Trigger::note(5, 0x1F), Target::BrowseBack);
        saved
            .bindings
            .iter_mut()
            .find(|b| b.target == Target::Jog { deck: 0 })
            .unwrap()
            .invert = true;
        assert!(saved.upgrade_from(&preset) > 0);
        let mut e = MidiEngine::new(saved.clone(), 0.08);
        for deck in [0, 2] {
            assert_eq!(
                tap(&mut e, 0x94, 0x1D),
                act(Action::LoopHalve { deck }),
                "deck {deck}"
            );
            assert_eq!(tap(&mut e, 0x94, 0x06), act(Action::Reloop { deck }));
            tap(&mut e, 0x94, 0x1F);
        }
        let jogs: Vec<bool> = saved
            .bindings
            .iter()
            .filter(|b| b.trigger == Trigger::cc(4, 0x36))
            .map(|b| b.invert)
            .collect();
        assert_eq!(jogs, [true, true]);
        // The right side stays on deck B, as before.
        let right: Vec<Target> = saved
            .bindings
            .iter()
            .filter(|b| b.trigger == Trigger::note(5, 0x1F))
            .map(|b| b.target)
            .collect();
        assert_eq!(right, [Target::BrowseBack]);
        tap(&mut e, 0x95, 0x1F);
        assert_eq!(tap(&mut e, 0x95, 0x0A), act(Action::Play { deck: 1 }));
        // A mapping the step-by-step setup had already given four decks
        // gains nothing twice.
        let mut made = preset.clone();
        made.preset_version = 13;
        made.deck_displays.clear();
        assert_eq!(made.upgrade_from(&preset), 2, "the two screens");
        assert_eq!(made.bindings, preset.bindings);
    }

    /// SHIFT + LOAD ejects from the deck that LOAD loads, and loads nothing.
    /// On the Pioneers it's a message of its own, and not the same on each.
    #[test]
    fn pioneer_shift_load_ejects() {
        let (room, local) = (RoomState::default(), LocalParams::default());
        // FLX6: note, deck.
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        for (note, deck) in [(0x58, 0), (0x59, 1), (0x60, 2), (0x61, 3)] {
            assert_eq!(
                e.handle(&[0x96, note, 0x7F], &room, &local),
                act(Action::Eject { deck })
            );
            assert_eq!(e.handle(&[0x96, note, 0x00], &room, &local), []);
            assert_eq!(
                tap(&mut e, 0x96, 0x46 + deck),
                [MidiOut::LoadSelected(deck)]
            );
        }
        // Not 0x5A and 0x5B, nor the FLX4's (SHIFT + VIEW and VIEW here).
        for note in [0x5A, 0x5B, 0x68, 0x7A] {
            assert_eq!(tap(&mut e, 0x96, note), [], "{note:#x}");
        }
        // The decks' own 0x58 is still SYNC.
        assert_eq!(
            tap(&mut e, 0x92, 0x58),
            act(Action::Sync { deck: 2, on: true })
        );
        // FLX4 and DDJ-400.
        for port in ["DDJ-FLX4", "DDJ-400"] {
            let mut e = MidiEngine::new(builtin_preset(port).unwrap(), 0.08);
            for (note, deck) in [(0x68, 0), (0x7A, 1)] {
                assert_eq!(tap(&mut e, 0x96, note), act(Action::Eject { deck }));
                assert_eq!(
                    tap(&mut e, 0x96, 0x46 + deck),
                    [MidiOut::LoadSelected(deck)]
                );
            }
            for note in [0x58, 0x59, 0x60, 0x61] {
                assert_eq!(tap(&mut e, 0x96, note), [], "{port} {note:#x}");
            }
        }
    }

    /// The SC Live 4's SHIFT changes nothing it sends: SHIFT + LOAD is a
    /// binding of its own, on whichever deck the side is on.
    #[test]
    fn sc_live_4_shift_load_ejects() {
        let mut e = sc_live_4();
        for (side, shift) in [(0u8, 0x95), (1, 0x94), (0, 0x94), (1, 0x95)] {
            let load = 0x01 + side;
            for deck in [side, side + 2] {
                assert_eq!(tap(&mut e, 0x9F, load), [MidiOut::LoadSelected(deck)]);
                send(&mut e, [shift, 0x1C, 0x7F]);
                assert_eq!(
                    send(&mut e, [0x9F, load, 0x7F]),
                    act(Action::Eject { deck }),
                    "and no load"
                );
                // SHIFT let go first: LOAD let go does nothing more.
                send(&mut e, [shift, 0x1C, 0x00]);
                assert_eq!(send(&mut e, [0x9F, load, 0x00]), []);
                assert_eq!(tap(&mut e, 0x9F, load), [MidiOut::LoadSelected(deck)]);
                tap(&mut e, 0x94 + side, 0x1F);
            }
        }
        // LOAD held, then SHIFT: nothing until it's pressed again.
        send(&mut e, [0x9F, 0x01, 0x7F]);
        assert_eq!(send(&mut e, [0x94, 0x1C, 0x7F]), []);
        assert_eq!(send(&mut e, [0x9F, 0x01, 0x00]), []);
    }

    /// KEY LOCK on the SC Live 4, as in Engine OS: a tap is key lock, held
    /// half a second it's key sync (while it's still held), and SHIFT + it
    /// releases key sync, on whichever deck the side is on.
    #[test]
    fn sc_live_4_key_lock_taps_holds_and_shift_releases() {
        /// The side's SHIFT (0x1C) or KEY LOCK (0x22) pressed or let go at
        /// time `t`.
        fn at(e: &mut MidiEngine, status: u8, note: u8, down: bool, t: i64) -> Vec<MidiOut> {
            let v = if down { 0x7F } else { 0x00 };
            let (room, local) = (RoomState::default(), LocalParams::default());
            e.handle_at(&[status, note, v], t, &room, &local)
        }
        let mut e = sc_live_4();
        let mut t = 1_000_000;
        for (side, deck) in [(0u8, 0u8), (1, 1), (0, 2), (1, 3)] {
            let status = 0x94 + side;
            if deck >= 2 {
                tap(&mut e, status, 0x1F);
            }
            // A tap: key lock off (every deck starts with it on).
            assert_eq!(at(&mut e, status, 0x22, true, t), []);
            assert_eq!(
                at(&mut e, status, 0x22, false, t + 300_000),
                act(Action::KeyLock { deck, on: false })
            );
            assert_eq!(e.let_go_still(t + 900_000), []);
            // Held: key sync once half a second has gone, and letting go
            // does nothing more.
            t += 1_000_000;
            assert_eq!(at(&mut e, status, 0x22, true, t), []);
            assert_eq!(e.let_go_still(t + 499_000), []);
            assert_eq!(
                e.let_go_still(t + 500_000),
                [Action::KeySync { deck, on: true }]
            );
            assert_eq!(e.let_go_still(t + 600_000), []);
            assert_eq!(at(&mut e, status, 0x22, false, t + 900_000), []);
            // Let go before a look at the clock saw it: still a hold.
            t += 2_000_000;
            assert_eq!(at(&mut e, status, 0x22, true, t), []);
            assert_eq!(
                at(&mut e, status, 0x22, false, t + 520_000),
                act(Action::KeySync { deck, on: true })
            );
            assert_eq!(e.let_go_still(t + 600_000), []);
            // SHIFT + it: released at once, and holding it does nothing more.
            t += 1_000_000;
            at(&mut e, status, 0x1C, true, t);
            assert_eq!(
                at(&mut e, status, 0x22, true, t),
                act(Action::KeySync { deck, on: false })
            );
            assert_eq!(e.let_go_still(t + 1_000_000), []);
            assert_eq!(at(&mut e, status, 0x22, false, t + 1_000_000), []);
            at(&mut e, status, 0x1C, false, t + 1_000_000);
            t += 2_000_000;
        }
        // Pressed without SHIFT and held while SHIFT goes down: still a hold.
        at(&mut e, 0x95, 0x22, true, t);
        at(&mut e, 0x95, 0x1C, true, t + 100_000);
        assert_eq!(
            e.let_go_still(t + 500_000),
            [Action::KeySync { deck: 3, on: true }]
        );
    }

    /// Lit while key synced, dim with key lock on, dark with it off; for the
    /// deck the side is on.
    #[test]
    fn sc_live_4_key_lock_light() {
        let mut e = sc_live_4();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        let light = |e: &MidiEngine, room: &RoomState, status: u8| {
            let lights = e.lights(room, &local);
            lights
                .into_iter()
                .find(|(k, _)| *k == (status, 0x22))
                .map(|x| x.1)
        };
        assert_eq!(light(&e, &room, 0x94), Some(1));
        room.decks[0].key_lock = false;
        assert_eq!(light(&e, &room, 0x94), Some(0));
        room.decks[0].key_lock = true;
        room.decks[0].key_synced = true;
        assert_eq!(light(&e, &room, 0x94), Some(127));
        assert_eq!(light(&e, &room, 0x95), Some(1), "deck B's");
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(light(&e, &room, 0x94), Some(1), "deck C's");
        room.decks[2].key_lock = false;
        assert_eq!(light(&e, &room, 0x94), Some(0));
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(light(&e, &room, 0x94), Some(127), "deck A's again");
    }

    #[test]
    fn key_lock_and_key_sync_can_be_learned() {
        let mut e = engine();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        let all = Target::all();
        let targets = [
            Target::KeyLock { deck: 0 },
            Target::KeySync { deck: 0 },
            Target::KeySyncOff { deck: 0 },
            Target::KeyLockOrSync { deck: 1 },
        ];
        for (note, target) in (0x30..).zip(targets) {
            assert!(all.contains(&target), "{target:?}");
            assert_eq!(target.group(), (Part::Transport, target.deck()));
            e.learn = Some(target);
            let out = e.handle(&[0x90, note, 0x7F], &room, &local);
            assert!(
                matches!(&out[..], [MidiOut::Learned(b)] if b.target == target),
                "{out:?}"
            );
            assert_eq!(e.handle(&[0x80, note, 0x00], &room, &local), []);
        }
        assert_eq!(
            Target::KeyLockOrSync { deck: 1 }.label(),
            "Deck B · Key lock (tap) / key sync (hold)"
        );
        let press = |e: &mut MidiEngine, room: &RoomState, note: u8| {
            let mut out = e.handle(&[0x90, note, 0x7F], room, &local);
            out.extend(e.handle(&[0x80, note, 0x00], room, &local));
            out
        };
        // KEY LOCK and KEY SYNC turn on and off, by what the room has.
        assert_eq!(
            press(&mut e, &room, 0x30),
            act(Action::KeyLock { deck: 0, on: false })
        );
        assert_eq!(
            press(&mut e, &room, 0x31),
            act(Action::KeySync { deck: 0, on: true })
        );
        assert_eq!(
            press(&mut e, &room, 0x32),
            act(Action::KeySync { deck: 0, on: false })
        );
        room.decks[0].key_lock = false;
        room.decks[0].key_synced = true;
        assert_eq!(
            press(&mut e, &room, 0x30),
            act(Action::KeyLock { deck: 0, on: true })
        );
        assert_eq!(
            press(&mut e, &room, 0x31),
            act(Action::KeySync { deck: 0, on: false })
        );
        assert_eq!(
            press(&mut e, &room, 0x33),
            act(Action::KeyLock { deck: 1, on: false })
        );
        // Plain lights: each lit for what it does. One that can't be dim,
        // on the button that does both, is lit for key lock too.
        let lit = |e: &MidiEngine, room: &RoomState| -> Vec<bool> {
            let leds = e.leds(room, &local);
            (0x30..0x34)
                .map(|n| leds.iter().any(|(k, on)| *k == (0x90, n) && *on))
                .collect()
        };
        let mut room = RoomState::default();
        room.decks[1].key_lock = false;
        assert_eq!(lit(&e, &room), [true, false, false, false]);
        room.decks[1].key_lock = true;
        assert_eq!(lit(&e, &room), [true, false, false, true]);
        room.decks[0].key_synced = true;
        room.decks[1].key_synced = true;
        assert_eq!(lit(&e, &room), [true, true, false, true]);
    }

    /// Saved at preset 14, before KEY LOCK: it's added, and SHIFT + it, for
    /// both of each side's decks. A KEY LOCK button the DJ had learned for
    /// something else keeps doing that, with SHIFT too.
    #[test]
    fn saved_sc_live_4_mappings_gain_key_lock() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let mut plain = sc_live_4_preset_14();
        plain.jog_ticks_per_rev = Some(1012.0);
        // 8 for KEY LOCK; preset 15 also brought 8 for SHIFT + PITCH BEND
        // (the tempo range) and the 4 Sweep FX buttons, and preset 16 the 4
        // crossfader assigns and 4 for VINYL.
        assert_eq!(plain.upgrade_from(&preset), 8 + 8 + 4 + 4 + 4);
        assert_eq!(lacks(&preset, &plain), [] as [String; 0]);
        assert_eq!(lacks(&plain, &preset), [] as [String; 0]);
        assert_eq!(plain.preset_version, PRESET_VERSION);
        assert_eq!(plain.jog_ticks_per_rev, Some(1012.0));
        assert_eq!(plain.upgrade_from(&preset), 0, "only once");
        // Saved as JSON at 14 and loaded again, as the app does it.
        let json = serde_json::to_vec(&sc_live_4_preset_14()).unwrap();
        let mut loaded: Mapping = serde_json::from_slice(&json).unwrap();
        assert!(!loaded.adopt(&preset));
        loaded.upgrade_from(&preset);
        assert_eq!(loaded.bindings.len(), preset.bindings.len());
        let mut e = MidiEngine::new(loaded, 0.08);
        let (room, local) = (RoomState::default(), LocalParams::default());
        e.handle_at(&[0x94, 0x22, 0x7F], 0, &room, &local);
        assert_eq!(
            e.let_go_still(500_000),
            [Action::KeySync { deck: 0, on: true }]
        );

        // The left KEY LOCK learned as RELOOP (on both of the side's decks,
        // as Learn makes it).
        let mut custom = sc_live_4_preset_14();
        for deck in [0, 2] {
            custom
                .bind(Trigger::note(4, 0x22), Target::Reloop { deck })
                .layered = true;
        }
        // The right side's, and preset 15's 8 tempo range bindings and 4
        // Sweep FX buttons, and preset 16's 4 crossfader assigns and 4
        // VINYL bindings.
        assert_eq!(
            custom.upgrade_from(&preset),
            4 + 8 + 4 + 4 + 4,
            "the right side's"
        );
        let mut e = MidiEngine::new(custom, 0.08);
        for deck in [0, 2] {
            assert_eq!(tap(&mut e, 0x94, 0x22), act(Action::Reloop { deck }));
            send(&mut e, [0x94, 0x1C, 0x7F]);
            assert_eq!(tap(&mut e, 0x94, 0x22), act(Action::Reloop { deck }));
            assert_eq!(
                tap(&mut e, 0x95, 0x22),
                act(Action::KeySync {
                    deck: deck + 1,
                    on: false
                })
            );
            send(&mut e, [0x94, 0x1C, 0x00]);
            assert_eq!(
                tap(&mut e, 0x95, 0x22),
                act(Action::KeyLock {
                    deck: deck + 1,
                    on: false
                })
            );
            tap(&mut e, 0x94, 0x1F);
            tap(&mut e, 0x95, 0x1F);
        }
    }

    fn ejects(m: &Mapping) -> Vec<(Trigger, u8, bool, bool)> {
        let mut v: Vec<_> = m
            .bindings
            .iter()
            .filter_map(|b| match b.target {
                Target::Eject { deck } => Some((b.trigger, deck, b.shift, b.layered)),
                _ => None,
            })
            .collect();
        v.sort_by_key(|x| x.1);
        v
    }

    #[test]
    fn saved_flx6_mappings_gain_shift_load() {
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        let eject = |b: &Binding| matches!(b.target, Target::Eject { .. });
        let mut saved = preset.clone();
        saved.preset_version = 13;
        saved.bindings.retain(|b| !eject(b));
        saved.jog_ticks_per_rev = Some(6387.0);
        // A DJ who'd learned SHIFT + LOAD on deck 2 for something else, and
        // moved deck 1's LOAD to BACK.
        let mut custom = saved.clone();
        custom.bind(Trigger::note(6, 0x59), Target::Reloop { deck: 1 });
        custom
            .bindings
            .retain(|b| b.trigger != Trigger::note(6, 0x46) && b.trigger != Trigger::note(6, 0x65));
        custom.bind(Trigger::note(6, 0x65), Target::Load { deck: 0 });

        assert_eq!(saved.upgrade_from(&preset), 4);
        assert_eq!(ejects(&saved), ejects(&preset));
        assert_eq!(saved.preset_version, PRESET_VERSION);
        assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
        assert_eq!(saved.upgrade_from(&preset), 0, "only once");

        custom.upgrade_from(&preset);
        assert_eq!(
            ejects(&custom)
                .iter()
                .map(|e| (e.0.number, e.1))
                .collect::<Vec<_>>(),
            [(0x58, 0), (0x60, 2), (0x61, 3)]
        );
        let mut e = MidiEngine::new(custom, 0.08);
        assert_eq!(tap(&mut e, 0x96, 0x59), act(Action::Reloop { deck: 1 }));
        assert_eq!(tap(&mut e, 0x96, 0x65), [MidiOut::LoadSelected(0)]);
    }

    /// Saved at preset 13, before DECK layers and SHIFT + LOAD.
    #[test]
    fn saved_sc_live_4_mappings_gain_shift_load() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let left = Trigger::note(15, 0x01);
        let right = Trigger::note(15, 0x02);
        let mut plain = sc_live_4_preset_13();
        assert!(ejects(&plain).is_empty());
        plain.upgrade_from(&preset);
        assert_eq!(ejects(&plain), ejects(&preset));
        assert_eq!(
            ejects(&preset),
            [(left, 0), (right, 1), (left, 2), (right, 3)].map(|(t, d)| (t, d, true, true))
        );

        // Left SHIFT + LOAD in use already (learned): it's kept, for both of
        // the side's decks, and the right side's ejects.
        let mut custom = sc_live_4_preset_13();
        custom.bind(left, Target::Reloop { deck: 0 }).shift = true;
        custom.upgrade_from(&preset);
        assert_eq!(
            ejects(&custom),
            [(right, 1, true, true), (right, 3, true, true)]
        );
        let mut e = MidiEngine::new(custom, 0.08);
        assert_eq!(tap(&mut e, 0x9F, 0x01), [MidiOut::LoadSelected(0)]);
        send(&mut e, [0x94, 0x1C, 0x7F]);
        assert_eq!(tap(&mut e, 0x9F, 0x01), act(Action::Reloop { deck: 0 }));
        assert_eq!(tap(&mut e, 0x9F, 0x02), act(Action::Eject { deck: 1 }));

        // Left LOAD moved to another button, and its own one used for
        // something else: SHIFT + LOAD is where LOAD is now, and SHIFT + the
        // old one still does what that does.
        let moved = Trigger::note(4, 0x06);
        let mut custom = sc_live_4_preset_13();
        for b in &mut custom.bindings {
            if b.target == (Target::Load { deck: 0 }) {
                b.trigger = moved;
            }
        }
        custom.bind(left, Target::BrowseBack);
        custom.upgrade_from(&preset);
        assert_eq!(
            ejects(&custom),
            [(moved, 0), (right, 1), (moved, 2), (right, 3)].map(|(t, d)| (t, d, true, true))
        );
        let mut e = MidiEngine::new(custom, 0.08);
        for deck in [0, 2] {
            assert_eq!(tap(&mut e, 0x94, 0x06), [MidiOut::LoadSelected(deck)]);
            send(&mut e, [0x95, 0x1C, 0x7F]);
            assert_eq!(tap(&mut e, 0x94, 0x06), act(Action::Eject { deck }));
            assert_eq!(tap(&mut e, 0x9F, 0x01), [MidiOut::BrowseBack]);
            send(&mut e, [0x95, 0x1C, 0x00]);
            tap(&mut e, 0x94, 0x1F);
        }
    }

    #[test]
    fn shift_load_can_be_learned() {
        // With Tandem's SHIFT, on a side whose decks take turns: SHIFT + the
        // LOAD button, for the deck the side is on.
        let mut e = sc_live_4();
        e.mapping
            .bindings
            .retain(|b| !matches!(b.target, Target::Eject { .. }));
        e.learn = Some(Target::Eject { deck: 2 });
        send(&mut e, [0x94, 0x1C, 0x7F]);
        let out = send(&mut e, [0x9F, 0x01, 0x7F]);
        let [MidiOut::Learned(b)] = &out[..] else {
            panic!("{out:?}");
        };
        assert!(b.shift && b.layered);
        assert_eq!(b.trigger, Trigger::note(15, 0x01));
        assert_eq!(b.target.label(), "Deck C · Eject");
        send(&mut e, [0x9F, 0x01, 0x00]);
        send(&mut e, [0x94, 0x1C, 0x00]);
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(tap(&mut e, 0x9F, 0x01), [MidiOut::LoadSelected(2)]);
        send(&mut e, [0x94, 0x1C, 0x7F]);
        assert_eq!(tap(&mut e, 0x9F, 0x01), act(Action::Eject { deck: 2 }));
        // It's in the list, right after Load, in the same group.
        let all = Target::all();
        for deck in 0..4 {
            let i = all
                .iter()
                .position(|&t| t == Target::Load { deck })
                .unwrap();
            assert_eq!(all[i + 1], Target::Eject { deck });
            assert_eq!(all[i].group(), all[i + 1].group());
        }
    }

    /// An ejected deck's lights go out, but SYNC's (on until it's turned
    /// off) and the headphone cue's, which is the channel's.
    #[test]
    fn an_ejected_decks_lights_go_out() {
        let e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let mut room = RoomState::default();
        let mut seq = 0;
        let mut go = |room: &mut RoomState, t: i64, action: Action| {
            seq += 1;
            room.apply(&crate::model::Event {
                time: t,
                origin: 1,
                seq,
                action,
            });
        };
        for (deck, n) in [(0, 1), (1, 2)] {
            go(
                &mut room,
                0,
                Action::Load {
                    deck,
                    track: crate::model::TrackId([n; 32]),
                    duration: 200.0,
                    cue: 0.0,
                    grid: crate::grid::BeatGrid::new(0.0, 120.0).map(Box::new),
                    key: -1,
                    hot_cues: None,
                },
            );
        }
        go(&mut room, 0, Action::Volume { deck: 0, v: 0.0 });
        go(&mut room, 0, Action::HotCue { deck: 0, slot: 3 });
        go(&mut room, 0, Action::Sync { deck: 0, on: true });
        go(&mut room, 0, Action::Play { deck: 0 });
        go(
            &mut room,
            1_000_000,
            Action::BeatLoop {
                deck: 0,
                beats: 4.0,
            },
        );
        let mut local = LocalParams::default();
        local.pfl[0] = true;
        let lit = |room: &RoomState| -> Vec<(u8, u8)> {
            e.leds(room, &local)
                .into_iter()
                .filter(|(key, on)| *on && (key.0 == 0x90 || key.0 == 0x97))
                .map(|(key, _)| key)
                .collect()
        };
        assert!(lit(&room).len() > 5, "{:?}", lit(&room));
        go(&mut room, 2_000_000, Action::Eject { deck: 0 });
        // SYNC stays on until it's turned off.
        assert_eq!(lit(&room), [(0x90, 0x58), (0x90, 0x54)]);
    }

    #[test]
    fn sc_live_4_shift() {
        let mut e = sc_live_4();
        // SHIFT on either side shifts the whole controller: SHIFT + pad
        // clears the hot cue, and its release does nothing.
        assert!(send(&mut e, [0x94, 0x1C, 0x7F]).is_empty());
        assert!(e.shift_held());
        assert_eq!(
            send(&mut e, [0x95, 0x10, 0x7F]),
            act(Action::ClearHotCue { deck: 1, slot: 1 })
        );
        assert!(send(&mut e, [0x95, 0x10, 0x00]).is_empty());
        // SHIFT + CUE goes back to the start, SHIFT + SYNC turns sync off.
        assert_eq!(
            tap(&mut e, 0x94, 0x09),
            act(Action::Seek { deck: 0, pos: 0.0 })
        );
        assert_eq!(
            tap(&mut e, 0x94, 0x08)[0],
            MidiOut::Action(Action::Sync { deck: 0, on: false })
        );
        // A control with no SHIFT binding does the same with SHIFT held.
        assert_eq!(tap(&mut e, 0x94, 0x0A), act(Action::Play { deck: 0 }));
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(tap(&mut e, 0x94, 0x0F).len(), 2, "SHIFT + pad still rolls");
        // Both SHIFTs held and one let go: still shifted.
        send(&mut e, [0x95, 0x1C, 0x7F]);
        send(&mut e, [0x94, 0x1C, 0x00]);
        assert!(e.shift_held());
        send(&mut e, [0x95, 0x1C, 0x00]);
        assert!(!e.shift_held());
        assert_eq!(
            send(&mut e, [0x95, 0x10, 0x7F]),
            act(Action::HotCue { deck: 1, slot: 1 })
        );
        assert_eq!(
            send(&mut e, [0x94, 0x09, 0x7F]),
            act(Action::CueDown { deck: 0 })
        );
    }

    #[test]
    fn sc_live_4_shift_tempo_moves_the_fader_not_the_tempo() {
        let mut e = sc_live_4();
        let mut room = RoomState::default();
        let local = LocalParams::default();
        let at = |v: u8| 1.0 + (centred(v) as f64 - 0.5) * 0.16;
        let tempo = |out: Vec<MidiOut>| match out[..] {
            [MidiOut::Action(Action::Tempo { deck: 0, tempo })] => tempo,
            ref other => panic!("{other:?}"),
        };
        room.decks[0].tempo = tempo(e.handle(&[0xB4, 0x1F, 96], &room, &local));
        assert!((room.decks[0].tempo - at(96)).abs() < 1e-9);
        // SHIFT + fader back to the centre: the tempo stays.
        e.handle(&[0x94, 0x1C, 0x7F], &room, &local);
        assert!(e.handle(&[0xB4, 0x1F, 64], &room, &local).is_empty());
        e.handle(&[0x94, 0x1C, 0x00], &room, &local);
        // Then up again: the tempo goes on from where it was.
        let next = tempo(e.handle(&[0xB4, 0x1F, 72], &room, &local));
        let want = at(96) + at(72) - at(64);
        assert!((next - want).abs() < 1e-9, "{next} vs {want}");
    }

    /// SHIFT + PITCH BEND −/+ on the SC Live 4: the deck's tempo range, a
    /// step at a time, stopping at the ends.
    fn ranges(out: Vec<MidiOut>) -> Vec<(u8, f64)> {
        out.into_iter()
            .map(|o| match o {
                MidiOut::TempoRange { deck, range } => (deck, range),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn sc_live_4_shift_pitch_bend_steps_the_tempo_range() {
        let mut e = sc_live_4();
        let shift = |e: &mut MidiEngine, on: bool| send(e, [0x94, 0x1C, if on { 0x7F } else { 0 }]);
        shift(&mut e, true);
        let mut up = vec![];
        for _ in 0..6 {
            up.extend(ranges(tap(&mut e, 0x94, 0x1E)));
        }
        let want = [0.10, 0.16, 0.25, 0.50, 1.00, 1.00].map(|r| (0, r));
        assert_eq!(up, want, "up to ±100% and no further");
        let mut down = vec![];
        for _ in 0..8 {
            down.extend(ranges(tap(&mut e, 0x94, 0x1D)));
        }
        let want = [0.50, 0.25, 0.16, 0.10, 0.08, 0.06, 0.06, 0.06].map(|r| (0, r));
        assert_eq!(down, want, "down to ±6% and no further");
        assert_eq!(e.tempo_range(0), 0.06);
        // The right side's is deck B's; the other decks keep theirs.
        assert_eq!(ranges(tap(&mut e, 0x95, 0x1E)), [(1, 0.10)]);
        assert_eq!(
            (1..4).map(|d| e.tempo_range(d)).collect::<Vec<_>>(),
            [0.10, 0.08, 0.08]
        );
        // Without SHIFT the buttons bend, as before.
        shift(&mut e, false);
        assert_eq!(
            tap(&mut e, 0x94, 0x1E),
            [
                MidiOut::Action(Action::Bend {
                    deck: 0,
                    bend: BEND
                }),
                MidiOut::Action(Action::Bend { deck: 0, bend: 0.0 }),
            ]
        );
        // After DECK, the left side's are deck C's.
        tap(&mut e, 0x94, 0x1F);
        shift(&mut e, true);
        assert_eq!(ranges(tap(&mut e, 0x94, 0x1D)), [(2, 0.06)]);
        assert_eq!((e.tempo_range(0), e.tempo_range(2)), (0.06, 0.06));
        // One engine for every deck's range, or one each.
        let e = MidiEngine::new(Mapping::empty("test"), [0.06, 0.08, 0.5, 1.0]);
        assert_eq!(
            (0..4).map(|d| e.tempo_range(d)).collect::<Vec<_>>(),
            [0.06, 0.08, 0.5, 1.0]
        );
    }

    #[test]
    fn tempo_range_buttons_can_be_learned() {
        let room = RoomState::default();
        let local = LocalParams::default();
        let mut e = MidiEngine::new(Mapping::empty("test"), 0.08);
        e.learn = Some(Target::TempoRangeUp { deck: 1 });
        let out = e.handle(&[0x91, 0x40, 0x7F], &room, &local);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == Trigger::note(1, 0x40)),
            "{out:?}"
        );
        e.handle(&[0x91, 0x40, 0x00], &room, &local);
        assert_eq!(ranges(tap(&mut e, 0x91, 0x40)), [(1, 0.10)]);
        assert!(Target::all().contains(&Target::TempoRangeDown { deck: 3 }));
        assert_eq!(
            Target::TempoRangeUp { deck: 0 }.label(),
            "Deck A · Tempo fader range + (tempo stays)"
        );
        assert_eq!(Target::TempoRangeDown { deck: 2 }.part(), Part::Tempo);
    }

    /// Plays the SC Live 4's pitch fader (7-bit, on the left side), one
    /// reading at a time, into `room`: the tempo after each.
    fn pitch(e: &mut MidiEngine, room: &mut RoomState, values: &[u8]) -> Vec<f64> {
        values
            .iter()
            .map(|&v| {
                drive(e, room, &[[0xB4, 0x1F, v]]);
                room.decks[0].tempo
            })
            .collect()
    }

    /// The same tempos, give or take rounding.
    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }

    #[test]
    fn a_tempo_range_change_never_moves_the_tempo() {
        let mut e = sc_live_4();
        let mut room = RoomState::default();
        let shift_bend = |e: &mut MidiEngine, room: &RoomState, note: u8| {
            let local = LocalParams::default();
            e.handle(&[0x94, 0x1C, 0x7F], room, &local);
            let out = e.handle(&[0x94, note, 0x7F], room, &local);
            e.handle(&[0x94, note, 0x00], room, &local);
            e.handle(&[0x94, 0x1C, 0x00], room, &local);
            assert!(matches!(out[..], [MidiOut::TempoRange { .. }]), "{out:?}");
        };
        let at = |range: f64, v: u8| 1.0 + (centred(v) as f64 - 0.5) * 2.0 * range;
        // The middle is 0%, on any range.
        drive(&mut e, &mut room, &[[0xB4, 0x1F, 64]]);
        assert_eq!(room.decks[0].tempo, 1.0);
        // ±8%, three quarters of the way up: about +4%.
        pitch(&mut e, &mut room, &[70, 80, 90, 96]);
        let four = at(0.08, 96);
        assert!((room.decks[0].tempo - four).abs() < 1e-9);
        assert!((four - 1.04).abs() < 0.001, "{four}");
        // To ±50%: the tempo stays, and the fader still says so.
        for _ in 0..4 {
            shift_bend(&mut e, &room, 0x1E);
        }
        assert_eq!(e.tempo_range(0), 0.5);
        assert_eq!(room.decks[0].tempo, four);
        assert!((e.hardware_tempo(0).unwrap() - four).abs() < 1e-12);
        // Up a little: it rises from +4%, at ±50%'s pace.
        let up = pitch(&mut e, &mut room, &[97, 98]);
        let step = (centred(97) - centred(96)) as f64 * 1.0;
        assert!((up[0] - (four + step)).abs() < 1e-9, "{up:?}");
        assert!((up[1] - (four + 2.0 * step)).abs() < 1e-9, "{up:?}");
        // Back down: +4% where it was, then ±8%'s steps to exactly 0% in
        // the middle.
        let down = pitch(&mut e, &mut room, &(64..=97).rev().collect::<Vec<u8>>());
        assert!((down[1] - four).abs() < 1e-9, "{down:?}");
        assert_eq!(*down.last().unwrap(), 1.0);
        let most = down.windows(2).map(|w| w[0] - w[1]).fold(0.0, f64::max);
        assert!(most <= step + 1e-9, "{most}");
        assert!(down[2..]
            .windows(2)
            .all(|w| w[0] - w[1] <= 0.16 / 126.0 + 1e-7));
        // From the middle on, it's ±50% all the way.
        assert_eq!(
            pitch(&mut e, &mut room, &[80, 96]),
            [at(0.5, 80), at(0.5, 96)]
        );
        assert_eq!(pitch(&mut e, &mut room, &[32]), [at(0.5, 32)]);

        // Back to ±8% from +25% (more than ±8% reaches): it stays +25%,
        // rises from there at ±8%'s pace, and is 0% in the middle.
        let quarter = pitch(&mut e, &mut room, &[64, 80, 96])[2];
        for _ in 0..4 {
            shift_bend(&mut e, &room, 0x1D);
        }
        assert_eq!((e.tempo_range(0), room.decks[0].tempo), (0.08, quarter));
        let up = pitch(&mut e, &mut room, &[100])[0];
        assert!((up - quarter - (centred(100) - centred(96)) as f64 * 0.16).abs() < 1e-9);
        let back = pitch(&mut e, &mut room, &[96, 80, 64]);
        assert!(
            close(&back, &[quarter, 1.0 + (quarter - 1.0) / 2.0, 1.0]),
            "{back:?}"
        );
        // Below the middle the same, the other way round.
        pitch(&mut e, &mut room, &[32]);
        let minus = at(0.08, 32);
        assert_eq!(room.decks[0].tempo, minus);
        shift_bend(&mut e, &room, 0x1E);
        shift_bend(&mut e, &room, 0x1E);
        assert_eq!((e.tempo_range(0), room.decks[0].tempo), (0.16, minus));
        let down = pitch(&mut e, &mut room, &[31])[0];
        assert!((down - minus + (centred(32) - centred(31)) as f64 * 0.32).abs() < 1e-9);
        let back = pitch(&mut e, &mut room, &[32, 64]);
        assert!(close(&back, &[minus, 1.0]), "{back:?}");
    }

    #[test]
    fn off_the_tempo_a_range_change_leaves_the_fader_moving_it_relatively() {
        let mut e = sc_live_4();
        let mut room = RoomState::default();
        // The fader at about +4%, the deck put back to 0% by someone else.
        pitch(&mut e, &mut room, &[64, 80, 96]);
        partner(
            &mut room,
            Action::Tempo {
                deck: 0,
                tempo: 1.0,
            },
        );
        e.set_tempo_range(0, 0.5, &room);
        // Moves by as much as the fader does, at the new range: the middle
        // isn't 0%, as after SYNC off.
        let moved = pitch(&mut e, &mut room, &[97, 64]);
        assert!((moved[0] - 1.0 - (centred(97) - centred(96)) as f64).abs() < 1e-9);
        assert!((moved[1] - (1.0 - (centred(96) - 0.5) as f64)).abs() < 1e-9);
        // A range change with the fader in the middle leaves it as it is:
        // the new range all the way.
        let mut e = sc_live_4();
        let mut room = RoomState::default();
        pitch(&mut e, &mut room, &[64]);
        e.set_tempo_range(0, 1.0, &room);
        assert_eq!(
            pitch(&mut e, &mut room, &[65, 0, 127]),
            [1.0 + (centred(65) as f64 - 0.5) * 2.0, TEMPO_MIN, TEMPO_MAX]
        );
    }

    /// With ±100%, the fader's ends are the room's limits: stopped and
    /// double speed, and its middle is still 0%.
    #[test]
    fn a_hundred_percent_range_goes_from_stopped_to_double_speed() {
        let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 1.0);
        let mut room = RoomState::default();
        assert_eq!(
            pitch(&mut e, &mut room, &[64, 0, 127, 64]),
            [1.0, TEMPO_MIN, TEMPO_MAX, 1.0]
        );
        // SHIFT + fader down, then on down: no further than stopped.
        pitch(&mut e, &mut room, &[0]);
        e.handle(&[0x94, 0x1C, 0x7F], &room, &LocalParams::default());
        pitch(&mut e, &mut room, &[64]);
        e.handle(&[0x94, 0x1C, 0x00], &room, &LocalParams::default());
        assert_eq!(pitch(&mut e, &mut room, &[32, 0]), [TEMPO_MIN, TEMPO_MIN]);
        assert_eq!(e.hardware_tempo(0), Some(TEMPO_MIN));
        // SHIFT + SYNC puts the deck back where the fader is: stopped.
        let local = LocalParams::default();
        e.handle(&[0x94, 0x1C, 0x7F], &room, &local);
        let out = e.handle(&[0x94, 0x08, 0x7F], &room, &local);
        assert_eq!(
            out[1],
            MidiOut::Action(Action::Tempo {
                deck: 0,
                tempo: TEMPO_MIN
            })
        );
        // And a 14-bit fader at ±100%: its middle is within 0.01%.
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 1.0);
        let mut room = RoomState::default();
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, CENTRE, 1));
        assert!((room.decks[0].tempo - 1.0).abs() < 1e-4);
        drive(&mut e, &mut room, &fader(0, 0x00, CENTRE, BOTTOM, 20));
        assert_eq!(room.decks[0].tempo, TEMPO_MIN);
        drive(&mut e, &mut room, &fader(0, 0x00, BOTTOM, TOP, 40));
        assert_eq!(room.decks[0].tempo, TEMPO_MAX);
    }

    /// Saved with preset 14: SHIFT + PITCH BEND comes by itself, where the
    /// DJ has PITCH BEND, unless they use SHIFT + that button already.
    #[test]
    fn saved_sc_live_4_mappings_gain_tempo_ranges() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let plain_ranges = |m: &Mapping| {
            m.bindings
                .iter()
                .filter(|b| b.is_shift_range())
                .map(|b| (b.trigger, b.target, b.layered))
                .collect::<Vec<_>>()
        };
        // Untouched: the preset as it is now, once.
        let mut plain = sc_live_4_preset_14();
        assert!(plain_ranges(&plain).is_empty());
        // 8 for the tempo ranges; preset 15 also brought 8 for KEY LOCK (and
        // SHIFT + it) and the 4 Sweep FX buttons, and preset 16 the 4
        // crossfader assigns and 4 for VINYL.
        assert_eq!(plain.upgrade_from(&preset), 8 + 8 + 4 + 4 + 4);
        assert_eq!(lacks(&preset, &plain), [] as [String; 0]);
        assert_eq!(lacks(&plain, &preset), [] as [String; 0]);
        assert_eq!(plain.preset_version, PRESET_VERSION);
        assert_eq!(plain.upgrade_from(&preset), 0, "only once");
        assert_eq!(plain_ranges(&preset).len(), 8);

        // The left PITCH BEND − moved to another button, its own one used
        // for something else, and SHIFT + the right PITCH BEND + learned for
        // something of the DJ's: all kept.
        let moved = Trigger::note(4, 0x06);
        let mut custom = sc_live_4_preset_14();
        for b in &mut custom.bindings {
            if matches!(b.target, Target::BendDown { deck: 0 | 2 }) {
                b.trigger = moved;
            }
        }
        custom.bind(Trigger::note(4, 0x1D), Target::LoopHalve { deck: 0 });
        custom
            .bind(Trigger::note(5, 0x1E), Target::BrowseBack)
            .shift = true;
        custom.jog_ticks_per_rev = Some(1012.0);
        custom.upgrade_from(&preset);
        assert_eq!(custom.jog_ticks_per_rev, Some(1012.0));
        let mut e = MidiEngine::new(custom, 0.08);
        let room = RoomState::default();
        let local = LocalParams::default();
        e.handle(&[0x95, 0x1C, 0x7F], &room, &local);
        for deck in [0, 2] {
            assert_eq!(
                ranges(tap(&mut e, 0x94, 0x06)),
                [(deck, 0.06)],
                "deck {deck}"
            );
            assert_eq!(ranges(tap(&mut e, 0x94, 0x1E)), [(deck, 0.08)]);
            // SHIFT + the LOOP ½ button: LOOP ½, as before.
            assert_eq!(tap(&mut e, 0x94, 0x1D), act(Action::LoopHalve { deck: 0 }));
            assert_eq!(tap(&mut e, 0x95, 0x1E), [MidiOut::BrowseBack]);
            assert_eq!(ranges(tap(&mut e, 0x95, 0x1D)), [(deck + 1, 0.06)]);
            e.handle(&[0x95, 0x1C, 0x00], &room, &local);
            tap(&mut e, 0x94, 0x1F);
            tap(&mut e, 0x95, 0x1F);
            e.handle(&[0x95, 0x1C, 0x7F], &room, &local);
        }
        // Without SHIFT, the moved button still bends.
        e.handle(&[0x95, 0x1C, 0x00], &room, &local);
        assert_eq!(
            send(&mut e, [0x94, 0x06, 0x7F]),
            act(Action::Bend {
                deck: 0,
                bend: -BEND
            })
        );

        // A saved mapping from before the preset, adopted: the preset's.
        let mut old = sc_live_4_preset_13();
        old.preset = None;
        old.preset_version = 0;
        assert!(old.adopt(&preset));
        assert_eq!(plain_ranges(&old), plain_ranges(&preset));
    }

    #[test]
    fn letting_go_goes_where_pressing_went() {
        let mut e = sc_live_4();
        // A roll held while switching to HOT CUE still ends when let go.
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(send(&mut e, [0x94, 0x13, 0x7F]), roll(0, 1.0, true));
        tap(&mut e, 0x94, 0x0B);
        assert_eq!(send(&mut e, [0x94, 0x13, 0x00]), roll(0, 1.0, false));
        // SHIFT + pad, SHIFT let go first: the pad's release isn't a hot
        // cue's.
        send(&mut e, [0x94, 0x1C, 0x7F]);
        assert_eq!(
            send(&mut e, [0x94, 0x0F, 0x7F]),
            act(Action::ClearHotCue { deck: 0, slot: 0 })
        );
        send(&mut e, [0x94, 0x1C, 0x00]);
        assert!(send(&mut e, [0x94, 0x0F, 0x00]).is_empty());
        // And a hot cue held while SHIFT goes down is let go as a hot cue.
        assert_eq!(
            send(&mut e, [0x94, 0x0F, 0x7F]),
            act(Action::HotCue { deck: 0, slot: 0 })
        );
        send(&mut e, [0x94, 0x1C, 0x7F]);
        assert_eq!(
            send(&mut e, [0x94, 0x0F, 0x00]),
            act(Action::HotCueUp { deck: 0, slot: 0 })
        );
    }

    #[test]
    fn sc_live_4_lights() {
        let mut e = sc_live_4();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        room.decks[0].hot_cues[2] = Some(1.0);
        let light = |e: &MidiEngine, room: &RoomState, k: (u8, u8)| {
            let lights = e.lights(room, &local);
            lights.iter().find(|(kk, _)| *kk == k).map(|x| x.1)
        };
        // HOT CUE lit, LOOP and ROLL dim; SLICER left alone.
        assert_eq!(light(&e, &room, (0x94, 0x0B)), Some(127));
        assert_eq!(light(&e, &room, (0x94, 0x0C)), Some(1));
        assert_eq!(light(&e, &room, (0x94, 0x0D)), Some(1));
        assert_eq!(light(&e, &room, (0x94, 0x0E)), None);
        // Hot cue pads: a set one in its colour (3: yellow), empty ones off.
        assert_eq!(light(&e, &room, (0x94, 0x11)), Some(60));
        assert_eq!(light(&e, &room, (0x94, 0x0F)), Some(0));
        // Buttons are dim, not off; nothing is sent to the jog or bends.
        for k in [(0x94, 0x0A), (0x94, 0x09), (0x94, 0x1C), (0x90, 0x0D)] {
            assert_eq!(light(&e, &room, k), Some(1), "{k:02X?}");
        }
        for k in [(0x94, 0x21), (0x94, 0x1D), (0x94, 0x1E)] {
            assert_eq!(light(&e, &room, k), None, "{k:02X?}");
        }
        // ROLL on the left: its button lit, its pads dark violet; the right
        // side's lights don't change.
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(light(&e, &room, (0x94, 0x0D)), Some(127));
        assert_eq!(light(&e, &room, (0x94, 0x0B)), Some(1));
        assert_eq!(light(&e, &room, (0x94, 0x11)), Some(17));
        assert_eq!(light(&e, &room, (0x95, 0x0B)), Some(127));
        assert_eq!(light(&e, &room, (0x95, 0x0F)), Some(0));
        // The held roll's pad lights white.
        room.decks[0] = crate::model::DeckState {
            track: Some(crate::model::TrackId([1; 32])),
            duration: 100.0,
            playing: true,
            ..Default::default()
        };
        room.apply(&crate::model::Event {
            time: 1_000_000,
            origin: 1,
            seq: 1,
            action: Action::Roll {
                deck: 0,
                beats: 0.5,
                on: true,
            },
        });
        assert_eq!(light(&e, &room, (0x94, 0x12)), Some(63), "pad 4: ½ beat");
        assert_eq!(light(&e, &room, (0x94, 0x13)), Some(17));
        let leds = e.leds(&room, &local);
        assert!(leds.contains(&((0x94, 0x12), true)));
        assert!(leds.contains(&((0x94, 0x13), false)));
        // LOOP: beat loop pads dark green.
        tap(&mut e, 0x94, 0x0C);
        assert_eq!(light(&e, &room, (0x94, 0x12)), Some(4));
        // SHIFT lights both SHIFT buttons while held.
        send(&mut e, [0x95, 0x1C, 0x7F]);
        assert_eq!(light(&e, &room, (0x94, 0x1C)), Some(127));
        assert_eq!(light(&e, &room, (0x95, 0x1C)), Some(127));
    }

    /// The Inpulse 200 MK2's messages below are the ones in
    /// docs/controllers/hercules-djcontrol-inpulse-200-mk2.md: global
    /// controls on MIDI channel 1 (0x90 / 0xB0), the left deck on channel 2
    /// and the right on channel 3, each three channels up while its SHIFT
    /// is held, and the pads on channels 7 and 8.
    fn inpulse_200_mk2() -> MidiEngine {
        MidiEngine::new(builtin_preset("DJControl Inpulse 200 Mk2").unwrap(), 0.08)
    }

    /// Plays messages in and lets the room follow, as a session does.
    /// Returns everything they sent.
    fn follow(e: &mut MidiEngine, room: &mut RoomState, msgs: &[[u8; 3]]) -> Vec<MidiOut> {
        let local = LocalParams::default();
        let mut all = Vec::new();
        for m in msgs {
            for o in e.handle(m, room, &local) {
                if let MidiOut::Action(a) = &o {
                    let seq = all.len() as u64 + 1;
                    room.apply(&crate::model::Event {
                        time: 1_000_000 + seq as i64 * 1000,
                        origin: 1,
                        seq,
                        action: a.clone(),
                    });
                }
                all.push(o);
            }
        }
        all
    }

    #[test]
    fn inpulse_200_mk2_port_names() {
        // The name its sources give (on Windows, macOS and Linux), and with
        // the number Windows may put in front.
        for port in ["DJControl Inpulse 200 Mk2", "2- DJControl Inpulse 200 Mk2"] {
            let p = builtin_preset(port).expect(port);
            assert_eq!(
                p.preset.as_deref(),
                Some("Hercules DJControl Inpulse 200 MK2")
            );
        }
        assert_eq!(
            mapping_key("2- DJControl Inpulse 200 Mk2"),
            "DJControl_Inpulse_200_Mk2"
        );
        // The first Inpulse 200, the MK3 and the bigger models have other
        // labels and other maps.
        for port in [
            "DJControl Inpulse 200",
            "DJControl Inpulse 200 MK3",
            "DJControl Inpulse 300 Mk2",
            "DJControl Inpulse 500",
        ] {
            assert!(builtin_preset(port).is_none(), "{port}");
        }
    }

    #[test]
    fn inpulse_200_mk2_transport_and_shift() {
        let mut e = inpulse_200_mk2();
        for (deck, st) in [(0u8, 0x91u8), (1, 0x92)] {
            // PLAY 0x07, CUE 0x06, SYNC 0x05, LOAD 0x0D, headphone cue 0x0C.
            // Buttons let go with a note-on of velocity 0.
            assert_eq!(tap(&mut e, st, 0x07), act(Action::Play { deck }));
            assert_eq!(
                tap(&mut e, st, 0x06),
                [
                    MidiOut::Action(Action::CueDown { deck }),
                    MidiOut::Action(Action::CueUp { deck }),
                ]
            );
            assert_eq!(tap(&mut e, st, 0x05), act(Action::Sync { deck, on: true }));
            assert_eq!(tap(&mut e, st, 0x0D), [MidiOut::LoadSelected(deck)]);
            assert_eq!(tap(&mut e, st, 0x0C), [MidiOut::TogglePfl(deck)]);
            // With SHIFT held the same buttons arrive three channels up:
            // SHIFT + CUE goes back to the start, SHIFT + SYNC turns sync
            // off.
            let shift = st + 3;
            assert_eq!(
                tap(&mut e, shift, 0x06),
                act(Action::Seek { deck, pos: 0.0 })
            );
            assert_eq!(
                tap(&mut e, shift, 0x05)[0],
                MidiOut::Action(Action::Sync { deck, on: false })
            );
            // SHIFT + LOAD ejects.
            assert_eq!(tap(&mut e, shift, 0x0D), act(Action::Eject { deck }));
            // SHIFT's own note does nothing, nor do SHIFT + PLAY (stutter)
            // or SHIFT + the headphone cue.
            assert!(tap(&mut e, st, 0x04).is_empty());
            for note in [0x07, 0x0C] {
                assert!(tap(&mut e, shift, note).is_empty(), "{note:02X}");
            }
            // SHIFT + LOOP is VINYL: this deck's vinyl mode, off and on
            // again, and nothing for the room.
            assert!(e.vinyl(deck));
            assert!(tap(&mut e, shift, 0x03).is_empty());
            assert!(!e.vinyl(deck));
            tap(&mut e, shift, 0x03);
            assert!(e.vinyl(deck));
        }
    }

    #[test]
    fn inpulse_200_mk2_loop_section() {
        let mut e = inpulse_200_mk2();
        let quantize = e.quantize_loops;
        for (deck, st) in [(0u8, 0x91u8), (1, 0x92)] {
            // LOOP (0x03) is a 4-beat loop; ½ (0x09) and X2 (0x0A) halve
            // and double it.
            assert_eq!(
                tap(&mut e, st, 0x03),
                act(Action::BeatLoop { deck, beats: 4.0 })
            );
            assert_eq!(tap(&mut e, st, 0x09), act(Action::LoopHalve { deck }));
            assert_eq!(tap(&mut e, st, 0x0A), act(Action::LoopDouble { deck }));
            // With SHIFT they are IN and OUT, as printed under them.
            assert_eq!(
                tap(&mut e, st + 3, 0x09),
                act(Action::LoopIn { deck, quantize })
            );
            assert_eq!(
                tap(&mut e, st + 3, 0x0A),
                act(Action::LoopOut { deck, quantize })
            );
            // Holding ½ also sends note 0x0B, and holding LOAD 0x0E.
            assert!(tap(&mut e, st, 0x0B).is_empty());
            assert!(tap(&mut e, st, 0x0E).is_empty());
        }
    }

    #[test]
    fn inpulse_200_mk2_pads() {
        let mut e = inpulse_200_mk2();
        for (deck, st) in [(0u8, 0x96u8), (1, 0x97)] {
            for slot in 0..4u8 {
                // HOT CUE mode: notes 0-3, and 8-11 with SHIFT (clear).
                assert_eq!(
                    tap(&mut e, st, slot),
                    [
                        MidiOut::Action(Action::HotCue { deck, slot }),
                        MidiOut::Action(Action::HotCueUp { deck, slot }),
                    ]
                );
                assert_eq!(
                    tap(&mut e, st, 0x08 + slot),
                    act(Action::ClearHotCue { deck, slot })
                );
                // STEMS (0x10), FX (0x20) and SAMPLER (0x30) pads, plain
                // and with SHIFT (+ 8): Tandem has nothing for them.
                for base in [0x10, 0x18, 0x20, 0x28, 0x30, 0x38] {
                    assert!(tap(&mut e, st, base + slot).is_empty(), "{base:02X}");
                }
            }
        }
        // The pad mode buttons (HOT CUE 0x0F, STEMS 0x10, and with SHIFT FX
        // 0x11 and SAMPLER 0x12) switch the pads inside the unit.
        for st in [0x91, 0x92] {
            for note in [0x0F, 0x10, 0x11, 0x12] {
                assert!(tap(&mut e, st, note).is_empty(), "{note:02X}");
            }
        }
    }

    #[test]
    fn inpulse_200_mk2_jog() {
        let mut e = inpulse_200_mk2();
        let local = LocalParams::default();
        let mut room = RoomState::default();
        room.decks[1].track = Some(crate::model::TrackId([1; 32]));
        let nudge = |e: &mut MidiEngine| match e.flush(None)[..] {
            [Action::Nudge { deck: 1, delta }] => delta,
            ref other => panic!("{other:?}"),
        };
        // Turned by the ring (CC 0x09) while paused: it searches, forwards
        // when clockwise (1 a tick).
        assert!(e.handle(&[0xB2, 0x09, 0x01], &room, &local).is_empty());
        assert!((nudge(&mut e) - SECONDS_PER_TURN / 248.0).abs() < 1e-12);
        // A hand on top of the right platter (note 0x08) holds the record.
        assert_eq!(
            e.handle(&[0x92, 0x08, 0x7F], &room, &local),
            act(Action::JogTouch {
                deck: 1,
                down: true,
                spin: 0.0,
            })
        );
        room.decks[1].scratching = true;
        // Turned with the hand on it: CC 0x0A, bigger steps when faster.
        e.handle(&[0xB2, 0x0A, 0x01], &room, &local);
        e.handle(&[0xB2, 0x0A, 0x03], &room, &local);
        assert!((nudge(&mut e) - 4.0 / 248.0 * SECONDS_PER_TURN).abs() < 1e-12);
        // Anticlockwise counts down from 127: backwards.
        e.handle(&[0xB2, 0x0A, 0x7F], &room, &local);
        e.handle(&[0xB2, 0x0A, 0x7E], &room, &local);
        assert!((nudge(&mut e) + 3.0 / 248.0 * SECONDS_PER_TURN).abs() < 1e-12);
        assert_eq!(
            e.handle_at(&[0x92, 0x08, 0x00], 100_000, &room, &local),
            act(Action::JogTouch {
                deck: 1,
                down: false,
                spin: 0.0,
            })
        );
        room.decks[1].scratching = false;
        // Playing, a second later: the ring bends the speed, up when
        // turned clockwise and down when anticlockwise.
        room.decks[1].playing = true;
        for _ in 0..4 {
            e.handle_at(&[0xB2, 0x09, 0x01], 1_100_000, &room, &local);
        }
        match e.flush(Some(0.025))[..] {
            [Action::Bend { deck: 1, bend }] => assert!(bend > 0.0, "{bend}"),
            ref other => panic!("{other:?}"),
        }
        for _ in 0..12 {
            e.handle_at(&[0xB2, 0x09, 0x7F], 1_125_000, &room, &local);
        }
        match e.flush(Some(0.025))[..] {
            [Action::Bend { deck: 1, bend }] => assert!(bend < 0.0, "{bend}"),
            ref other => panic!("{other:?}"),
        }
        // SHIFT + jog (fast search in other software) arrives on channel
        // 6, touch and turn: left alone.
        assert!(e.handle(&[0x95, 0x08, 0x7F], &room, &local).is_empty());
        assert!(e.handle(&[0xB5, 0x0A, 0x01], &room, &local).is_empty());
        assert!(e.handle(&[0xB5, 0x09, 0x01], &room, &local).is_empty());
        assert!(e.flush(None).is_empty());
    }

    #[test]
    fn inpulse_200_mk2_tempo_fader_falls_towards_plus() {
        let mut e = inpulse_200_mk2();
        let mut room = RoomState::default();
        // 14-bit: CC 0x08, then its fine half on CC 0x28.
        drive(&mut e, &mut room, &fader(1, 0x08, CENTRE, CENTRE, 1));
        let centre = room.decks[0].tempo;
        assert!((centre - 1.0).abs() < 1e-5);
        // Down, towards "+": the value falls and the tempo rises, to +8%.
        let up = tempo_after_pairs(&mut e, &mut room, 0, &fader(1, 0x08, CENTRE, BOTTOM, 37));
        assert!(up.windows(2).all(|w| w[1] > w[0]));
        assert!((room.decks[0].tempo - 1.08).abs() < 1e-9);
        // SHIFT + fader (channel 5) back to the centre: the tempo stays.
        let shifted = fader(4, 0x08, BOTTOM, CENTRE, 37);
        assert!(drive(&mut e, &mut room, &shifted).is_empty());
        assert_eq!(room.decks[0].tempo, 1.08);
        let hw = e.hardware_tempo(0).unwrap();
        assert!((hw - 1.0).abs() < 1e-5, "the fader is at the centre: {hw}");
        // Down again: on from +8%, past the fader's own range.
        tempo_after_pairs(&mut e, &mut room, 0, &fader(1, 0x08, CENTRE, BOTTOM, 37));
        let want = 1.08 + (1.08 - centre);
        assert!((room.decks[0].tempo - want).abs() < 1e-9);
        // The right deck, up to the top ("−"): 8% slower.
        drive(&mut e, &mut room, &fader(2, 0x08, CENTRE, CENTRE, 1));
        let down = tempo_after_pairs(&mut e, &mut room, 1, &fader(2, 0x08, CENTRE, TOP, 37));
        assert!(down.windows(2).all(|w| w[1] < w[0]));
        assert!((room.decks[1].tempo - 0.92).abs() < 1e-9);
    }

    #[test]
    fn inpulse_200_mk2_mixer_and_browse() {
        let mut e = inpulse_200_mk2();
        let mut room = RoomState::default();
        let last = |out: Vec<MidiOut>| out.last().cloned();
        for (deck, st) in [(0u8, 0xB1u8), (1, 0xB2)] {
            let d = deck as usize;
            // Each fader and knob sends its coarse half, then its fine half
            // 32 higher: volume 0x00, FILTER 0x01, LOW 0x02, HIGH 0x04,
            // GAIN 0x05.
            let out = follow(&mut e, &mut room, &[[st, 0x00, 0x40], [st, 0x20, 0x00]]);
            let v = 8192.0 / 16383.0;
            assert_eq!(last(out), Some(MidiOut::Action(Action::Volume { deck, v })));
            follow(&mut e, &mut room, &[[st, 0x01, 0x7F], [st, 0x21, 0x7F]]);
            follow(&mut e, &mut room, &[[st, 0x02, 0x00], [st, 0x22, 0x00]]);
            follow(&mut e, &mut room, &[[st, 0x04, 0x7F], [st, 0x24, 0x7F]]);
            follow(&mut e, &mut room, &[[st, 0x05, 0x20], [st, 0x25, 0x00]]);
            assert_eq!(room.decks[d].volume, v);
            assert_eq!(room.decks[d].filter, 1.0);
            assert_eq!(
                room.decks[d].eq,
                [0.0, 0.5, 1.0],
                "low, (no mid knob), high"
            );
            assert_eq!(room.decks[d].trim, 4096.0 / 16383.0);
            // With SHIFT held the mixer arrives three channels up: left
            // alone.
            for cc in [0x00, 0x01, 0x02, 0x04, 0x05] {
                let msgs = [[st + 3, cc, 0x10], [st + 3, cc + 32, 0x00]];
                assert!(follow(&mut e, &mut room, &msgs).is_empty(), "{cc:02X}");
            }
        }
        // The crossfader: 0 is full left, deck A's side.
        follow(&mut e, &mut room, &[[0xB0, 0x00, 0x00], [0xB0, 0x20, 0x00]]);
        assert_eq!(room.crossfader, 0.0);
        follow(&mut e, &mut room, &[[0xB0, 0x00, 0x7F], [0xB0, 0x20, 0x7F]]);
        assert_eq!(room.crossfader, 1.0);

        let local = LocalParams::default();
        let mut h = |msg: [u8; 3]| e.handle(&msg, &room, &local);
        // BROWSER: clockwise (1) moves down the list, anticlockwise (127)
        // up; pressing it, and SHIFT + pressing it (channel 4).
        assert_eq!(h([0xB0, 0x01, 0x01]), vec![MidiOut::Browse(1)]);
        assert_eq!(h([0xB0, 0x01, 0x03]), vec![MidiOut::Browse(3)]);
        assert_eq!(h([0xB0, 0x01, 0x7F]), vec![MidiOut::Browse(-1)]);
        assert_eq!(h([0x90, 0x00, 0x7F]), vec![MidiOut::BrowsePress]);
        assert!(h([0x90, 0x00, 0x00]).is_empty());
        assert_eq!(h([0x93, 0x00, 0x7F]), vec![MidiOut::BrowseBack]);
        assert!(h([0x93, 0x00, 0x00]).is_empty());
        // Left alone: SHIFT + turn, turning with ASSIST./PREP. held,
        // BEATMATCH GUIDE, MASTER and ASSIST./PREP.
        for msg in [
            [0xB3, 0x01, 0x01],
            [0xB0, 0x02, 0x01],
            [0x90, 0x01, 0x7F],
            [0x90, 0x02, 0x7F],
            [0x90, 0x03, 0x7F],
        ] {
            assert!(h(msg).is_empty(), "{msg:02X?}");
        }
    }

    #[test]
    fn inpulse_200_mk2_level_knobs() {
        let mut e = inpulse_200_mk2();
        let mut local = LocalParams::default();
        // MASTER is CC 0x03 and HEADPHONES CC 0x04 on channel 1, 14-bit.
        let master = [[0xB0, 0x03, 0x7F], [0xB0, 0x23, 0x7F]];
        let out = play_levels(&mut e, &mut local, &master);
        assert!(!out.is_empty());
        assert!(out.iter().all(|o| matches!(o, MidiOut::MasterLevel(_))));
        assert_eq!(local.master_level, 1.0);
        let phones = [[0xB0, 0x04, 0x00], [0xB0, 0x24, 0x00]];
        let out = play_levels(&mut e, &mut local, &phones);
        assert!(!out.is_empty());
        assert!(out.iter().all(|o| matches!(o, MidiOut::HeadphoneLevel(_))));
        assert_eq!(local.hp_level, 0.0);
        assert_eq!(local.master_level, 1.0);
    }

    #[test]
    fn inpulse_200_mk2_lights() {
        let e = inpulse_200_mk2();
        let mut local = LocalParams::default();
        let mut room = RoomState::default();
        let light = |room: &RoomState, local: &LocalParams, k: (u8, u8)| {
            let lights = e.lights(room, local);
            lights.iter().find(|(kk, _)| *kk == k).map(|x| x.1)
        };
        // At rest: twelve lights a side, all off but VINYL (SHIFT + LOOP,
        // on the SHIFT layer): vinyl mode starts on. A light is a note-on to
        // its button's own note, 127 lit and 0 off.
        let rest = e.lights(&room, &local);
        assert_eq!(rest.len(), 24);
        let vinyl = |k: &(u8, u8)| matches!(k, (0x94 | 0x95, 0x03));
        assert!(
            rest.iter()
                .all(|&(k, v)| v == if vinyl(&k) { 127 } else { 0 }),
            "{rest:02X?}"
        );
        // Deck A playing in sync with hot cue 3 set and its headphone cue
        // on; deck B loaded and paused.
        room.decks[0] = crate::model::DeckState {
            track: Some(crate::model::TrackId([1; 32])),
            duration: 100.0,
            playing: true,
            synced: true,
            ..Default::default()
        };
        room.decks[0].hot_cues[2] = Some(1.0);
        room.decks[1].track = Some(crate::model::TrackId([2; 32]));
        local.pfl[0] = true;
        for (k, want) in [
            ((0x91, 0x07), 127), // PLAY
            ((0x91, 0x06), 0),   // CUE
            ((0x91, 0x05), 127), // SYNC
            ((0x91, 0x0C), 127), // headphone cue
            ((0x96, 0x02), 127), // pad 3
            ((0x96, 0x00), 0),   // pad 1
            ((0x92, 0x07), 0),
            ((0x92, 0x06), 127),
            ((0x92, 0x05), 0),
            ((0x92, 0x0C), 0),
            ((0x97, 0x02), 0),
        ] {
            assert_eq!(light(&room, &local, k), Some(want), "{k:02X?}");
        }
        // A 4-beat loop: LOOP lights, and on the SHIFT layer, which the
        // unit shows while SHIFT is held, IN and OUT.
        room.decks[0].loop_in = Some(10.0);
        room.decks[0].loop_out = Some(12.0);
        room.decks[0].looping = true;
        room.decks[0].loop_beats = Some(4.0);
        for k in [(0x91, 0x03), (0x94, 0x09), (0x94, 0x0A)] {
            assert_eq!(light(&room, &local, k), Some(127), "{k:02X?}");
        }
        assert_eq!(light(&room, &local, (0x92, 0x03)), Some(0));
        // Halved to 2 beats: still looping, but LOOP is the 4-beat loop.
        room.decks[0].loop_beats = Some(2.0);
        assert_eq!(light(&room, &local, (0x91, 0x03)), Some(0));
        assert_eq!(light(&room, &local, (0x94, 0x09)), Some(127));
        // Nothing is sent to ½ and X2, the jog, LOAD, SHIFT + SYNC, CUE or
        // a pad, the pad mode buttons, the STEMS, FX and SAMPLER pads, or
        // the buttons and the ring in the middle.
        for k in [
            (0x91, 0x09),
            (0x91, 0x0A),
            (0x91, 0x08),
            (0x91, 0x0D),
            (0x94, 0x05),
            (0x94, 0x06),
            (0x96, 0x0A),
            (0x91, 0x0F),
            (0x91, 0x10),
            (0x96, 0x12),
            (0x96, 0x22),
            (0x96, 0x32),
            (0x90, 0x00),
            (0x93, 0x00),
            (0x90, 0x03),
            (0x90, 0x05),
        ] {
            assert_eq!(light(&room, &local, k), None, "{k:02X?}");
        }
    }

    #[test]
    fn inpulse_200_mk2_preset_is_whole() {
        let preset = builtin_preset("DJControl Inpulse 200 Mk2").unwrap();
        let json = serde_json::to_string(&preset).unwrap();
        assert_eq!(serde_json::from_str::<Mapping>(&json).unwrap(), preset);
        // No level meters on the unit, and plain lights.
        assert!(preset.meters.is_empty());
        assert!(preset.bindings.iter().all(|b| b.light.is_none()));
        // Each message does one thing, and SHIFT and the pad modes are the
        // unit's own business.
        for (i, a) in preset.bindings.iter().enumerate() {
            assert!(!a.shift && a.mode.is_none());
            assert!(
                preset.bindings[i + 1..]
                    .iter()
                    .all(|b| b.trigger != a.trigger),
                "{}",
                a.label()
            );
        }
        // Both decks have the same controls, and C and D have none.
        let on = |d: u8| {
            preset
                .bindings
                .iter()
                .filter(|b| b.target.deck() == Some(d))
                .count()
        };
        assert_eq!((on(0), on(1), on(2), on(3)), (32, 32, 0, 0));
        // No fine half (CC n + 32) of a fader is anything else's message.
        for b in &preset.bindings {
            if b.trigger.kind == MidiKind::Cc {
                assert!(b.trigger.number < 32, "{}", b.label());
            }
        }
    }

    #[test]
    fn learning_with_shift_and_pad_modes() {
        let mut e = sc_live_4();
        let learned = |out: Vec<MidiOut>| match &out[..] {
            [MidiOut::Learned(b)] => b.clone(),
            other => panic!("{other:?}"),
        };
        // Learning deck A's ½-beat roll: ROLL picks the pad mode and isn't
        // learned, and the pad is learned for that mode.
        e.learn = Some(Target::Roll { deck: 0, size: 3 });
        assert!(tap(&mut e, 0x94, 0x0D).is_empty());
        assert_eq!(e.learn, Some(Target::Roll { deck: 0, size: 3 }));
        let b = learned(send(&mut e, [0x94, 0x16, 0x7F]));
        assert_eq!(b.trigger, Trigger::note(4, 0x16));
        assert_eq!((b.mode, b.shift), (Some(PadMode::Rolls), false));
        assert_eq!(
            b.label(),
            "Note 0x16 · ch 5 (pad mode: rolls) (side on deck A)"
        );
        assert!(send(&mut e, [0x94, 0x16, 0x00]).is_empty());
        // Learning with SHIFT held: SHIFT + the pad, in HOT CUE mode.
        tap(&mut e, 0x94, 0x0B);
        e.learn = Some(Target::HotCueClear { deck: 0, slot: 0 });
        assert!(send(&mut e, [0x94, 0x1C, 0x7F]).is_empty());
        let b = learned(send(&mut e, [0x94, 0x0F, 0x7F]));
        assert_eq!((b.mode, b.shift), (Some(PadMode::HotCues), true));
        assert_eq!(
            b.label(),
            "SHIFT + Note 0x0f · ch 5 (pad mode: hot cues) (side on deck A)"
        );
        send(&mut e, [0x94, 0x0F, 0x00]);
        send(&mut e, [0x94, 0x1C, 0x00]);
        // Controls that aren't pads work in every pad mode.
        tap(&mut e, 0x94, 0x0D);
        e.learn = Some(Target::Reloop { deck: 0 });
        let b = learned(send(&mut e, [0x94, 0x28, 0x7F]));
        assert_eq!((b.mode, b.shift), (None, false));
        // A control that had nothing on it takes turns, as the rest of its
        // side does; a mixer channel's doesn't.
        assert!(b.layered);
        send(&mut e, [0x94, 0x28, 0x00]);
        assert_eq!(tap(&mut e, 0x94, 0x28), act(Action::Reloop { deck: 0 }));
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(tap(&mut e, 0x94, 0x28), []);
        tap(&mut e, 0x94, 0x1F);
        e.learn = Some(Target::Pfl { deck: 0 });
        assert!(!learned(send(&mut e, [0x90, 0x2A, 0x7F])).layered);
        send(&mut e, [0x90, 0x2A, 0x00]);
        // SHIFT and the pad mode buttons can be learned themselves.
        e.learn = Some(Target::Shift);
        let b = learned(send(&mut e, [0x94, 0x1C, 0x7F]));
        assert_eq!((b.target, b.shift), (Target::Shift, false));
        e.learn = Some(Target::PadMode {
            deck: 1,
            mode: PadMode::BeatLoops,
        });
        assert_eq!(
            learned(send(&mut e, [0x95, 0x0E, 0x7F])).trigger,
            Trigger::note(5, 0x0E)
        );
        send(&mut e, [0x95, 0x0E, 0x00]);
        assert_eq!(tap(&mut e, 0x95, 0x0E), []);
        assert_eq!(e.pad_mode(1), PadMode::BeatLoops);
        // A controller without pad mode buttons learns pads as before.
        let mut e = engine();
        e.learn = Some(Target::Roll { deck: 0, size: 0 });
        let b = learned(send(&mut e, [0x97, 0x20, 0x7F]));
        assert_eq!((b.mode, b.shift), (None, false));
    }

    /// The SC Live 4 mapping written by hand on 2026-11-14 (Tandem had no
    /// preset for it), as a friend installed it in their mappings folder.
    const SC_LIVE_4_FILE: &str = include_str!("../testdata/SC_LIVE_4.json");

    #[test]
    fn hand_written_sc_live_4_mapping_becomes_the_preset() {
        let saved: Mapping = serde_json::from_str(SC_LIVE_4_FILE).unwrap();
        assert_eq!(saved.preset, None);
        assert_eq!(saved.bindings.len(), 57);
        assert!(saved
            .bindings
            .iter()
            .all(|b| !b.shift && b.mode.is_none() && b.light.is_none()));
        // As it was: hot cues in every pad mode.
        let mut e = MidiEngine::new(saved.clone(), 0.08);
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(
            send(&mut e, [0x94, 0x0F, 0x7F]),
            act(Action::HotCue { deck: 0, slot: 0 })
        );
        // Untouched, it becomes the preset exactly.
        let preset = builtin_preset(&saved.device).expect("a preset for SC LIVE 4");
        let mut m = saved.clone();
        assert!(m.adopt(&preset));
        assert_eq!(m, preset);
        assert_eq!(m.upgrade_from(&preset), 0);
        assert!(!m.adopt(&preset), "only once");
        // Calibrated, with the jog inverted, and with RELOOP learned onto
        // deck B's pad 8 (where hot cue 8 stays).
        let mut m = saved.clone();
        m.jog_ticks_per_rev = Some(1012.0);
        m.scratch_sensitivity = 1.5;
        m.vinyl = false;
        let jog = Trigger::cc(4, 0x36);
        m.bindings
            .iter_mut()
            .find(|b| b.trigger == jog)
            .unwrap()
            .invert = true;
        let pad8 = Trigger::note(5, 0x16);
        m.bind(pad8, Target::Reloop { deck: 1 });
        assert!(m.adopt(&preset));
        assert_eq!(m.preset.as_deref(), Some("Denon SC Live 4"));
        assert_eq!(m.preset_version, PRESET_VERSION);
        assert_eq!(m.jog_ticks_per_rev, Some(1012.0));
        assert_eq!((m.scratch_sensitivity, m.vinyl), (1.5, false));
        let at = |m: &Mapping, t: Trigger| {
            m.bindings
                .iter()
                .filter(|b| b.trigger == t)
                .cloned()
                .collect::<Vec<_>>()
        };
        let jogs = at(&m, jog);
        assert!(jogs[0].invert && jogs[0].rel == RelMode::TwosComplement);
        let pad8_bindings: Vec<Target> = at(&m, pad8).iter().map(|b| b.target).collect();
        assert_eq!(
            pad8_bindings,
            [
                Target::HotCue { deck: 1, slot: 7 },
                Target::Reloop { deck: 1 },
                Target::HotCue { deck: 3, slot: 7 },
                Target::Reloop { deck: 3 }
            ]
        );
        assert!(at(&m, pad8).iter().all(|b| b.layered));
        assert_eq!(m.bindings.len(), preset.bindings.len() - 8 + 4);
        // Saved and loaded again, it's the same, and deck A's pads roll.
        let json = serde_json::to_vec_pretty(&m).unwrap();
        let m: Mapping = serde_json::from_slice(&json).unwrap();
        let mut e = MidiEngine::new(m, 0.08);
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(send(&mut e, [0x94, 0x12, 0x7F]), roll(0, 0.5, true));
        assert_eq!(send(&mut e, [0x94, 0x12, 0x00]), roll(0, 0.5, false));
    }

    #[test]
    fn saved_sc_live_4_mappings_gain_new_pad_modes() {
        // As if a later preset added the ROLL pads: saved mappings gain
        // them on every pad, even though the pads already do hot cues and
        // beat loops in the other modes...
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let rolls = |b: &Binding| b.mode == Some(PadMode::Rolls);
        let mut saved = preset.clone();
        // From before the decks took turns, so the DJ's own pads are copied
        // to the side's other deck too.
        saved.preset_version = FIRST_LAYERED_PRESET - 1;
        saved.bindings.retain(|b| !rolls(b));
        // ...but not on a pad the DJ learned a control onto (it works in
        // every mode), or one they learned a roll onto themselves.
        saved.bind(Trigger::note(5, 0x16), Target::Reloop { deck: 1 });
        saved
            .bind(Trigger::note(4, 0x0F), Target::Roll { deck: 0, size: 7 })
            .mode = Some(PadMode::Rolls);
        // All four decks' pads but the two, on both of the side's decks;
        // and the two, copied to the side's other deck.
        assert_eq!(saved.upgrade_from(&preset), 32 - 4 + 2);
        let mut e = MidiEngine::new(saved, 0.08);
        tap(&mut e, 0x94, 0x0D);
        assert_eq!(send(&mut e, [0x94, 0x0F, 0x7F]), roll(0, 8.0, true));
        assert_eq!(send(&mut e, [0x94, 0x10, 0x7F]), roll(0, 0.125, true));
        tap(&mut e, 0x95, 0x0D);
        assert_eq!(
            send(&mut e, [0x95, 0x16, 0x7F]),
            act(Action::Reloop { deck: 1 })
        );
    }

    #[test]
    fn only_mappings_mostly_like_the_preset_are_adopted() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        // Learned by hand for some other layout: one of three is the preset's.
        let mut m = Mapping::empty("SC LIVE 4");
        m.bind(Trigger::note(4, 0x0A), Target::Play { deck: 0 });
        m.bind(Trigger::note(4, 0x09), Target::Play { deck: 1 });
        m.bind(Trigger::note(4, 0x08), Target::Cue { deck: 1 });
        let before = m.clone();
        assert!(!m.adopt(&preset));
        assert_eq!(m, before);
        // Nothing learned yet, or already a preset's: left alone.
        assert!(!Mapping::empty("SC LIVE 4").adopt(&preset));
        let mut flx = pioneer_ddj("DDJ-FLX6", "Pioneer DDJ-FLX6", 4, 2048.0);
        assert!(!flx.adopt(&builtin_preset("DDJ-FLX6").unwrap()));
    }

    #[test]
    fn shift_pad_modes_and_lights_are_saved() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let json = serde_json::to_string(&preset).unwrap();
        assert_eq!(serde_json::from_str::<Mapping>(&json).unwrap(), preset);
        // Bindings that need none of them are saved as before.
        let flx = serde_json::to_string(&pioneer_ddj("DDJ-FLX6", "test", 4, 2048.0)).unwrap();
        for field in ["\"shift\"", "\"mode\"", "\"light\""] {
            assert!(!flx.contains(field), "{field}");
        }
    }

    /// Messages recorded from a DDJ-FLX6 with `--midi-monitor`, as it
    /// prints them: seconds, the bytes, what they are.
    fn recorded(lines: &str) -> Vec<(i64, [u8; 3])> {
        lines
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                let t: f64 = w.next()?.parse().ok()?;
                let mut b = [0u8; 3];
                for x in &mut b {
                    *x = u8::from_str_radix(w.next()?, 16).ok()?;
                }
                Some(((t * 1e6) as i64, b))
            })
            .collect()
    }

    /// Play recorded messages into the engine at their times, applying the
    /// actions it sends to the room. Returns the actions.
    fn replay(e: &mut MidiEngine, room: &mut RoomState, lines: &str) -> Vec<Action> {
        let local = LocalParams::default();
        let mut acts = Vec::new();
        for (t, m) in recorded(lines) {
            for o in e.handle_at(&m, t, room, &local) {
                if let MidiOut::Action(a) = o {
                    room.apply(&crate::model::Event {
                        time: t,
                        origin: 1,
                        seq: acts.len() as u64 + 1,
                        action: a.clone(),
                    });
                    acts.push(a);
                }
            }
        }
        acts
    }

    fn flx6() -> MidiEngine {
        MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08)
    }

    /// A room whose effect slots all have depths of their own, to catch one
    /// changing.
    fn fx_room() -> RoomState {
        let mut room = RoomState::default();
        for (d, deck) in room.decks.iter_mut().enumerate() {
            for (i, s) in deck.fx.slots.iter_mut().enumerate() {
                s.depth = 0.1 + 0.2 * i as f32 + 0.05 * d as f32;
            }
        }
        room
    }

    fn depths(room: &RoomState) -> Vec<f32> {
        room.decks
            .iter()
            .flat_map(|d| d.fx.slots.map(|s| s.depth))
            .collect()
    }

    /// Recorded right after a power cycle (the knob in the middle): FX
    /// SELECT pressed six times, once round both units. Each press sends
    /// the knob's position for the new slot, and moving onto the other unit
    /// its channel too.
    const FLX6_FX_SELECT_ROUND: &str = "
  23.153  94 71 7F                 Note 0x71 on (127) · ch 5
  23.153  94 70 00                 Note 0x70 off · ch 5
  23.153  B4 04 40                 CC 0x04 = 64 · ch 5
  23.153  B4 24 00                 CC 0x24 = 0 · ch 5
  24.171  94 72 7F                 Note 0x72 on (127) · ch 5
  24.171  94 71 00                 Note 0x71 off · ch 5
  24.171  B4 06 40                 CC 0x06 = 64 · ch 5
  24.171  B4 26 00                 CC 0x26 = 0 · ch 5
  25.191  95 70 7F                 Note 0x70 on (127) · ch 6
  25.191  94 72 00                 Note 0x72 off · ch 5
  25.191  B5 02 40                 CC 0x02 = 64 · ch 6
  25.191  B5 22 00                 CC 0x22 = 0 · ch 6
  25.191  95 1C 7F                 Note 0x1c on (127) · ch 6
  25.191  95 1E 00                 Note 0x1e off · ch 6
  25.191  95 1D 00                 Note 0x1d off · ch 6
  25.191  95 1F 00                 Note 0x1f off · ch 6
  25.191  95 14 00                 Note 0x14 off · ch 6
  26.219  95 71 7F                 Note 0x71 on (127) · ch 6
  26.219  95 70 00                 Note 0x70 off · ch 6
  26.219  B5 04 40                 CC 0x04 = 64 · ch 6
  26.219  B5 24 00                 CC 0x24 = 0 · ch 6
  27.231  95 72 7F                 Note 0x72 on (127) · ch 6
  27.231  95 71 00                 Note 0x71 off · ch 6
  27.231  B5 06 40                 CC 0x06 = 64 · ch 6
  27.231  B5 26 00                 CC 0x26 = 0 · ch 6
  28.275  94 70 7F                 Note 0x70 on (127) · ch 5
  28.275  95 72 00                 Note 0x72 off · ch 6
  28.275  B4 02 40                 CC 0x02 = 64 · ch 5
  28.275  B4 22 00                 CC 0x22 = 0 · ch 5
  28.275  94 1C 7F                 Note 0x1c on (127) · ch 5
  28.275  94 1E 00                 Note 0x1e off · ch 5
  28.275  94 1D 00                 Note 0x1d off · ch 5
  28.275  94 1F 00                 Note 0x1f off · ch 5
  28.275  94 14 00                 Note 0x14 off · ch 5
";

    #[test]
    fn flx6_fx_select_round_after_power_on_changes_no_depth() {
        let mut e = flx6();
        // Both units power on at CH1.
        assert_eq!((e.fx_unit_deck(0), e.fx_unit_deck(1)), (Some(0), Some(0)));
        for on in [false, true] {
            let mut room = fx_room();
            for d in &mut room.decks {
                for s in &mut d.fx.slots {
                    s.on = on;
                }
            }
            let before = depths(&room);
            let acts = replay(&mut e, &mut room, FLX6_FX_SELECT_ROUND);
            assert_eq!(acts, [], "slots on: {on}");
            assert_eq!(depths(&room), before);
            assert_eq!((e.fx_unit_deck(0), e.fx_unit_deck(1)), (Some(0), Some(0)));
        }
    }

    #[test]
    fn only_running_slots_ask_for_the_fx_knob_to_be_picked_up() {
        // After FX SELECT the knob sits in the middle, away from every
        // slot's depth. A slot that's off takes it as it is, so there's
        // nothing to tell the DJ; one that's on waits for it.
        let mut e = flx6();
        let mut room = fx_room();
        replay(&mut e, &mut room, FLX6_FX_SELECT_ROUND);
        assert!(!e.waiting_for_pickup().is_empty());
        assert_eq!(e.waiting_for_pickup_in(&room), []);
        room.decks[0].fx.slots[1].on = true;
        let mut waiting = e.waiting_for_pickup_in(&room);
        waiting.sort_by_key(|t| t.label());
        // Both units are on deck A, so both units' knobs for its slot 2.
        assert_eq!(
            waiting,
            [
                Target::FxDepth { unit: 0, slot: 1 },
                Target::FxDepth { unit: 1, slot: 1 }
            ]
        );
    }

    #[test]
    fn flx6_ch_select_points_a_unit_at_a_deck_and_mst_parks_it() {
        let mut e = flx6();
        let mut room = fx_room();
        // CH SELECT pressed round on FX1, then on FX2 (as recorded: CH2,
        // CH4, MST, CH3, CH1).
        let fx1 = [
            ("  76.972  94 1D 7F\n  76.972  94 1C 00", Some(1)),
            ("  77.326  94 1F 7F\n  77.326  94 1D 00", Some(3)),
            ("  77.682  94 14 7F\n  77.682  94 1F 00", None),
            ("  78.054  94 1E 7F\n  78.054  94 14 00", Some(2)),
            ("  78.454  94 1C 7F\n  78.454  94 1E 00", Some(0)),
        ];
        for (lines, deck) in fx1 {
            assert_eq!(replay(&mut e, &mut room, lines), []);
            assert_eq!(e.fx_unit_deck(0), deck, "{lines}");
            assert_eq!(e.fx_unit_deck(1), Some(0));
        }
        replay(&mut e, &mut room, "  83.032  95 1D 7F\n  83.032  95 1C 00");
        assert_eq!((e.fx_unit_deck(0), e.fx_unit_deck(1)), (Some(0), Some(1)));
        // A parked unit does nothing.
        replay(&mut e, &mut room, "  83.716  95 14 7F\n  83.716  95 1F 00");
        assert_eq!(e.fx_unit_deck(1), None);
        let before = room;
        let acts = replay(
            &mut e,
            &mut room,
            "  104.486  95 48 7F\n  104.624  95 48 00\n  108.972  95 06 7F\n  89.112  B5 02 01\n  89.112  B5 22 6F",
        );
        assert_eq!(acts, []);
        assert_eq!(room, before);
    }

    #[test]
    fn flx6_fx_knob_and_on_off() {
        let mut e = flx6();
        let mut room = fx_room();
        let knob = |coarse: u16, fine: u16| ((coarse << 7) | fine) as f32 / 16383.0;
        // FX SELECT onto FX2-1 (the knob at zero), then the knob turned up:
        // the slot is off, so it takes the knob as it is.
        replay(
            &mut e,
            &mut room,
            "
  82.140  95 70 7F                 Note 0x70 on (127) · ch 6
  82.140  94 72 00                 Note 0x72 off · ch 5
  82.140  B5 02 00                 CC 0x02 = 0 · ch 6
  82.140  B5 22 00                 CC 0x22 = 0 · ch 6
",
        );
        assert_eq!(depths(&room), depths(&fx_room()));
        let acts = replay(
            &mut e,
            &mut room,
            "
  89.112  B5 02 01                 CC 0x02 = 1 · ch 6
  89.112  B5 22 6F                 CC 0x22 = 111 · ch 6
  89.119  B5 02 04                 CC 0x02 = 4 · ch 6
  89.119  B5 22 02                 CC 0x22 = 2 · ch 6
  89.124  B5 02 06                 CC 0x02 = 6 · ch 6
  89.124  B5 22 14                 CC 0x22 = 20 · ch 6
  89.130  B5 02 07                 CC 0x02 = 7 · ch 6
  89.130  B5 22 62                 CC 0x22 = 98 · ch 6
  89.136  B5 02 08                 CC 0x02 = 8 · ch 6
  89.136  B5 22 6B                 CC 0x22 = 107 · ch 6
",
        );
        assert!(acts.iter().all(|a| matches!(
            a,
            Action::FxDepth {
                deck: 0,
                slot: 0,
                ..
            }
        )));
        assert_eq!(room.decks[0].fx.slots[0].depth, knob(8, 107));
        // FX SELECT onto FX2-2: its position comes twice, and neither
        // reading changes the slot. Then the knob, turned down a little, sets it.
        let acts = replay(
            &mut e,
            &mut room,
            "
  99.204  95 71 7F                 Note 0x71 on (127) · ch 6
  99.204  95 70 00                 Note 0x70 off · ch 6
  99.204  B5 04 40                 CC 0x04 = 64 · ch 6
  99.204  B5 24 00                 CC 0x24 = 0 · ch 6
  99.204  B5 04 40                 CC 0x04 = 64 · ch 6
  99.204  B5 24 00                 CC 0x24 = 0 · ch 6
",
        );
        assert_eq!(acts, []);
        assert_eq!(
            room.decks[0].fx.slots[1].depth,
            fx_room().decks[0].fx.slots[1].depth
        );
        let lines = "
 100.608  B5 04 3F                 CC 0x04 = 63 · ch 6
 100.608  B5 24 08                 CC 0x24 = 8 · ch 6
 100.614  B5 04 3E                 CC 0x04 = 62 · ch 6
 100.614  B5 24 32                 CC 0x24 = 50 · ch 6
";
        replay(&mut e, &mut room, lines);
        assert_eq!(room.decks[0].fx.slots[1].depth, knob(62, 50));
        // Meanwhile the partner turns it right down. ON/OFF: first the
        // depth goes to where the knob is, then the slot comes on.
        room.decks[0].fx.slots[1].depth = 0.0;
        let on = "
 104.486  95 48 7F                 Note 0x48 on (127) · ch 6
 104.624  95 48 00                 Note 0x48 off · ch 6
";
        assert_eq!(
            replay(&mut e, &mut room, on),
            [
                Action::FxDepth {
                    deck: 0,
                    slot: 1,
                    v: knob(62, 50)
                },
                Action::FxOn {
                    deck: 0,
                    slot: 1,
                    on: true
                }
            ]
        );
        // Running, and the partner moves it to 0.8: the knob has to come up
        // past it before it takes over.
        room.decks[0].fx.slots[1].depth = 0.8;
        let turn = |from: u16, to: u16| -> String {
            let mut v = String::new();
            let step = if to > from { 1 } else { -1i32 };
            let mut c = from as i32;
            while c != to as i32 {
                c += step;
                v += &format!("  101.000  B5 04 {c:02X}\n  101.000  B5 24 00\n");
            }
            v
        };
        assert_eq!(replay(&mut e, &mut room, &turn(62, 50)), []);
        // (Within 0.04 of it counts as there, as for every soft takeover.)
        assert_eq!(replay(&mut e, &mut room, &turn(50, 96)), []);
        let acts = replay(&mut e, &mut room, &turn(96, 106));
        assert!(!acts.is_empty());
        assert_eq!(room.decks[0].fx.slots[1].depth, knob(106, 0));
        // Off again (the tail rings out); the knob sets it directly again.
        assert_eq!(
            replay(
                &mut e,
                &mut room,
                "  106.092  95 48 7F\n  106.274  95 48 00"
            ),
            [Action::FxOn {
                deck: 0,
                slot: 1,
                on: false
            }]
        );
        replay(&mut e, &mut room, &turn(106, 20));
        assert_eq!(room.decks[0].fx.slots[1].depth, knob(20, 0));
        // FX SELECT away and back, the knob turned meanwhile for another
        // slot: coming back on a running slot doesn't make it jump either.
        replay(&mut e, &mut room, "  106.5  95 48 7F\n  106.6  95 48 00");
        assert!(room.decks[0].fx.slots[1].on);
        let away_and_back = "
  107.0  95 72 7F
  107.0  95 71 00
  107.0  B5 06 14
  107.0  B5 26 00
  107.2  B5 06 60
  107.2  B5 26 00
  107.4  95 71 7F
  107.4  95 72 00
  107.4  B5 04 60
  107.4  B5 24 00
  107.6  B5 04 61
  107.6  B5 24 00
";
        let before = room.decks[0].fx.slots[1].depth;
        let acts = replay(&mut e, &mut room, away_and_back);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a, Action::FxDepth { slot: 1, .. })),
            "{acts:?}"
        );
        assert_eq!(room.decks[0].fx.slots[1].depth, before);
    }

    #[test]
    fn flx6_beat_buttons_and_lights() {
        let mut e = flx6();
        let mut room = fx_room();
        let local = LocalParams::default();
        let beat_lights = |e: &MidiEngine, room: &RoomState| e.fx_beat_lights(room);
        assert_eq!(
            beat_lights(&e, &room),
            [((0xB4, 0x64), 0x05), ((0xB5, 0x64), 0x05)],
            "1 beat on deck A, for both units"
        );
        // BEAT ◀ twice, then ▶ twice, on FX2 (deck A).
        let acts = replay(
            &mut e,
            &mut room,
            "
 108.972  95 06 7F                 Note 0x06 on (127) · ch 6
 109.096  95 06 00                 Note 0x06 off · ch 6
 109.296  95 06 7F                 Note 0x06 on (127) · ch 6
 109.412  95 06 00                 Note 0x06 off · ch 6
",
        );
        assert_eq!(
            acts,
            [
                Action::FxBeats { deck: 0, beats: 4 },
                Action::FxBeats { deck: 0, beats: 3 }
            ]
        );
        assert_eq!(beat_lights(&e, &room)[1], ((0xB5, 0x64), 0x04), "½");
        replay(
            &mut e,
            &mut room,
            "
 110.476  95 07 7F                 Note 0x07 on (127) · ch 6
 110.612  95 07 00                 Note 0x07 off · ch 6
 110.812  95 07 7F                 Note 0x07 on (127) · ch 6
 110.944  95 07 00                 Note 0x07 off · ch 6
",
        );
        assert_eq!(room.decks[0].fx.beats, 5);
        // Every BEATS value's light, as measured.
        let want = [
            0x01, 0x02, 0x03, 0x04, 0x21, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A,
        ];
        for (i, &v) in want.iter().enumerate() {
            room.decks[0].fx.beats = i as u8;
            assert_eq!(beat_lights(&e, &room)[0].1, v, "{} beats", FX_BEATS[i]);
        }
        // At the ends, a step further does nothing.
        room.decks[0].fx.beats = 10;
        assert_eq!(
            replay(&mut e, &mut room, "  1.0  95 07 7F\n  1.1  95 07 00"),
            []
        );
        room.decks[0].fx.beats = 0;
        assert_eq!(
            replay(&mut e, &mut room, "  1.0  95 06 7F\n  1.1  95 06 00"),
            []
        );
        // ON/OFF lights: flashing (127) while the slot is on.
        room.decks[0].fx.slots[1].on = true;
        let lights = e.lights(&room, &local);
        let light = |key| lights.iter().find(|l| l.0 == key).map(|l| l.1);
        assert_eq!(light((0x95, 0x48)), Some(0x7F));
        assert_eq!(light((0x94, 0x48)), Some(0x7F));
        assert_eq!(light((0x95, 0x47)), Some(0x00));
        // FX1 on MST: its lights go dark (0x0B lights no BEATS light).
        replay(&mut e, &mut room, "  2.0  94 14 7F");
        let lights = e.lights(&room, &local);
        assert_eq!(lights.iter().find(|l| l.0 == (0x94, 0x48)).unwrap().1, 0);
        assert_eq!(beat_lights(&e, &room)[0], ((0xB4, 0x64), 0x0B));
        assert_eq!(
            e.fx_beat_lights_dark(),
            [((0xB4, 0x64), 0x0B), ((0xB5, 0x64), 0x0B)]
        );
        // FX SELECT onto a slot: its ON/OFF light and its unit's BEATS
        // light go out again.
        assert_eq!(e.take_resend(), []);
        replay(&mut e, &mut room, "  3.0  95 71 7F\n  3.0  95 70 00");
        assert_eq!(e.take_resend(), [(0x95, 0x48), (0xB5, 0x64)]);
        assert_eq!(e.take_resend(), []);
    }

    #[test]
    fn effects_can_be_learned_and_a_one_knob_controller_sets_all_three() {
        let all = Target::all();
        for unit in 0..FX_UNITS as u8 {
            for slot in 0..FX_SLOTS as u8 {
                for t in [
                    Target::FxOn { unit, slot },
                    Target::FxDepth { unit, slot },
                    Target::FxNext { unit, slot },
                    Target::FxFocus { unit, slot },
                ] {
                    assert_eq!(all.iter().filter(|&&x| x == t).count(), 1, "{t:?}");
                }
            }
            assert!(all.contains(&Target::FxAssignNone { unit }));
            assert!(all.contains(&Target::FxDepthAll { unit }));
        }
        assert!(Target::FxDepth { unit: 0, slot: 0 }.is_absolute());
        assert_eq!(Target::FxOn { unit: 0, slot: 0 }.deck(), None);
        // Learned onto a plain controller: unit 2 works deck B.
        let mut e = engine();
        let (mut room, local) = (fx_room(), LocalParams::default());
        e.learn = Some(Target::FxDepthAll { unit: 1 });
        e.handle(&[0xB0, 0x30, 0x10], &room, &local);
        e.learn = Some(Target::FxNext { unit: 1, slot: 2 });
        e.handle(&[0x90, 0x31, 0x7F], &room, &local);
        e.learn = Some(Target::FxOn { unit: 1, slot: 2 });
        e.handle(&[0x90, 0x32, 0x7F], &room, &local);
        room.decks[1].fx.slots[2].on = true;
        // Off slots take the knob; the one that's on waits for it.
        let outs = follow(&mut e, &mut room, &[[0xB0, 0x30, 0x40]]);
        assert_eq!(outs.len(), 2);
        let d = room.decks[1].fx.slots.map(|s| s.depth);
        assert_eq!((d[0], d[1]), (64.0 / 127.0, 64.0 / 127.0));
        assert_eq!(d[2], fx_room().decks[1].fx.slots[2].depth);
        assert_eq!(
            follow(&mut e, &mut room, &[[0x90, 0x31, 0x7F]]),
            [MidiOut::Action(Action::FxSelect {
                deck: 1,
                slot: 2,
                kind: crate::model::FxKind::Echo
            })]
        );
        assert_eq!(
            follow(&mut e, &mut room, &[[0x90, 0x32, 0x7F]]),
            [MidiOut::Action(Action::FxOn {
                deck: 1,
                slot: 2,
                on: false
            })]
        );
    }

    #[test]
    fn saved_v12_flx6_mappings_gain_the_beat_fx_strip() {
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        let fx = |t: &Target| t.deck().is_none() && t.label().starts_with("FX unit");
        assert_eq!(preset.bindings.iter().filter(|b| fx(&b.target)).count(), 32);
        // As saved by preset 12: no strip, no BEATS lights, no unit decks.
        let mut json: serde_json::Value = serde_json::to_value(&preset).unwrap();
        let o = json.as_object_mut().unwrap();
        o.remove("fx_unit_decks");
        o.remove("fx_beat_lights");
        o.insert("preset_version".into(), 12.into());
        let mut saved: Mapping = serde_json::from_value(json).unwrap();
        saved.bindings.retain(|b| !fx(&b.target));
        saved.jog_ticks_per_rev = Some(6387.0);
        assert_eq!(saved.fx_unit_decks, [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(saved.upgrade_from(&preset), 32 + 2);
        assert_eq!(saved.bindings.len(), preset.bindings.len());
        assert_eq!(saved.fx_beat_lights, preset.fx_beat_lights);
        assert_eq!(saved.fx_unit_decks, [Some(0), Some(0), Some(2), Some(3)]);
        assert_eq!(saved.jog_ticks_per_rev, Some(6387.0));
        assert_eq!(saved.upgrade_from(&preset), 0, "only once");
        // And it works.
        let mut e = MidiEngine::new(saved, 0.08);
        let mut room = fx_room();
        assert_eq!(
            replay(&mut e, &mut room, "  1.0  94 47 7F"),
            [Action::FxOn {
                deck: 0,
                slot: 0,
                on: true
            }]
        );
        // The FLX4 and DDJ-400 share the family's layout, but their strips
        // send other messages: they get none of it.
        let small = builtin_preset("DDJ-FLX4").unwrap();
        assert!(!small.bindings.iter().any(|b| fx(&b.target)));
        assert!(small.fx_beat_lights.is_empty());
    }

    /// A controller with two decks' worth of controls for four decks, whose
    /// controls send the same whichever deck a side is on: SYNC and the
    /// tempo fader of the left side, for decks A and C.
    fn layered(deck_buttons: [(u8, u8); 2]) -> MidiEngine {
        let mut m = Mapping::empty("test");
        for deck in [0u8, 2] {
            m.bind(Trigger::note(4, 0x08), Target::Sync { deck })
                .layered = true;
            m.bind(Trigger::cc(4, 0x1F), Target::Tempo { deck }).layered = true;
        }
        // The right side has decks of its own.
        m.bind(Trigger::note(5, 0x08), Target::Sync { deck: 1 });
        for (deck, note) in deck_buttons {
            m.bind(Trigger::note(4, note), Target::DeckSelect { deck });
        }
        MidiEngine::new(m, 0.08)
    }

    #[test]
    fn a_side_that_shares_its_controls_follows_its_deck_buttons() {
        // DECK 1 and DECK 3 buttons.
        let mut e = layered([(0, 0x30), (2, 0x31)]);
        let sync = |deck| act(Action::Sync { deck, on: true });
        assert_eq!(e.side_deck(0), 0);
        assert_eq!(send(&mut e, [0x94, 0x08, 0x7F]), sync(0));
        assert_eq!(tap(&mut e, 0x94, 0x31), []);
        assert_eq!((e.side_deck(0), e.side_deck(1)), (2, 1));
        assert_eq!(send(&mut e, [0x94, 0x08, 0x7F]), sync(2));
        // The other side's controls don't take turns.
        assert_eq!(send(&mut e, [0x95, 0x08, 0x7F]), sync(1));
        // The lights are deck C's, and DECK 3 is lit.
        let mut room = RoomState::default();
        room.decks[2].synced = true;
        let lit = |e: &MidiEngine, room: &RoomState, key: (u8, u8)| {
            e.leds(room, &LocalParams::default())
                .into_iter()
                .find(|(k, _)| *k == key)
                .map(|(_, on)| on)
        };
        assert_eq!(lit(&e, &room, (0x94, 0x08)), Some(true));
        assert_eq!(lit(&e, &room, (0x94, 0x31)), Some(true));
        assert_eq!(lit(&e, &room, (0x94, 0x30)), Some(false));
        tap(&mut e, 0x94, 0x30);
        assert_eq!(e.side_deck(0), 0);
        assert_eq!(lit(&e, &room, (0x94, 0x08)), Some(false));
        assert_eq!(send(&mut e, [0x94, 0x08, 0x7F]), sync(0));
        // The fader moved while it was deck C's: its first reading back on
        // deck A only says where it is.
        tap(&mut e, 0x94, 0x31);
        let (room, local) = (RoomState::default(), LocalParams::default());
        assert_eq!(e.handle(&[0xB4, 0x1F, 100], &room, &local), []);
        let out = e.handle(&[0xB4, 0x1F, 101], &room, &local);
        assert!(
            matches!(out[..], [MidiOut::Action(Action::Tempo { deck: 2, .. })]),
            "{out:?}"
        );
        // Another mapping starts on decks A and B again.
        let mapping = e.mapping.clone();
        e.load(mapping);
        assert_eq!(e.side_deck(0), 0);
    }

    #[test]
    fn one_deck_button_switches_back_and_forth() {
        let mut e = layered([(0, 0x1F), (2, 0x1F)]);
        let sync = |deck| act(Action::Sync { deck, on: true });
        let lit = |e: &MidiEngine| {
            e.leds(&RoomState::default(), &LocalParams::default())
                .into_iter()
                .find(|(k, _)| *k == (0x94, 0x1F))
                .map(|(_, on)| on)
        };
        assert_eq!(lit(&e), Some(false));
        assert_eq!(tap(&mut e, 0x94, 0x1F), []);
        assert_eq!(e.side_deck(0), 2);
        assert_eq!(lit(&e), Some(true), "lit while the side is on deck C");
        assert_eq!(send(&mut e, [0x94, 0x08, 0x7F]), sync(2));
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(e.side_deck(0), 0);
        assert_eq!(lit(&e), Some(false));
        assert_eq!(send(&mut e, [0x94, 0x08, 0x7F]), sync(0));
    }

    #[test]
    fn controls_that_take_turns_are_saved_and_named_as_such() {
        let e = layered([(0, 0x1F), (2, 0x1F)]);
        let b = e.mapping.binding_for(Target::Sync { deck: 2 }).unwrap();
        assert_eq!(b.label(), "Note 0x08 · ch 5 (side on deck C)");
        let json = serde_json::to_string(&e.mapping).unwrap();
        assert_eq!(json.matches("\"layered\":true").count(), 4);
        assert!(
            !json.contains("\"layered\":false"),
            "left out when it isn't"
        );
        let back: Mapping = serde_json::from_str(&json).unwrap();
        assert_eq!(back, e.mapping);
        // The two decks' bindings don't stand in each other's way, but
        // another control on the same note does.
        let [a, c] = [0u8, 2].map(|deck| back.binding_for(Target::Sync { deck }).unwrap().clone());
        assert!(!a.overlaps(&c));
        let mut cue = a.clone();
        cue.target = Target::Cue { deck: 2 };
        assert!(cue.overlaps(&c) && !cue.overlaps(&a));
        // A DDJ-FLX6 keeps track of its decks itself: Tandem leaves its
        // DECK lights alone.
        let flx6 = flx6();
        assert!(!flx6.mapping.bindings.iter().any(|b| b.layered));
        assert!(!flx6
            .leds(&RoomState::default(), &LocalParams::default())
            .iter()
            .any(|(k, _)| k.1 == 0x3C));
    }

    #[test]
    fn learning_a_control_that_takes_turns_keeps_it_taking_turns() {
        let mut e = layered([(0, 0x30), (2, 0x31)]);
        // Deck C's SYNC, learned again from the list.
        e.learn = Some(Target::Sync { deck: 2 });
        let out = send(&mut e, [0x94, 0x08, 0x7F]);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if b.layered),
            "{out:?}"
        );
        // A control of its own isn't.
        e.learn = Some(Target::Play { deck: 2 });
        let out = send(&mut e, [0x92, 0x0B, 0x7F]);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if !b.layered),
            "{out:?}"
        );
    }

    // Several controls on one target.

    /// Plays messages in, `dt` ms after one another from `t`, and lets the
    /// room follow. Returns everything they sent.
    fn play(
        e: &mut MidiEngine,
        room: &mut RoomState,
        t: &mut i64,
        dt: i64,
        msgs: &[[u8; 3]],
    ) -> Vec<MidiOut> {
        let local = LocalParams::default();
        let mut all = Vec::new();
        for m in msgs {
            *t += dt * 1000;
            for o in e.handle_at(m, *t, room, &local) {
                if let MidiOut::Action(a) = &o {
                    room.apply(&crate::model::Event {
                        time: *t,
                        origin: 1,
                        seq: *t as u64 + all.len() as u64,
                        action: a.clone(),
                    });
                }
                all.push(o);
            }
        }
        all
    }

    /// The largest change of deck A's tempo from one message to the next.
    fn biggest_step(
        e: &mut MidiEngine,
        room: &mut RoomState,
        t: &mut i64,
        msgs: &[[u8; 3]],
    ) -> f64 {
        let mut most = 0.0f64;
        for m in msgs {
            let before = room.decks[0].tempo;
            play(e, room, t, 5, &[*m]);
            most = most.max((room.decks[0].tempo - before).abs());
        }
        most
    }

    /// The learned bindings of a target, in order.
    fn on(e: &MidiEngine, target: Target) -> Vec<Trigger> {
        e.mapping.bound(target).map(|b| b.trigger).collect()
    }

    /// A 7-bit fader on MIDI channel 4, CC 0x1A (the FLX6 has none), from `from` to `to`.
    fn knob4(from: u8, to: u8) -> Vec<[u8; 3]> {
        let mut v: Vec<u8> = (from.min(to)..=from.max(to)).collect();
        if from > to {
            v.reverse();
        }
        v.into_iter().map(|x| [0xB3, 0x1A, x]).collect()
    }

    #[test]
    fn two_tempo_faders_move_the_tempo_from_where_it_is() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        e.mapping
            .bind(Trigger::cc(3, 0x1A), Target::Tempo { deck: 0 });
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        // The first fader sets the deck, to +4%.
        play(
            &mut e,
            &mut room,
            &mut t,
            5,
            &fader(0, 0, CENTRE, CENTRE, 1),
        );
        play(
            &mut e,
            &mut room,
            &mut t,
            5,
            &fader(0, 0, CENTRE, 12288, 20),
        );
        let first = room.decks[0].tempo;
        assert!((first - (1.0 + (12288.0 / 16383.0 - 0.5) * 0.16)).abs() < 1e-9);
        // The second is at the bottom: its first reading only says so, and
        // from there the tempo moves by as much as it does.
        t += 2_000_000;
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &knob4(0, 0)), []);
        let step = 0.16 / 127.0 + 1e-6;
        assert!(biggest_step(&mut e, &mut room, &mut t, &knob4(1, 20)) < step);
        let want = first + 20.0 * 0.16 / 128.0;
        assert!((room.decks[0].tempo - want).abs() < 1e-6);
        // SHIFT + SYNC goes to the one moved last.
        let hw = e.hardware_tempo(0).unwrap();
        assert!((hw - (1.0 + (centred(20) as f64 - 0.5) * 0.16)).abs() < 1e-6);
        // Back on the first, which hasn't moved since: no jump either way
        // (the fader's own steps are far smaller than the 8% between them).
        t += 2_000_000;
        let before = room.decks[0].tempo;
        let down = fader(0, 0, 12288, 8000, 100);
        let most = biggest_step(&mut e, &mut room, &mut t, &down);
        assert!(most < 0.0015, "{most}");
        // (The first pair said where it was: 1/100 of the way.)
        let want = before + (8000.0 - (12288.0 - 42.88)) / 16383.0 * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 2e-5);
        // Both moved at once, message about message: each moves the tempo
        // by what it moved itself.
        let before = room.decks[0].tempo;
        let (a, b) = (fader(0, 0, 8000, 9000, 20), knob4(21, 40));
        t += 2_000_000;
        play(&mut e, &mut room, &mut t, 5, &knob4(20, 20));
        play(&mut e, &mut room, &mut t, 5, &fader(0, 0, 8000, 8000, 1));
        let mixed: Vec<[u8; 3]> = a
            .chunks(2)
            .zip(b)
            .flat_map(|(a, b)| [a[0], a[1], b])
            .collect();
        play(&mut e, &mut room, &mut t, 3, &mixed);
        let want = before + (1000.0 / 16383.0 + 20.0 / 128.0) * 0.16;
        assert!((room.decks[0].tempo - want).abs() < 1e-4);
        // SHIFT + SYNC, with the second moved last, and the deck is on it.
        play(
            &mut e,
            &mut room,
            &mut t,
            5,
            &[[0x90, FLX6_SHIFT_SYNC, 127]],
        );
        let at = |v: u8| 1.0 + (centred(v) as f64 - 0.5) * 0.16;
        assert!((room.decks[0].tempo - at(40)).abs() < 1e-6);
        play(&mut e, &mut room, &mut t, 5, &knob4(41, 50));
        assert!((room.decks[0].tempo - at(50)).abs() < 1e-6);
    }

    #[test]
    fn a_fader_with_two_messages_counts_each_move_once() {
        // The FLX6's tempo fader, its SHIFT message added as a tempo fader
        // too: it's one fader, whichever message it sends.
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        e.learn = Some(Target::Tempo { deck: 0 });
        e.learn_adds = true;
        let local = LocalParams::default();
        e.handle(&[0xB0, 0x05, 64], &RoomState::default(), &local);
        assert_eq!(
            on(&e, Target::Tempo { deck: 0 }),
            [Trigger::cc(0, 0x00), Trigger::cc(0, 0x05)]
        );
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        play(
            &mut e,
            &mut room,
            &mut t,
            5,
            &fader(0, 0, CENTRE, CENTRE, 1),
        );
        play(&mut e, &mut room, &mut t, 5, &fader(0, 0, CENTRE, 4096, 40));
        t += 1_000_000;
        play(&mut e, &mut room, &mut t, 5, &fader(0, 5, 4096, 9000, 40));
        t += 1_000_000;
        let back = fader(0, 0, 9000, 6000, 40);
        let most = biggest_step(&mut e, &mut room, &mut t, &back);
        assert!(most < 0.0015, "{most}");
        // Where the fader is, but for what its two first readings (1/40 of
        // a move each) only said.
        let at = |p: f64| 1.0 + (p / 16383.0 - 0.5) * 0.16;
        let slack = (4904.0 + 3000.0) / 40.0 / 16383.0 * 0.16 + 1e-4;
        assert!((room.decks[0].tempo - at(6000.0)).abs() < slack);
    }

    #[test]
    fn shift_moves_the_tempo_fader_that_sent_it() {
        let cc = Trigger::cc;
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        e.mapping.bind(cc(3, 0x1A), Target::Tempo { deck: 0 });
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        play(
            &mut e,
            &mut room,
            &mut t,
            5,
            &fader(0, 0, CENTRE, CENTRE, 1),
        );
        play(&mut e, &mut room, &mut t, 5, &knob4(10, 14));
        let tempo = room.decks[0].tempo;
        // SHIFT + the first fader moves it alone, and no tempo.
        assert_eq!(
            play(&mut e, &mut room, &mut t, 5, &fader(0, 5, CENTRE, 2000, 30)),
            []
        );
        // It goes on from there without a jump, and so does the second.
        let most = biggest_step(&mut e, &mut room, &mut t, &fader(0, 0, 2000, 3000, 30));
        assert!(most > 0.0 && most < 0.0015, "{most}");
        let moved = room.decks[0].tempo - tempo;
        assert!((moved - 1000.0 / 16383.0 * 0.16).abs() < 1e-5, "{moved}");
        let most = biggest_step(&mut e, &mut room, &mut t, &knob4(15, 30));
        assert!(most > 0.0 && most < 0.16 / 127.0 + 1e-6, "{most}");

        // Which fader a SHIFT message comes from.
        let tempo = Target::Tempo { deck: 0 };
        let shift = Target::TempoShift { deck: 0 };
        let of = |m: &Mapping, t: Trigger| m.fader_behind(0, t);
        let flx6 = builtin_preset("DDJ-FLX6").unwrap();
        assert_eq!(of(&flx6, cc(0, 0x05)), cc(0, 0x00));
        assert_eq!(of(&e.mapping, cc(0, 0x05)), cc(0, 0x00));
        assert_eq!(of(&e.mapping, cc(3, 0x1A)), cc(3, 0x1A));
        // The same message with SHIFT held (SC Live 4), and another channel
        // (Inpulse 200 MK2).
        let mut sc = builtin_preset("SC LIVE 4").unwrap();
        sc.bind(cc(3, 0x1A), tempo);
        assert_eq!(of(&sc, cc(4, 0x1F)), cc(4, 0x1F));
        let mut inpulse = builtin_preset("DJControl Inpulse 200 Mk2").unwrap();
        inpulse.bind(cc(1, 0x00), tempo);
        assert_eq!(of(&inpulse, cc(4, 0x08)), cc(1, 0x08));
        // Two faders with a SHIFT message each, bound in any order.
        let mut m = Mapping::empty("test");
        for (t, target) in [
            (cc(0, 0x21), tempo),
            (cc(0, 0x00), tempo),
            (cc(0, 0x05), shift),
            (cc(0, 0x26), shift),
        ] {
            m.bind(t, target);
        }
        assert_eq!(of(&m, cc(0, 0x05)), cc(0, 0x00));
        assert_eq!(of(&m, cc(0, 0x26)), cc(0, 0x21));
        // SHIFT + tempo fader on its own, and one nothing is bound to.
        let mut m = Mapping::empty("test");
        m.bind(cc(0, 0x05), shift);
        assert_eq!(of(&m, cc(0, 0x05)), cc(0, 0x05));
    }

    #[test]
    fn a_deck_switch_forgets_where_every_tempo_fader_was() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        e.mapping
            .bind(Trigger::cc(3, 0x1A), Target::Tempo { deck: 0 });
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        play(&mut e, &mut room, &mut t, 5, &fader(0, 0, CENTRE, 4096, 10));
        play(&mut e, &mut room, &mut t, 5, &knob4(60, 64));
        let a = room.decks[0].tempo;
        // Deck 3, where the fader goes to the top, and back to deck 1.
        play(&mut e, &mut room, &mut t, 5, &[[0x92, 0x3C, 0x7F]]);
        play(&mut e, &mut room, &mut t, 5, &fader(2, 0, 4096, 16000, 10));
        play(&mut e, &mut room, &mut t, 5, &[[0x90, 0x3C, 0x7F]]);
        assert_eq!(e.hardware_tempo(0), None);
        let up = fader(0, 0, 16000, 16383, 10);
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &up[..2]), []);
        assert!(biggest_step(&mut e, &mut room, &mut t, &up[2..]) < 0.0015);
        t += 1_000_000;
        assert!(biggest_step(&mut e, &mut room, &mut t, &knob4(10, 30)) < 0.0013);
        assert!((room.decks[0].tempo - a).abs() < 0.03);
    }

    #[test]
    fn two_faders_on_a_volume_each_pick_it_up() {
        let mut e = engine();
        let target = Target::Volume { deck: 0 };
        e.mapping.bind(Trigger::cc(0, 0x13), target);
        e.mapping.bind(Trigger::cc(3, 0x1A), target);
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        let a = |v: u8| [0xB0, 0x13, v];
        // The first sets it (nobody has touched it).
        play(&mut e, &mut room, &mut t, 5, &[a(100), a(102)]);
        assert_eq!(room.decks[0].volume, 102.0 / 127.0);
        assert_eq!(e.waiting_for_pickup(), []);
        // The second, at the bottom, waits until it gets there.
        t += 1_000_000;
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &knob4(5, 90)), []);
        assert_eq!(e.waiting_for_pickup(), [target]);
        // (The first still has it, and moving it says nothing of waiting.)
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &[a(103)]).len(), 1);
        assert_eq!(e.waiting_for_pickup(), []);
        play(&mut e, &mut room, &mut t, 5, &knob4(91, 110));
        assert_eq!(room.decks[0].volume, 110.0 / 127.0);
        assert_eq!(e.waiting_for_pickup(), []);
        play(&mut e, &mut room, &mut t, 5, &knob4(109, 20));
        assert_eq!(room.decks[0].volume, 20.0 / 127.0);
        // The first, where it was left, doesn't pull it back up…
        t += 1_000_000;
        assert_eq!(
            play(&mut e, &mut room, &mut t, 5, &[a(101), a(99), a(60), a(40)]),
            []
        );
        assert_eq!(e.waiting_for_pickup(), [target]);
        // …but picks it up when it comes to it, and goes on from there.
        let out = play(&mut e, &mut room, &mut t, 5, &[a(21), a(18), a(30)]);
        assert_eq!(out.len(), 3);
        assert_eq!(room.decks[0].volume, 30.0 / 127.0);
        assert_eq!(e.waiting_for_pickup(), []);

        // Neither has the value: moving one and then the other, on either
        // side of it, isn't crossing it.
        room.decks[0].volume = 0.5;
        for _ in 0..4 {
            assert_eq!(play(&mut e, &mut room, &mut t, 5, &[a(10)]), []);
            assert_eq!(play(&mut e, &mut room, &mut t, 5, &knob4(120, 120)), []);
        }
        // Nor does one take it because it's back where nobody had moved it.
        let mut e = engine();
        e.mapping.bind(Trigger::cc(0, 0x13), target);
        e.mapping.bind(Trigger::cc(3, 0x1A), target);
        let mut room = RoomState::default();
        play(&mut e, &mut room, &mut t, 5, &[a(60), a(127)]);
        assert_eq!(room.decks[0].volume, 1.0);
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &knob4(3, 4)), []);
    }

    #[test]
    fn a_fader_on_two_messages_doesnt_cross_where_it_hasnt_been() {
        // One fader that sends another message with SHIFT held, with both
        // on the volume: moved with SHIFT, then the partner moves the
        // volume. Without SHIFT it isn't where that message left it.
        let mut e = engine();
        let target = Target::Volume { deck: 0 };
        e.mapping.bind(Trigger::cc(0, 0x13), target);
        e.mapping.bind(Trigger::cc(3, 0x1A), target);
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        let a = |v: u8| [0xB0, 0x13, v];
        play(&mut e, &mut room, &mut t, 5, &[a(30), a(25)]);
        t += 1_000_000;
        play(&mut e, &mut room, &mut t, 5, &knob4(25, 110));
        assert_eq!(room.decks[0].volume, 110.0 / 127.0);
        room.decks[0].volume = 0.5;
        t += 1_000_000;
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &[a(111), a(112)]), []);
        // Coming down to it, it picks it up.
        let down: Vec<[u8; 3]> = (60..112).rev().map(a).collect();
        assert!(!play(&mut e, &mut room, &mut t, 5, &down).is_empty());
    }

    #[test]
    fn two_knobs_on_an_effect_dont_fight() {
        let mut e = flx6();
        e.mapping
            .bind(Trigger::cc(3, 0x1A), Target::FxDepth { unit: 0, slot: 0 });
        let (mut room, mut t) = (fx_room(), 1_000_000);
        // Off, it takes whichever moves; the same reading again isn't one.
        let depth = |room: &RoomState| room.decks[0].fx.slots[0].depth;
        play(&mut e, &mut room, &mut t, 5, &knob4(90, 100));
        assert_eq!(depth(&room), 100.0 / 127.0);
        play(&mut e, &mut room, &mut t, 5, &[[0xB4, 0x02, 20]]);
        assert_eq!(depth(&room), 20.0 / 127.0);
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &knob4(100, 100)), []);
        // On: the knob moved last has it (that was the second one again,
        // where it was), and the other waits.
        play(&mut e, &mut room, &mut t, 5, &[[0x94, 0x47, 0x7F]]);
        assert!(room.decks[0].fx.slots[0].on);
        assert_eq!(depth(&room), 100.0 / 127.0);
        t += 1_000_000;
        let strip = |v: u8| [0xB4, 0x02, v];
        assert_eq!(
            play(&mut e, &mut room, &mut t, 5, &[strip(21), strip(60)]),
            []
        );
        play(&mut e, &mut room, &mut t, 5, &knob4(99, 80));
        assert_eq!(depth(&room), 80.0 / 127.0);
        // FX SELECT: each one's next reading only says where it is.
        play(&mut e, &mut room, &mut t, 5, &[[0x94, 0x70, 0x7F]]);
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &[strip(79)]), []);
        assert_eq!(play(&mut e, &mut room, &mut t, 5, &knob4(40, 40)), []);
        assert_eq!(depth(&room), 80.0 / 127.0);
    }

    #[test]
    fn what_two_buttons_hold_ends_with_the_last_one_let_go() {
        let d = 0u8;
        let held = [
            Target::Cue { deck: d },
            Target::HotCue { deck: d, slot: 2 },
            Target::Roll { deck: d, size: 3 },
            Target::BendUp { deck: d },
            Target::BendDown { deck: d },
            Target::JogTouch { deck: d },
        ];
        for target in held {
            let mut e = engine();
            e.mapping.bind(Trigger::note(0, 1), target);
            e.mapping.bind(Trigger::cc(0, 0x40), target);
            let mut room = RoomState::default();
            room.decks[0].track = Some(crate::model::TrackId([1; 32]));
            room.decks[0].duration = 100.0;
            let mut t = 1_000_000;
            let name = target.label();
            let note = |v: u8| [0x90, 1, v];
            let cc = |v: u8| [0xB0, 0x40, v];
            let down = play(&mut e, &mut room, &mut t, 5, &[note(127)]);
            assert_eq!(down.len(), 1, "{name}");
            play(&mut e, &mut room, &mut t, 5, &[cc(127)]);
            // Either one first.
            assert_eq!(
                play(&mut e, &mut room, &mut t, 5, &[note(0)]),
                [],
                "{name} is still held"
            );
            assert_eq!(play(&mut e, &mut room, &mut t, 5, &[cc(0)]).len(), 1);
            play(&mut e, &mut room, &mut t, 5, &[note(127), cc(127)]);
            assert_eq!(play(&mut e, &mut room, &mut t, 5, &[cc(0)]), []);
            let up = play(&mut e, &mut room, &mut t, 5, &[note(0)]);
            let [MidiOut::Action(up)] = &up[..] else {
                panic!("{name}: {up:?}");
            };
            let ends = match target {
                Target::Cue { deck } => *up == Action::CueUp { deck },
                Target::HotCue { deck, slot } => *up == Action::HotCueUp { deck, slot },
                Target::Roll { .. } => matches!(up, Action::Roll { on: false, .. }),
                Target::JogTouch { .. } => matches!(up, Action::JogTouch { down: false, .. }),
                _ => matches!(up, Action::Bend { bend, .. } if *bend == 0.0),
            };
            assert!(ends, "{name}: {up:?}");
            // Everything let go at once ends it once.
            play(&mut e, &mut room, &mut t, 5, &[note(127), cc(127)]);
            assert_eq!(e.let_go(&room).len(), 1, "{name}");
            assert!(e.let_go(&room).is_empty());
        }
    }

    #[test]
    fn two_shifts_and_two_toggles() {
        let mut e = engine();
        for ch in [0, 1] {
            e.mapping.bind(Trigger::note(ch, 0x3F), Target::Shift);
            e.mapping
                .bind(Trigger::note(ch, 0x0B), Target::Play { deck: 0 });
            e.mapping
                .bind(Trigger::note(ch, 0x0C), Target::Pfl { deck: 0 });
        }
        send(&mut e, [0x90, 0x3F, 127]);
        send(&mut e, [0x91, 0x3F, 127]);
        send(&mut e, [0x90, 0x3F, 0]);
        assert!(e.shift_held());
        send(&mut e, [0x91, 0x3F, 0]);
        assert!(!e.shift_held());
        // A toggle turns over once for each press, however they overlap.
        let mut room = RoomState::default();
        room.decks[0].track = Some(crate::model::TrackId([1; 32]));
        let mut t = 1_000_000;
        let press = |ch: u8| [0x90 | ch, 0x0B, 127];
        for (msg, playing) in [(press(0), true), (press(1), false), (press(1), true)] {
            let out = play(&mut e, &mut room, &mut t, 5, &[msg]);
            assert_eq!(out.len(), 1);
            assert_eq!(room.decks[0].playing, playing);
        }
        assert_eq!(tap(&mut e, 0x90, 0x0C), [MidiOut::TogglePfl(0)]);
        assert_eq!(tap(&mut e, 0x91, 0x0C), [MidiOut::TogglePfl(0)]);
        // Both buttons' lights follow.
        let lit = |e: &MidiEngine, on: bool| {
            let local = LocalParams {
                pfl: [on; DECKS],
                ..LocalParams::default()
            };
            e.leds(&RoomState::default(), &local)
                .into_iter()
                .filter(|(k, _)| k.1 == 0x0C)
                .collect::<Vec<_>>()
        };
        assert_eq!(lit(&e, true), [((0x90, 0x0C), true), ((0x91, 0x0C), true)]);
        assert_eq!(
            lit(&e, false),
            [((0x90, 0x0C), false), ((0x91, 0x0C), false)]
        );
        // One message on one target twice (a pad in every mode, and in the
        // one it's in) is still one press.
        let again = e.mapping.bindings[1].clone();
        assert_eq!(again.target, Target::Play { deck: 0 });
        e.mapping.bindings.push(again);
        assert_eq!(tap(&mut e, 0x90, 0x0B).len(), 1);
    }

    #[test]
    fn a_button_held_when_learning_starts_is_let_go() {
        let mut e = engine();
        let cue = Target::Cue { deck: 0 };
        e.mapping.bind(Trigger::note(0, 1), cue);
        e.mapping.bind(Trigger::note(0, 2), cue);
        send(&mut e, [0x90, 1, 127]);
        e.learn = Some(Target::Play { deck: 0 });
        assert_eq!(send(&mut e, [0x90, 1, 0]), act(Action::CueUp { deck: 0 }));
        assert_eq!(e.learn, Some(Target::Play { deck: 0 }), "still learning");
        e.learn = None;
        // So the other button's release isn't held up.
        send(&mut e, [0x90, 2, 127]);
        assert_eq!(send(&mut e, [0x90, 2, 0]), act(Action::CueUp { deck: 0 }));
        // The same for the step-by-step setup.
        send(&mut e, [0x90, 1, 127]);
        e.wizard = Some(Wizard::new(e.mapping.clone(), Default::default()));
        assert_eq!(send(&mut e, [0x90, 1, 0]), act(Action::CueUp { deck: 0 }));
        assert_eq!(send(&mut e, [0x90, 1, 127]), []);
        assert_eq!(send(&mut e, [0x90, 1, 0]), []);
    }

    #[test]
    fn controls_are_added_and_taken_away_one_by_one() {
        let mut e = engine();
        let play = Target::Play { deck: 0 };
        let note = |n: u8| Trigger::note(0, n);
        let add = |e: &mut MidiEngine, target: Target, adds: bool, n: u8| {
            (e.learn, e.learn_adds) = (Some(target), adds);
            let out = send(e, [0x90, n, 127]);
            send(e, [0x80, n, 0]);
            out
        };
        // Learn, then two more.
        for (n, adds) in [(1, false), (2, true), (3, true)] {
            let out = add(&mut e, play, adds, n);
            assert!(matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == note(n)));
            assert_eq!((e.learn, e.learn_adds), (None, false));
        }
        assert_eq!(on(&e, play), [note(1), note(2), note(3)]);
        for n in 1..=3 {
            assert_eq!(tap(&mut e, 0x90, n), act(Action::Play { deck: 0 }));
        }
        // One it has already: nothing changes, and it says so.
        let before = e.mapping.clone();
        let out = add(&mut e, play, true, 2);
        assert!(matches!(&out[..], [MidiOut::AlreadyBound(b)] if b.trigger == note(2)));
        assert_eq!((e.learn, e.learn_adds), (None, false));
        assert_eq!(e.mapping, before);
        // One that does something else does both, and it's named.
        add(&mut e, Target::Cue { deck: 1 }, false, 4);
        add(&mut e, play, true, 4);
        let both = e.mapping.bound(play).last().unwrap().clone();
        assert_eq!(e.mapping.also(&both), [Target::Cue { deck: 1 }]);
        assert_eq!(send(&mut e, [0x90, 4, 127]).len(), 2);
        send(&mut e, [0x80, 4, 0]);
        let first = e.mapping.bound(play).next().unwrap();
        assert_eq!(e.mapping.also(first), []);
        // With SHIFT held it's another control.
        e.mapping.bind(Trigger::note(0, 9), Target::Shift);
        send(&mut e, [0x90, 9, 127]);
        let out = add(&mut e, play, true, 1);
        assert!(
            matches!(&out[..], [MidiOut::Learned(b)] if b.shift),
            "{out:?}"
        );
        send(&mut e, [0x80, 9, 0]);
        assert_eq!(on(&e, play).len(), 5);
        // Taking one away leaves the others.
        e.edit(|m| m.bindings.retain(|b| b.trigger != note(2)));
        assert_eq!(on(&e, play), [note(1), note(3), note(4), note(1)]);
        assert_eq!(tap(&mut e, 0x90, 2), []);
        assert_eq!(tap(&mut e, 0x90, 3), act(Action::Play { deck: 0 }));
        // Learn puts one in place of them all.
        add(&mut e, play, false, 5);
        assert_eq!(on(&e, play), [note(5)]);
        assert_eq!(on(&e, Target::Cue { deck: 1 }), [note(4)]);
    }

    #[test]
    fn a_control_taken_away_is_forgotten() {
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let (tempo, volume) = (Target::Tempo { deck: 0 }, Target::Volume { deck: 1 });
        e.mapping.bind(Trigger::cc(3, 0x14), tempo);
        e.mapping.bind(Trigger::cc(3, 0x15), volume);
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        room.decks[1].volume = 0.5;
        play(&mut e, &mut room, &mut t, 5, &fader(0, 0, CENTRE, 4096, 3));
        let first = e.hardware_tempo(0);
        play(&mut e, &mut room, &mut t, 5, &[[0xB3, 0x14, 3]]);
        play(&mut e, &mut room, &mut t, 5, &[[0xB3, 0x15, 3]]);
        assert_ne!(e.hardware_tempo(0), first);
        assert_eq!(e.waiting_for_pickup(), [volume]);
        e.edit(|m| {
            m.bindings
                .retain(|b| b.trigger.number < 0x14 || b.trigger.channel != 3)
        });
        assert_eq!(e.hardware_tempo(0), first, "the fader that's left");
        assert_eq!(e.waiting_for_pickup(), []);
    }

    #[test]
    fn upgrades_keep_the_controls_the_dj_added() {
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        let play = Target::Play { deck: 0 };
        // An FLX6 mapping from before effects, with a second PLAY, a spare
        // message of the strip as a third, and PLAY's own button gone.
        let mut saved = preset.clone();
        saved.preset_version = 12;
        saved.bindings.retain(|b| b.target.part() != Part::Fx);
        saved
            .bindings
            .retain(|b| b.target != Target::Sync { deck: 1 });
        saved.bind(Trigger::note(0, 0x7A), play);
        saved.bind(Trigger::note(4, 0x47), play);
        let mut up = saved.clone();
        assert!(up.upgrade_from(&preset) > 0);
        let of = |m: &Mapping, target| m.bound(target).map(|b| b.trigger).collect::<Vec<_>>();
        assert_eq!(
            of(&up, play),
            [
                Trigger::note(0, 0x0B),
                Trigger::note(0, 0x7A),
                Trigger::note(4, 0x47)
            ]
        );
        assert_eq!(of(&up, Target::FxOn { unit: 0, slot: 0 }), [], "in use");
        assert_eq!(of(&up, Target::FxOn { unit: 0, slot: 1 }).len(), 1);
        for b in &saved.bindings {
            assert!(up.bindings.contains(b), "{}", b.label());
        }
        // What the DJ takes away from here on stays away.
        up.bindings.retain(|b| b.trigger != Trigger::note(0, 0x0B));
        let json = serde_json::to_string(&up).unwrap();
        let mut again: Mapping = serde_json::from_str(&json).unwrap();
        assert_eq!(again.upgrade_from(&preset), 0);
        assert!(!again.adopt(&preset));
        assert_eq!(again, up);

        // An SC Live 4 mapping from before decks C and D, with a second
        // PLAY and a second volume: the PLAY takes turns as the first does.
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let mut saved = sc_live_4_preset_13();
        let added = Trigger::note(4, 0x60);
        saved.bind(added, play);
        saved.bind(Trigger::cc(6, 0x20), Target::Volume { deck: 0 });
        assert!(saved.upgrade_from(&preset) > 0);
        assert_eq!(of(&saved, play), [Trigger::note(4, 0x0A), added]);
        assert_eq!(of(&saved, Target::Play { deck: 2 }).len(), 2);
        assert_eq!(of(&saved, Target::Volume { deck: 0 }).len(), 2);
        let mut e = MidiEngine::new(saved, 0.08);
        assert_eq!(tap(&mut e, 0x94, 0x60), act(Action::Play { deck: 0 }));
        tap(&mut e, 0x94, 0x1F);
        assert_eq!(tap(&mut e, 0x94, 0x60), act(Action::Play { deck: 2 }));

        // One that becomes the preset: an added control, one added with
        // SHIFT held and a pad added in another pad mode are all kept.
        let mut made: Mapping = serde_json::from_str(SC_LIVE_4_FILE).unwrap();
        made.bind(added, play);
        made.bind(Trigger::note(4, 0x0A), play).shift = true;
        let pad = Trigger::note(5, 0x0F);
        made.bind(pad, Target::HotCue { deck: 1, slot: 0 }).mode = Some(PadMode::Rolls);
        assert!(made.adopt(&preset));
        let has = |t, shift, mode| {
            made.bindings
                .iter()
                .any(|b| (b.trigger, b.shift, b.mode) == (t, shift, mode) && b.layered)
        };
        assert!(has(added, false, None));
        assert!(has(Trigger::note(4, 0x0A), true, None));
        assert!(has(Trigger::note(4, 0x0A), false, None));
        assert!(has(pad, false, Some(PadMode::Rolls)));
    }

    #[test]
    fn several_controls_are_saved_as_before() {
        let mut m = Mapping::empty("test");
        m.bind(Trigger::note(0, 1), Target::Play { deck: 0 });
        m.bind(Trigger::note(0, 2), Target::Play { deck: 0 });
        m.bind(Trigger::cc(0, 3), Target::Jog { deck: 0 }).invert = true;
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(serde_json::from_value::<Mapping>(json.clone()).unwrap(), m);
        // Only what every version of Tandem has known a binding to be.
        for b in json["bindings"].as_array().unwrap() {
            let keys: Vec<&String> = b.as_object().unwrap().keys().collect();
            assert_eq!(keys, ["invert", "rel", "target", "trigger"]);
        }
    }

    #[test]
    fn resetting_one_control_puts_the_presets_back() {
        // An SC Live 4 with its jog wheel learned again, on the CC it was
        // on, counting wrong; and calibrated.
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let mut e = MidiEngine::new(preset.clone(), 0.08);
        e.mapping.jog_ticks_per_rev = Some(1012.0);
        e.mapping.scratch_sensitivity = 1.5;
        let target = Target::Jog { deck: 0 };
        e.mapping.bindings.retain(|b| b.target != target);
        e.mapping.bind(Trigger::cc(4, 0x36), target).layered = true;
        assert!(e.mapping.differs(target, &preset));
        let others: Vec<Target> = Target::all();
        let others: Vec<&Target> = others.iter().filter(|t| **t != target).collect();
        assert!(others.iter().all(|t| !e.mapping.differs(**t, &preset)));
        let (mut room, mut t) = (RoomState::default(), 1_000_000);
        room.decks[0].track = Some(crate::model::TrackId([1; 32]));
        room.decks[0].duration = 100.0;
        // One tick forwards went 63 back.
        play(&mut e, &mut room, &mut t, 5, &[[0xB4, 0x36, 1]]);
        assert!(matches!(
            e.flush(None)[..],
            [Action::Nudge { deck: 0, delta }] if delta < 0.0
        ));
        e.edit(|m| m.reset_target(target, &preset));
        assert!(!e.mapping.differs(target, &preset));
        assert_eq!(lacks(&preset, &e.mapping), [] as [String; 0]);
        assert_eq!(lacks(&e.mapping, &preset), [] as [String; 0]);
        assert_eq!(e.mapping.jog_ticks_per_rev, Some(1012.0));
        assert_eq!(e.mapping.scratch_sensitivity, 1.5);
        play(&mut e, &mut room, &mut t, 5, &[[0xB4, 0x36, 1]]);
        assert!(matches!(
            e.flush(None)[..],
            [Action::Nudge { deck: 0, delta }] if delta > 0.0
        ));

        // Its every part counts as different: the control itself, invert,
        // the style, SHIFT, the pad mode, the light and taking turns.
        let jog = preset.binding_for(target).unwrap().clone();
        let pad = Target::HotCue { deck: 0, slot: 0 };
        let pad = preset.binding_for(pad).unwrap().clone();
        let other = Trigger::cc(9, 9);
        let changed = [
            (
                Binding {
                    trigger: other,
                    ..jog.clone()
                },
                &jog,
            ),
            (
                Binding {
                    invert: true,
                    ..jog.clone()
                },
                &jog,
            ),
            (
                Binding {
                    rel: RelMode::Offset64,
                    ..jog.clone()
                },
                &jog,
            ),
            (
                Binding {
                    shift: true,
                    ..jog.clone()
                },
                &jog,
            ),
            (
                Binding {
                    layered: false,
                    ..jog.clone()
                },
                &jog,
            ),
            (
                Binding {
                    mode: None,
                    ..pad.clone()
                },
                &pad,
            ),
            (
                Binding {
                    light: None,
                    ..pad.clone()
                },
                &pad,
            ),
        ];
        for (b, was) in changed {
            let mut m = preset.clone();
            *m.bindings.iter_mut().find(|x| *x == was).unwrap() = b.clone();
            assert!(m.differs(b.target, &preset), "{b:?}");
            m.reset_target(b.target, &preset);
            assert_eq!(m, preset);
        }

        // Added to, taken away, and something the preset hasn't got.
        let mut m = preset.clone();
        let (cue, back) = (Target::Cue { deck: 1 }, Target::BrowseBack);
        m.bind(Trigger::note(5, 0x60), cue);
        m.bindings.retain(|b| b.target != Target::Crossfader);
        m.bind(Trigger::note(15, 0x40), back);
        let differ = |m: &Mapping| {
            let all = Target::all().into_iter();
            all.filter(|t| m.differs(*t, &preset)).collect::<Vec<_>>()
        };
        assert_eq!(differ(&m), [cue, Target::Crossfader, back]);
        m.reset_target(back, &preset);
        assert_eq!(m.binding_for(back), None);
        m.reset_target(cue, &preset);
        assert_eq!(differ(&m), [Target::Crossfader]);
        m.reset_target(Target::Crossfader, &preset);
        assert_eq!(lacks(&preset, &m), [] as [String; 0]);
        assert_eq!(m.bindings.len(), preset.bindings.len());

        // A control the DJ has on something else does both afterwards, and
        // says so, until that's reset as well.
        let mut m = preset.clone();
        let play = Target::Play { deck: 0 };
        let theirs = preset.binding_for(play).unwrap().clone();
        m.bindings.retain(|b| b.target != play && b.target != cue);
        m.bind(theirs.trigger, cue);
        m.reset_target(play, &preset);
        assert_eq!(m.binding_for(play), Some(&theirs));
        assert_eq!(m.also(&theirs), [cue]);
        m.reset_target(cue, &preset);
        assert_eq!(m.also(&theirs), []);
    }

    #[test]
    fn every_preset_resets_row_by_row_and_no_control_does_two_things() {
        for port in [
            "DDJ-FLX6",
            "DDJ-FLX4",
            "SC LIVE 4",
            "DJControl Inpulse 200 Mk2",
        ] {
            let preset = builtin_preset(port).unwrap();
            // (Two decks that take turns, or a DECK button for both, isn't
            // one control doing two things.)
            for b in &preset.bindings {
                assert_eq!(preset.also(b), [], "{port}: {}", b.label());
            }
            // Everything changed, then reset one target at a time.
            let mut m = preset.clone();
            for b in &mut m.bindings {
                b.trigger.channel = 15 - b.trigger.channel;
                b.invert = !b.invert;
            }
            m.jog_ticks_per_rev = Some(321.0);
            for t in Target::all() {
                assert_eq!(m.differs(t, &preset), preset.binding_for(t).is_some());
                m.reset_target(t, &preset);
                assert!(!m.differs(t, &preset));
            }
            assert_eq!(lacks(&preset, &m), [] as [String; 0]);
            assert_eq!(lacks(&m, &preset), [] as [String; 0]);
            assert_eq!(m.bindings.len(), preset.bindings.len());
            assert_eq!(m.jog_ticks_per_rev, Some(321.0));
        }
    }

    #[test]
    fn the_mapping_screen_lists_every_control_once_group_by_group() {
        let all = Target::all();
        let unique: HashSet<Target> = all.iter().copied().collect();
        assert_eq!(unique.len(), all.len());
        for d in 0..DECKS as u8 {
            for slot in 0..8 {
                assert!(all.contains(&Target::HotCueClear { deck: d, slot }));
            }
        }
        // A group's controls sit together.
        let mut seen = Vec::new();
        for t in &all {
            if seen.last() != Some(&t.group()) {
                assert!(!seen.contains(&t.group()), "{:?} comes back", t.group());
                seen.push(t.group());
            }
        }
        assert_eq!(seen[0], (Part::Shift, None));
        assert_eq!(seen[1], (Part::Jog, Some(0)));
        assert_eq!(Part::Jog.title(Some(2)), "Deck C · Jog wheel");
        assert_eq!(Part::Fx.title(Some(1)), "FX unit 2");
    }

    // ---- Jog wheels: platter, edge, positions, Learn ----

    /// A backspin on a DDJ-FLX6, let go at 116 ms, and the platter turning on
    /// by itself: "ms:number=values" (0x36 the touch sensor, 0x22 the platter
    /// under a hand, 0x21 without one).
    const FLX6_RELEASE: &str = "
        0:36=7F 0:22=3E3F 2:22=3F3F 4:22=3E3F 6:22=3E3F 8:22=3F3E 10:22=3F3F 12:22=3E3F
        14:22=3E3F 16:22=3E3F 18:22=3E3F 20:22=3E3E 22:22=3E3E 24:22=3E3E 26:22=3E3D 28:22=3E3D
        30:22=3D3E 32:22=3C3D 34:22=3D3C 36:22=3C3D 38:22=3B3C 40:22=3C3B 42:22=3B3B 44:22=3B3B
        46:22=3A3A 48:22=3A3A 50:22=393A 52:22=3939 54:22=3839 56:22=3838 58:22=3837 60:22=3837
        62:22=3737 64:22=3736 66:22=3636 68:22=3636 70:22=3536 72:22=3535 74:22=3534 76:22=3534
        78:22=3534 80:22=3434 82:22=3334 84:22=3433 86:22=3333 88:22=3333 90:22=3332 92:22=3332
        94:22=3233 96:22=3231 98:22=3232 100:22=3132 102:22=3231 104:22=3231 106:22=3132
        108:22=3131 110:22=3131 112:22=3131 114:22=3130 116:36=00 116:21=3131 118:21=2B2B
        120:21=2B2B 122:21=2A2B 124:21=2B2B 126:21=2B2B 128:21=2A2B 130:21=2B2A 132:21=2B2B
        134:21=2B2A 136:21=2B2B 138:21=2A2B 140:21=2B2A 142:21=2B2B 144:21=2B2B 146:21=2A2A
        148:21=2B2B 150:21=2A2B 152:21=2A2B 154:21=2A2A 156:21=2B2A 158:21=2B2A 160:21=2A2B
        162:21=2A2A 164:21=2A2A 166:21=2A2A 168:21=2A2A 170:21=2A2A 172:21=2A2A 174:21=2A2A
        176:21=2A2B 178:21=2A2A 180:21=2B2A 182:21=2B2A 184:21=2B2B 186:21=2B2B 188:21=2B2B
        190:21=2C2B 192:21=2C2B 194:21=2C2C 196:21=2C2C 198:21=2C2C 200:21=2D";

    /// What it says, on deck A's channel.
    fn flx6_release() -> Vec<(i64, [u8; 3])> {
        FLX6_RELEASE
            .split_whitespace()
            .flat_map(|w| {
                let (ms, rest) = w.split_once(':').unwrap();
                let (number, values) = rest.split_once('=').unwrap();
                let hex = |s: &str| u8::from_str_radix(s, 16).unwrap();
                let (t, number) = (ms.parse::<i64>().unwrap() * 1_000, hex(number));
                let status = if number == 0x36 { 0x90 } else { 0xB0 };
                (0..values.len() / 2)
                    .map(move |i| (t, [status, number, hex(&values[i * 2..i * 2 + 2])]))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// A room with a track on every deck.
    fn jog_room(playing: bool) -> RoomState {
        let mut room = RoomState::default();
        for (d, deck) in room.decks.iter_mut().enumerate() {
            deck.track = Some(crate::model::TrackId([d as u8 + 1; 32]));
            deck.duration = 600.0;
            deck.playing = playing;
        }
        room
    }

    /// What the messages do, with the controller thread ticking every 5 ms
    /// (and for `after` us more): every action, when, with a hold reaching
    /// the room at once.
    fn jogged(
        e: &mut MidiEngine,
        room: &mut RoomState,
        msgs: &[(i64, [u8; 3])],
        after: i64,
    ) -> Vec<(i64, Action)> {
        let local = LocalParams::default();
        let mut out: Vec<(i64, Action)> = Vec::new();
        let mut next = msgs[0].0;
        let did = |a: Action, t: i64, room: &mut RoomState, out: &mut Vec<(i64, Action)>| {
            if let Action::JogTouch { deck, down, .. } = a {
                room.decks[deck as usize].scratching = down;
            }
            out.push((t, a));
        };
        let end = msgs.last().unwrap().0 + after;
        let mut i = 0;
        while i < msgs.len() || next <= end {
            if i < msgs.len() && msgs[i].0 < next {
                let (t, m) = msgs[i];
                for o in e.handle_at(&m, t, room, &local) {
                    if let MidiOut::Action(a) = o {
                        did(a, t, room, &mut out);
                    }
                }
                i += 1;
                continue;
            }
            let held = e.let_go_still(next);
            let moved = e.flush((next % 25_000 == 0).then_some(0.025));
            for a in held.into_iter().chain(moved) {
                did(a, next, room, &mut out);
            }
            next += 5_000;
        }
        out
    }

    /// The last release among these, and how fast.
    fn spin_of(acts: &[(i64, Action)]) -> Option<(i64, f32)> {
        acts.iter().rev().find_map(|(t, a)| match a {
            Action::JogTouch {
                down: false, spin, ..
            } => Some((*t, *spin)),
            _ => None,
        })
    }

    fn moved(acts: &[(i64, Action)]) -> f64 {
        acts.iter()
            .map(|(_, a)| match a {
                Action::Nudge { delta, .. } => *delta,
                _ => 0.0,
            })
            .sum()
    }

    fn bend_peak(acts: &[(i64, Action)]) -> f64 {
        acts.iter()
            .map(|(_, a)| match a {
                Action::Bend { bend, .. } => *bend,
                _ => 0.0,
            })
            .fold(0.0, |a, x| if x.abs() > a.abs() { x } else { a })
    }

    /// `n` messages of one control change, `every` us apart from `t`.
    fn ccs(t: i64, every: i64, ch: u8, cc: u8, values: &[u8]) -> Vec<(i64, [u8; 3])> {
        values
            .iter()
            .enumerate()
            .map(|(i, &v)| (t + i as i64 * every, [0xB0 | ch, cc, v]))
            .collect()
    }

    /// The FLX6's jog wheel does what it did when its platter and edge were
    /// one target. (The whole 25-minute recording this is from was replayed
    /// through both as well, on playing and paused decks, vinyl mode on and
    /// off: the actions were the same, bit for bit.)
    #[test]
    fn the_flx6s_jog_does_what_it_did_before_it_was_split() {
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        assert!(preset
            .bindings
            .iter()
            .all(|b| !matches!(b.target, Target::Jog { .. })));
        for (playing, vinyl) in [(true, true), (false, true), (true, false), (false, false)] {
            let run = |mut m: Mapping| {
                m.vinyl = vinyl;
                m.jog_ticks_per_rev = Some(6387.0);
                let mut e = MidiEngine::new(m, 0.08);
                let mut msgs = flx6_release();
                // Then the edge, once the platter has been still.
                msgs.extend(ccs(400_000, 2_000, 0, 0x21, &[66; 60]));
                // And a slow turn with a hand on top, vinyl mode off on the
                // controller.
                msgs.push((900_000, [0x90, 0x36, 0x7F]));
                msgs.extend(ccs(901_000, 2_000, 0, 0x23, &[65; 60]));
                msgs.push((1_200_000, [0x90, 0x36, 0x00]));
                jogged(&mut e, &mut jog_room(playing), &msgs, 300_000)
            };
            let (was, is) = (run(preset_13("DDJ-FLX6")), run(preset.clone()));
            assert!(is.len() > 20, "{}", is.len());
            assert_eq!(is, was, "playing {playing}, vinyl {vinyl}");
        }
    }

    /// Deck A: touch on note 0x21, platter on CC 0x22, edge on CC 0x23, both
    /// counting 1 and 127, 1000 ticks a turn.
    fn split(touch: bool) -> MidiEngine {
        let mut m = Mapping::empty("test");
        if touch {
            m.bind(Trigger::note(0, 0x21), Target::JogTouch { deck: 0 });
        }
        m.bind(Trigger::cc(0, 0x22), Target::JogPlatter { deck: 0 })
            .rel = RelMode::TwosComplement;
        m.bind(Trigger::cc(0, 0x23), Target::JogEdge { deck: 0 })
            .rel = RelMode::TwosComplement;
        m.jog_ticks_per_rev = Some(1000.0);
        MidiEngine::new(m, 0.08)
    }

    #[test]
    fn the_edge_never_scratches() {
        // Playing, a hand on top (a metal edge sets the sensor off): it
        // bends, and the record stays where it is.
        for touched in [false, true] {
            let mut e = split(true);
            let mut room = jog_room(true);
            let mut msgs = Vec::new();
            if touched {
                msgs.push((0, [0x90, 0x21, 0x7F]));
            }
            msgs.extend(ccs(10_000, 4_000, 0, 0x23, &[1; 100]));
            let acts = jogged(&mut e, &mut room, &msgs, 0);
            assert_eq!(moved(&acts), 0.0, "touched {touched}");
            assert!(bend_peak(&acts) > 0.01, "touched {touched}: {acts:?}");
            // Paused, it searches.
            let mut e = split(true);
            let mut room = jog_room(false);
            let acts = jogged(&mut e, &mut room, &msgs, 10_000);
            assert!((moved(&acts) - 0.18).abs() < 1e-9, "{}", moved(&acts));
            assert_eq!(bend_peak(&acts), 0.0);
            // Nor does it count as the hand's speed.
            let acts = jogged(&mut e, &mut room, &[(420_000, [0x90, 0x21, 0])], 0);
            assert!(spin_of(&acts).is_none_or(|(_, spin)| spin == 0.0));
        }
    }

    #[test]
    fn a_platter_with_a_touch_sensor_scratches_while_its_touched() {
        for playing in [true, false] {
            let mut e = split(true);
            let mut room = jog_room(playing);
            let mut msgs = vec![(0, [0x90, 0x21, 0x7F])];
            msgs.extend(ccs(1_000, 2_000, 0, 0x22, &[2; 50]));
            msgs.push((101_000, [0x90, 0x21, 0]));
            let acts = jogged(&mut e, &mut room, &msgs, 0);
            assert!((moved(&acts) - 0.18).abs() < 1e-9);
            let (_, spin) = spin_of(&acts).unwrap();
            assert!((spin - 1.8).abs() < 0.2, "{spin}");
            // Untouched, it's as one message for both was: nothing holds the
            // record.
            let acts = jogged(
                &mut e,
                &mut room,
                &ccs(400_000, 2_000, 0, 0x22, &[2; 50]),
                400_000,
            );
            assert!(!acts
                .iter()
                .any(|(_, a)| matches!(a, Action::JogTouch { .. })));
            assert_eq!(moved(&acts) != 0.0, !playing);
        }
    }

    #[test]
    fn a_platter_without_a_touch_sensor_holds_while_it_turns() {
        for playing in [true, false] {
            let mut e = split(false);
            let mut room = jog_room(playing);
            // A slow turn and back, with a hand that stops in between for
            // less than it takes to be let go.
            let mut msgs = ccs(0, 4_000, 0, 0x22, &[1; 40]);
            msgs.extend(ccs(240_000, 4_000, 0, 0x22, &[127; 36]));
            // It slows down before it stops.
            for (i, t) in [390, 400, 415, 440].into_iter().enumerate() {
                msgs.push((t * 1_000 + i as i64, [0xB0, 0x22, 127]));
            }
            let acts = jogged(&mut e, &mut room, &msgs, 90_000);
            assert_eq!(
                acts.first().unwrap().1,
                Action::JogTouch {
                    deck: 0,
                    down: true,
                    spin: 0.0
                }
            );
            let holds = |acts: &[(i64, Action)]| {
                acts.iter()
                    .filter(|(_, a)| matches!(a, Action::JogTouch { .. }))
                    .count()
            };
            assert_eq!(holds(&acts), 1, "{acts:?}");
            // The record went where the hand took it, and back.
            assert!(moved(&acts).abs() < 1e-9);
            assert_eq!(bend_peak(&acts), 0.0);
            assert!(room.decks[0].scratching);
            // Still for a moment: let go, without a spin worth the name.
            let acts = jogged(&mut e, &mut room, &[(531_000, [0xB0, 0x7F, 0])], 50_000);
            let (_, spin) = spin_of(&acts).unwrap();
            assert!(spin.abs() < 0.2, "{spin}");
            assert!(!room.decks[0].scratching);
            // And held again by the next turn.
            let acts = jogged(
                &mut e,
                &mut room,
                &ccs(600_000, 4_000, 0, 0x22, &[1; 10]),
                0,
            );
            assert_eq!(holds(&acts), 1);
            assert!(room.decks[0].scratching);
        }
    }

    /// The recorded backspin again, on a mapping with no touch sensor: the
    /// platter's message stops as the hand leaves it, so the record spins on
    /// as it does with one.
    #[test]
    fn a_platter_without_a_touch_sensor_spins_on_when_its_let_go() {
        let run = |touch: bool, edge: bool| {
            let mut m = builtin_preset("DDJ-FLX6").unwrap();
            m.jog_ticks_per_rev = Some(6387.0);
            if !touch {
                m.bindings
                    .retain(|b| !matches!(b.target, Target::JogTouch { .. }));
            }
            if !edge {
                m.bindings
                    .retain(|b| !matches!(b.target, Target::JogEdge { .. }));
            }
            let mut e = MidiEngine::new(m, 0.08);
            let mut room = jog_room(true);
            let acts = jogged(&mut e, &mut room, &flx6_release(), 400_000);
            assert!(!room.decks[0].scratching);
            // However it was let go of, the platter turning on by itself
            // neither bends nor scratches.
            assert_eq!(bend_peak(&acts), 0.0, "touch {touch}, edge {edge}");
            (spin_of(&acts).unwrap(), moved(&acts))
        };
        let ((t, spin), far) = run(true, true);
        assert!((t, spin < -3.5) == (116_000, true), "{t} {spin}");
        // The edge's message says the hand has left.
        let ((t2, spin2), far2) = run(false, true);
        assert_eq!(t2, 116_000);
        assert!((spin - spin2).abs() < 0.3, "{spin} {spin2}");
        assert!((far - far2).abs() < 1e-9);
        // With nothing to say so, being still does.
        let ((t3, spin3), far3) = run(false, false);
        assert!((214_000..=220_000).contains(&t3), "{t3}");
        assert!((spin - spin3).abs() < 0.3, "{spin} {spin3}");
        assert!((far - far3).abs() < 1e-9);
    }

    #[test]
    fn a_platter_without_a_touch_sensor_and_everything_else() {
        // Vinyl mode off: it bends and searches.
        for playing in [true, false] {
            let mut e = split(false);
            e.set_vinyl_all(false);
            let acts = jogged(
                &mut e,
                &mut jog_room(playing),
                &ccs(0, 4_000, 0, 0x22, &[1; 100]),
                10_000,
            );
            assert!(!acts
                .iter()
                .any(|(_, a)| matches!(a, Action::JogTouch { .. })));
            assert_eq!(bend_peak(&acts) > 0.0, playing);
            assert_eq!(moved(&acts) > 0.0, !playing);
        }
        // No track: nothing to hold.
        let mut e = split(false);
        let mut room = jog_room(false);
        room.decks[0].track = None;
        let acts = jogged(&mut e, &mut room, &ccs(0, 4_000, 0, 0x22, &[1; 10]), 0);
        assert!(!acts
            .iter()
            .any(|(_, a)| matches!(a, Action::JogTouch { .. })));
        // A check opening lets go of it.
        let mut e = split(false);
        let mut room = jog_room(true);
        jogged(&mut e, &mut room, &ccs(0, 4_000, 0, 0x22, &[1; 10]), 0);
        assert!(room.decks[0].scratching);
        let out = e.let_go(&room);
        assert!(
            out.iter().any(|o| matches!(
                o,
                MidiOut::Action(Action::JogTouch {
                    deck: 0,
                    down: false,
                    ..
                })
            )),
            "{out:?}"
        );
        assert!(e.let_go_still(10_000_000).is_empty());
        // Another DJ's hand on the record: turning moves it, and doesn't
        // take it over.
        let mut e = split(false);
        let mut room = jog_room(true);
        room.decks[0].scratching = true;
        let acts = jogged(
            &mut e,
            &mut room,
            &ccs(0, 4_000, 0, 0x22, &[1; 10]),
            400_000,
        );
        assert!(acts
            .iter()
            .all(|(_, a)| !matches!(a, Action::JogTouch { .. })));
        assert!(moved(&acts) > 0.0);
    }

    #[test]
    fn one_message_bound_to_the_platter_and_the_edge_moves_the_deck_once() {
        let mut m = Mapping::empty("test");
        m.bind(Trigger::note(0, 0x21), Target::JogTouch { deck: 0 });
        for target in [Target::JogPlatter { deck: 0 }, Target::JogEdge { deck: 0 }] {
            m.bind(Trigger::cc(0, 0x22), target).rel = RelMode::TwosComplement;
        }
        m.jog_ticks_per_rev = Some(1000.0);
        let mut e = MidiEngine::new(m, 0.08);
        let mut room = jog_room(true);
        let mut msgs = vec![(0, [0x90, 0x21, 0x7F])];
        msgs.extend(ccs(1_000, 4_000, 0, 0x22, &[1; 100]));
        let acts = jogged(&mut e, &mut room, &msgs, 10_000);
        assert!((moved(&acts) - 0.18).abs() < 1e-9);
        assert_eq!(bend_peak(&acts), 0.0);
    }

    /// A 14-bit position from `from`, moving by `step` every 4 ms.
    fn position14(
        t: i64,
        ch: u8,
        (coarse, fine): (u8, u8),
        from: i32,
        step: i32,
        n: i32,
    ) -> Vec<(i64, [u8; 3])> {
        (0..n)
            .flat_map(|i| {
                let at = (from + step * i).rem_euclid(1 << 14);
                let t = t + i as i64 * 4_000;
                [
                    (t, [0xB0 | ch, coarse, (at >> 7) as u8]),
                    (t + 300, [0xB0 | ch, fine, (at & 0x7F) as u8]),
                ]
            })
            .collect()
    }

    /// The SC Live 4 as Mixxx's mapping has it: a touch sensor, and the
    /// wheel's position in 14 bits on CCs 0x11 and 0x31.
    #[test]
    fn a_wheel_that_says_where_it_is() {
        for (from, step) in [(3000, 2), (3000, -2), ((1 << 14) - 50, 2), (50, -2)] {
            let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08);
            let mut room = jog_room(true);
            let want = step as f64 * 100.0 / 1000.0 * SECONDS_PER_TURN;
            // Its first message only says where it is: here, a moment before
            // it's touched.
            let mut msgs = position14(0, 4, (0x11, 0x31), from, step, 1);
            msgs.push((5_000, [0x94, 0x21, 0x7F]));
            msgs.extend(position14(10_000, 4, (0x11, 0x31), from + step, step, 100));
            msgs.push((411_000, [0x94, 0x21, 0]));
            let acts = jogged(&mut e, &mut room, &msgs, 10_000);
            assert!(
                (moved(&acts) - want).abs() < 1e-9,
                "from {from} by {step}: {} vs {want}",
                moved(&acts)
            );
            let (_, spin) = spin_of(&acts).unwrap();
            assert!((spin - step as f32 * 0.45).abs() < 0.2, "{spin}");
            // Untouched, it nudges; and on deck C, after DECK, it's deck C's.
            let at = from + 101 * step;
            let acts = jogged(
                &mut e,
                &mut room,
                &position14(900_000, 4, (0x11, 0x31), at, step, 50),
                0,
            );
            assert_eq!(moved(&acts), 0.0);
            assert_eq!(bend_peak(&acts).signum(), step.signum() as f64);
            let mut msgs = vec![(1_800_000, [0x94, 0x1F, 0x7F])];
            let at = at + 50 * step;
            msgs.extend(position14(1_900_000, 4, (0x11, 0x31), at, step, 50));
            let acts = jogged(&mut e, &mut room, &msgs, 0);
            assert!(acts
                .iter()
                .all(|(_, a)| matches!(a, Action::Bend { deck: 0 | 2, .. })));
            assert!(acts
                .iter()
                .any(|(_, a)| matches!(a, Action::Bend { deck: 2, bend } if bend.signum() == step.signum() as f64)));
        }
    }

    #[test]
    fn a_jog_wheel_that_counts_and_says_where_it_is_moves_the_deck_once() {
        let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08);
        let mut room = jog_room(true);
        room.decks[0].scratching = true;
        let mut msgs = position14(0, 4, (0x11, 0x31), 3000, 2, 101);
        for i in 0..101 {
            msgs.push((i * 4_000 + 600, [0xB4, 0x36, 2]));
        }
        msgs.sort_by_key(|m| m.0);
        let acts = jogged(&mut e, &mut room, &msgs, 10_000);
        let want = 200.0 / 1000.0 * SECONDS_PER_TURN;
        assert!((moved(&acts) - want).abs() < 1e-9, "{}", moved(&acts));
        // On its own, the one that counts does.
        let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08);
        let acts = jogged(
            &mut e,
            &mut room,
            &ccs(0, 4_000, 4, 0x36, &[2; 100]),
            10_000,
        );
        assert!((moved(&acts) - want).abs() < 1e-9, "{}", moved(&acts));
    }

    #[test]
    fn a_position_never_jumps_over_what_wasnt_heard() {
        let mut m = Mapping::empty("test");
        m.bind(Trigger::cc(0, 0x37), Target::Jog { deck: 0 }).rel =
            RelMode::Absolute14 { fine: 0x4D };
        m.bind(Trigger::cc(1, 0x37), Target::Jog { deck: 1 }).rel = RelMode::Absolute;
        m.jog_ticks_per_rev = Some(1000.0);
        let mut e = MidiEngine::new(m, 0.08);
        let mut room = jog_room(false);
        room.decks[0].scratching = true;
        let pair = (0x37, 0x4D);
        jogged(
            &mut e,
            &mut room,
            &position14(0, 0, pair, 100, 1, 10),
            10_000,
        );
        // Half the circle away: it was turned while nobody listened.
        let acts = jogged(
            &mut e,
            &mut room,
            &position14(100_000, 0, pair, 8000, 1, 11),
            10_000,
        );
        assert!((moved(&acts) - 0.018).abs() < 1e-9, "{}", moved(&acts));
        // Nor after a check, or Learn, has had the controller.
        e.let_go(&room);
        let acts = jogged(
            &mut e,
            &mut room,
            &position14(200_000, 0, pair, 8100, 1, 11),
            10_000,
        );
        assert!((moved(&acts) - 0.018).abs() < 1e-9, "{}", moved(&acts));
        // Seven bits: from 120, round past the end, and back.
        let up: Vec<u8> = (120..140).map(|v| (v % 128) as u8).collect();
        let acts = jogged(
            &mut e,
            &mut room,
            &ccs(300_000, 4_000, 1, 0x37, &up),
            10_000,
        );
        assert!(
            (moved(&acts) - 19.0 * 0.0018).abs() < 1e-9,
            "{}",
            moved(&acts)
        );
        let down: Vec<u8> = up.iter().rev().copied().collect();
        let acts = jogged(
            &mut e,
            &mut room,
            &ccs(400_000, 4_000, 1, 0x37, &down),
            10_000,
        );
        assert!(
            (moved(&acts) + 19.0 * 0.0018).abs() < 1e-9,
            "{}",
            moved(&acts)
        );
    }

    /// Learn `target` from these messages: what was learned, and how many
    /// messages it took.
    fn learn(
        e: &mut MidiEngine,
        target: Target,
        msgs: &[(i64, [u8; 3])],
    ) -> Option<(Binding, usize)> {
        let (room, local) = (RoomState::default(), LocalParams::default());
        e.learn = Some(target);
        for (i, (t, m)) in msgs.iter().enumerate() {
            match e.handle_at(m, *t, &room, &local)[..] {
                [] => {}
                [MidiOut::Learned(ref b)] => return Some((b.clone(), i + 1)),
                ref other => panic!("{other:?}"),
            }
        }
        None
    }

    #[test]
    fn learn_finds_out_how_a_wheel_counts_however_its_messages_start() {
        let flick: Vec<u8> = [5, 9, 14, 18, 20, 20, 19, 17, 12, 8, 5, 3, 2, 2]
            .into_iter()
            .chain([1; 12])
            .collect();
        let back: Vec<u8> = flick.iter().map(|v| 128 - v).collect();
        let around: Vec<u8> = flick.iter().map(|v| 64 + v).collect();
        for (values, rel) in [
            (vec![1; 20], RelMode::TwosComplement),
            (vec![127; 20], RelMode::TwosComplement),
            (
                vec![2, 1, 1, 2, 1, 127, 127, 126, 127, 1],
                RelMode::TwosComplement,
            ),
            (flick, RelMode::TwosComplement),
            (back, RelMode::TwosComplement),
            (vec![65; 20], RelMode::Offset64),
            (vec![63; 20], RelMode::Offset64),
            (around, RelMode::Offset64),
        ] {
            for target in [
                Target::Jog { deck: 0 },
                Target::JogPlatter { deck: 0 },
                Target::JogEdge { deck: 0 },
            ] {
                let mut e = engine();
                let (b, n) = learn(&mut e, target, &ccs(0, 8_000, 4, 0x36, &values))
                    .unwrap_or_else(|| panic!("{values:?}"));
                assert_eq!(
                    (b.trigger, b.target, b.rel, b.invert),
                    (Trigger::cc(4, 0x36), target, rel, false),
                    "{values:?}"
                );
                assert!(n >= 8, "{values:?}: after {n}");
                assert_eq!(e.learn, None);
                assert_eq!(e.learn_note(), None);
            }
            // One message is never enough, and Tandem says what it wants.
            let mut e = engine();
            assert_eq!(
                learn(
                    &mut e,
                    Target::Jog { deck: 0 },
                    &ccs(0, 0, 4, 0x36, &values[..1])
                ),
                None
            );
            assert!(
                e.learn_note().unwrap().contains("keep turning"),
                "{:?}",
                e.learn_note()
            );
            assert!(e.mapping.bindings.is_empty());
            // Asked for something else: that's off.
            e.learn = Some(Target::Play { deck: 0 });
            assert_eq!(e.learn_note(), None);
        }
        // The browse knob is learned from one click, as it counts.
        for (v, rel) in [
            (1, RelMode::TwosComplement),
            (127, RelMode::TwosComplement),
            (65, RelMode::Offset64),
            (63, RelMode::Offset64),
        ] {
            let (b, _) = learn(&mut engine(), Target::Browse, &ccs(0, 0, 6, 0x40, &[v])).unwrap();
            assert_eq!(b.rel, rel, "{v}");
        }
    }

    #[test]
    fn learn_never_takes_a_position_for_a_wheel_that_counts() {
        let jog = Target::Jog { deck: 0 };
        let touch = |e: &mut MidiEngine| {
            e.mapping
                .bind(Trigger::note(4, 0x21), Target::JogTouch { deck: 0 });
        };
        for pair in [(0x11, 0x31), (0x37, 0x4D)] {
            for (from, step) in [(1290, 3), (12900, -3), (130, 2), (64 * 128 + 5, 3)] {
                let msgs = position14(0, 4, pair, from, step, 150);
                // It could be a fader: refused, and said.
                let mut e = engine();
                touch(&mut e);
                assert_eq!(learn(&mut e, jog, &msgs), None, "{pair:?} from {from}");
                assert!(
                    e.learn_note().unwrap().contains("says where it is"),
                    "{:?}",
                    e.learn_note()
                );
                // With a hand on top, it's the wheel.
                let mut e = engine();
                touch(&mut e);
                let mut hand = vec![(0, [0x94, 0x21, 0x7F])];
                hand.extend(msgs);
                let (b, _) = learn(&mut e, jog, &hand).expect("with a hand on top");
                assert_eq!(
                    (b.trigger, b.rel),
                    (Trigger::cc(4, pair.0), RelMode::Absolute14 { fine: pair.1 })
                );
            }
        }
        // The coarse half alone, eight messages a step, from anywhere. (Where
        // it would sit on a single tick, nothing can tell it from one.)
        for from in (4..124u8).filter(|f| ![63, 65].contains(f)) {
            let up: Vec<u8> = (0..200).map(|i| (from + i / 8) % 128).collect();
            let mut e = engine();
            match learn(&mut e, jog, &ccs(0, 4_000, 4, 0x37, &up)) {
                None => {}
                Some((b, _)) => assert!(b.rel.is_position(), "from {from}: {b:?}"),
            }
        }
        // Seven bits that come round are a wheel's.
        let round: Vec<u8> = (100..160).map(|v| (v % 128) as u8).collect();
        let (b, _) = learn(&mut engine(), jog, &ccs(0, 8_000, 4, 0x37, &round)).unwrap();
        assert_eq!(b.rel, RelMode::Absolute);
        // A fader the mapping knows isn't one, however it's moved.
        let mut e = engine();
        e.mapping
            .bind(Trigger::cc(4, 0x1F), Target::Tempo { deck: 0 });
        assert_eq!(learn(&mut e, jog, &ccs(0, 8_000, 4, 0x1F, &round)), None);
        assert!(e.learn_note().unwrap().contains("Tempo fader, not a wheel"));
    }

    #[test]
    fn a_jog_wheels_turn_is_never_learned_as_a_button() {
        // Mapped already: refused at once, whichever way it turns.
        for v in [1, 127, 20, 108] {
            let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08);
            for target in [Target::JogTouch { deck: 0 }, Target::Play { deck: 0 }] {
                let before = e.mapping.clone();
                let mut msgs = ccs(0, 4_000, 4, 0x36, &[v; 20]);
                msgs.push((200_000, [0xB4, 0x36, 0]));
                assert_eq!(learn(&mut e, target, &msgs), None);
                assert_eq!(e.mapping, before);
                assert!(e.learn_note().unwrap().contains("not a button"));
            }
        }
        // Not mapped: slow ticks either way, a flick, a position.
        let round: Vec<u8> = (100..160).map(|v| (v % 128) as u8).collect();
        for values in [
            vec![1; 20],
            vec![127; 20],
            vec![108, 112, 118, 121, 125, 127, 127, 127],
            round,
            vec![63; 20],
        ] {
            for every in [2_000, 300_000] {
                let mut e = engine();
                let msgs = ccs(0, every, 4, 0x36, &values);
                assert_eq!(learn(&mut e, Target::JogTouch { deck: 0 }, &msgs), None);
                assert_eq!(learn(&mut e, Target::Cue { deck: 0 }, &msgs), None);
                assert!(e.mapping.bindings.is_empty());
            }
        }
        // A button that does send control changes is learned when it's let
        // go; a touch sensor's note straight away.
        let mut e = engine();
        let press = [(0, [0xB4, 0x40, 127]), (80_000, [0xB4, 0x40, 0])];
        assert_eq!(learn(&mut e, Target::Play { deck: 0 }, &press[..1]), None);
        assert!(e.learn_note().unwrap().contains("let go"));
        let (b, _) = learn(&mut e, Target::Play { deck: 0 }, &press).unwrap();
        assert_eq!(b.trigger, Trigger::cc(4, 0x40));
        let (b, _) = learn(
            &mut e,
            Target::JogTouch { deck: 0 },
            &[(0, [0x94, 0x21, 0x7F])],
        )
        .unwrap();
        assert_eq!(b.trigger, Trigger::note(4, 0x21));
    }

    #[test]
    fn a_platter_and_an_edge_learned_from_one_message_are_one_control() {
        let mut e = engine();
        let turn = ccs(0, 8_000, 4, 0x36, &[1; 8]);
        learn(&mut e, Target::JogPlatter { deck: 0 }, &turn).unwrap();
        let (b, _) = learn(&mut e, Target::JogEdge { deck: 0 }, &turn).unwrap();
        assert_eq!(b.target, Target::Jog { deck: 0 });
        assert_eq!(e.mapping.bindings, [b]);
        // Another message for the edge is the edge's, and the rest stays.
        let edge = ccs(0, 8_000, 4, 0x37, &[65; 8]);
        let (b, _) = learn(&mut e, Target::JogEdge { deck: 0 }, &edge).unwrap();
        assert_eq!(
            (b.target, b.rel),
            (Target::JogEdge { deck: 0 }, RelMode::Offset64)
        );
        assert_eq!(e.mapping.bindings.len(), 2);
        // Learning the one message again leaves one binding on it.
        learn(&mut e, Target::Jog { deck: 0 }, &turn).unwrap();
        assert_eq!(e.mapping.bindings.len(), 2);
        // The other deck on the same control (they take turns) has its own.
        let mut e = MidiEngine::new(builtin_preset("SC LIVE 4").unwrap(), 0.08);
        let (b, _) = learn(&mut e, Target::JogPlatter { deck: 2 }, &turn).unwrap();
        assert_eq!((b.target, b.layered), (Target::Jog { deck: 2 }, true));
        assert!(e
            .mapping
            .bindings
            .iter()
            .any(|b| b.trigger == Trigger::cc(4, 0x36) && b.target == Target::Jog { deck: 0 }));
    }

    /// The SC Live 4's owner (Tandem 0.15.1, 2026-11-24) "tried to rebind
    /// [the] jogwheel but now it only goes one way, and nearly double speed"
    /// the other way: Learn took the wheel to count around 64.
    fn relearned_by_0_15_1(target: Target, trigger: Trigger) -> Mapping {
        let mut m = sc_live_4_preset_13();
        m.jog_ticks_per_rev = Some(1234.0);
        m.bindings.retain(|b| b.target != target);
        m.bind(trigger, target);
        m
    }

    #[test]
    fn a_jog_learned_wrongly_counts_right_again_after_the_upgrade() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let jog = Target::Jog { deck: 0 };
        let mut saved = relearned_by_0_15_1(jog, Trigger::cc(4, 0x36));
        saved.bindings.last_mut().unwrap().invert = true;
        let mut e = MidiEngine::new(saved.clone(), 0.08);
        let turn = |v: u8| ccs(0, 4_000, 4, 0x36, &[v; 250]);
        // As it was: either way speeds up or slows down, as far as it goes.
        let peak = |e: &mut MidiEngine, v| bend_peak(&jogged(e, &mut jog_room(true), &turn(v), 0));
        assert!(peak(&mut e, 1).abs() > 0.4 && peak(&mut e, 127).abs() > 0.4);
        assert!(saved.upgrade_from(&preset) > 0);
        // Encoding back, invert and calibration kept, and deck C the same.
        assert_eq!(saved.ticks_per_rev(), 1234.0);
        for deck in [0, 2] {
            let b = saved
                .bindings
                .iter()
                .find(|b| b.target == Target::Jog { deck } && b.trigger == Trigger::cc(4, 0x36))
                .unwrap();
            assert_eq!(
                (b.rel, b.invert, b.layered),
                (RelMode::TwosComplement, true, true),
                "deck {deck}"
            );
        }
        let mut e = MidiEngine::new(saved, 0.08);
        let (cw, back) = (peak(&mut e, 1), peak(&mut e, 127));
        assert!(cw < 0.0 && back > 0.0 && cw.abs() < 0.05, "{cw} {back}");

        // Learned from the first half of its position instead, if that's what
        // it sends: the position is read as one.
        let mut saved = relearned_by_0_15_1(jog, Trigger::cc(4, 0x11));
        saved.upgrade_from(&preset);
        for deck in [0, 2] {
            assert_eq!(
                saved
                    .bindings
                    .iter()
                    .find(|b| b.target == Target::Jog { deck } && b.trigger == Trigger::cc(4, 0x11))
                    .map(|b| b.rel),
                Some(RelMode::Absolute14 { fine: 0x31 })
            );
        }
        // And from the second half: that one goes.
        let mut saved = relearned_by_0_15_1(jog, Trigger::cc(4, 0x31));
        saved.upgrade_from(&preset);
        assert!(!saved
            .bindings
            .iter()
            .any(|b| b.trigger == Trigger::cc(4, 0x31)));
        assert_eq!(lacks(&preset, &saved), [] as [String; 0]);

        // The touch sensor learned from the turn: it's the sensor's again.
        let mut saved = relearned_by_0_15_1(Target::JogTouch { deck: 0 }, Trigger::cc(4, 0x36));
        saved.upgrade_from(&preset);
        assert_eq!(lacks(&preset, &saved), [] as [String; 0]);
        assert!(!saved
            .bindings
            .iter()
            .any(|b| b.trigger == Trigger::cc(4, 0x36) && !b.target.is_jog_turn()));

        // A wheel learned somewhere else is the DJ's choice.
        let mut saved = relearned_by_0_15_1(jog, Trigger::cc(4, 0x55));
        saved.upgrade_from(&preset);
        let own = |m: &Mapping| {
            m.bindings
                .iter()
                .find(|b| b.trigger == Trigger::cc(4, 0x55) && b.target == jog)
                .map(|b| b.rel)
        };
        assert_eq!(own(&saved), Some(RelMode::Offset64));
        // Once the mapping is of this version, what the DJ sets stays.
        for b in saved.bindings.iter_mut().filter(|b| b.target == jog) {
            b.rel = RelMode::Offset64;
        }
        let now = saved.clone();
        saved.upgrade_from(&preset);
        assert_eq!(saved, now);
    }

    /// Reset to the built-in mapping: a working jog, whichever it sends.
    #[test]
    fn the_sc_live_4s_built_in_jog_works_either_way() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        for (ch, deck) in [(4u8, 0u8), (5, 1)] {
            for v in [1, 127] {
                let mut e = MidiEngine::new(preset.clone(), 0.08);
                let sign = if v == 1 { 1.0 } else { -1.0 };
                let mut room = jog_room(true);
                let acts = jogged(&mut e, &mut room, &ccs(0, 4_000, ch, 0x36, &[v; 250]), 0);
                let bend = bend_peak(&acts);
                assert!(bend * sign > 0.01 && bend.abs() < 0.05, "{bend}");
                // A hand on top: a quarter turn moves the record 0.45 s.
                let mut e = MidiEngine::new(preset.clone(), 0.08);
                let mut msgs = vec![(0, [0x90 | ch, 0x21, 0x7F])];
                msgs.extend(ccs(1_000, 4_000, ch, 0x36, &[v; 250]));
                msgs.push((1_200_000, [0x90 | ch, 0x21, 0x00]));
                let acts = jogged(&mut e, &mut jog_room(true), &msgs, 0);
                assert!(
                    (moved(&acts) - sign * 0.45).abs() < 1e-9,
                    "{}",
                    moved(&acts)
                );
                assert!(acts.iter().any(
                    |(_, a)| matches!(a, Action::JogTouch { deck: d, down: true, .. } if *d == deck)
                ));
            }
        }
    }

    /// Saved FLX6, FLX4 and Inpulse mappings get the platter and the edge.
    #[test]
    fn saved_mappings_gain_the_platter_and_the_edge() {
        for port in ["DDJ-FLX6", "DDJ-FLX4", "DJControl Inpulse 200 Mk2"] {
            let preset = builtin_preset(port).unwrap();
            let mut saved = preset_13(port);
            saved.jog_ticks_per_rev = Some(6387.0);
            let n = preset
                .bindings
                .iter()
                .filter(|b| b.target.is_jog_turn())
                .count();
            assert_eq!(saved.upgrade_from(&preset), n, "{port}");
            assert_eq!(saved.ticks_per_rev(), 6387.0);
            saved.jog_ticks_per_rev = preset.jog_ticks_per_rev;
            assert_eq!(saved, preset, "{port}");
            assert_eq!(saved.upgrade_from(&preset), 0);
        }
        // What the DJ changed stays theirs: their invert, a wheel on another
        // message, a message of the wheel's used for something else.
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        let mut saved = preset_13("DDJ-FLX6");
        for b in &mut saved.bindings {
            match (b.target, b.trigger.number) {
                (Target::Jog { deck: 0 }, _) => b.invert = true,
                (Target::Jog { deck: 1 }, 0x21) => b.trigger.number = 0x55,
                (Target::Jog { deck: 2 }, 0x22) => b.target = Target::Browse,
                _ => {}
            }
        }
        saved.upgrade_from(&preset);
        let find = |m: &Mapping, ch: u8, cc: u8| {
            m.bindings
                .iter()
                .find(|b| b.trigger == Trigger::cc(ch, cc))
                .map(|b| (b.target, b.invert))
        };
        assert_eq!(
            find(&saved, 0, 0x22),
            Some((Target::JogPlatter { deck: 0 }, true))
        );
        assert_eq!(
            find(&saved, 0, 0x21),
            Some((Target::JogEdge { deck: 0 }, true))
        );
        assert_eq!(
            find(&saved, 1, 0x55),
            Some((Target::Jog { deck: 1 }, false))
        );
        assert_eq!(find(&saved, 2, 0x22), Some((Target::Browse, false)));
        assert_eq!(
            find(&saved, 2, 0x21),
            Some((Target::JogEdge { deck: 2 }, false))
        );
    }

    #[test]
    fn jog_targets_and_positions_are_saved_and_named() {
        let mut m = Mapping::empty("test");
        m.bind(Trigger::cc(0, 0x22), Target::JogPlatter { deck: 1 });
        m.bind(Trigger::cc(0, 0x21), Target::JogEdge { deck: 1 })
            .rel = RelMode::Absolute;
        m.bind(Trigger::cc(0, 0x11), Target::Jog { deck: 2 }).rel =
            RelMode::Absolute14 { fine: 0x31 };
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Mapping>(&json).unwrap(), m);
        assert!(json.contains(r#"{"t":"JogPlatter","deck":1}"#), "{json}");
        // A mapping saved before them still reads.
        let old = r#"{"device":"x","bindings":[{"trigger":{"kind":"Cc","channel":0,"number":34},"target":{"t":"Jog","deck":0},"rel":"TwosComplement"}]}"#;
        let m: Mapping = serde_json::from_str(old).unwrap();
        assert_eq!(m.bindings[0].target, Target::Jog { deck: 0 });
        assert_eq!(m.bindings[0].rel, RelMode::TwosComplement);
        assert_eq!(
            [
                Target::JogPlatter { deck: 0 }.label(),
                Target::JogEdge { deck: 0 }.label(),
                Target::Jog { deck: 0 }.label()
            ],
            [
                "Deck A · Jog wheel, platter (scratch)",
                "Deck A · Jog wheel, edge (nudge)",
                "Deck A · Jog wheel, both (touch decides)"
            ]
        );
        // The mapping screen's 1/127 box leaves a position alone.
        assert_eq!(RelMode::Offset64.counting(true), RelMode::TwosComplement);
        assert_eq!(RelMode::TwosComplement.counting(false), RelMode::Offset64);
        let p = RelMode::Absolute14 { fine: 0x31 };
        assert_eq!((p.counting(true), p.counting(false)), (p, p));
        for t in [Target::JogPlatter { deck: 3 }, Target::JogEdge { deck: 3 }] {
            assert_eq!(t.deck(), Some(3));
            assert_eq!(t.with_deck(1).deck(), Some(1));
            assert_eq!((t.part(), t.kind()), (Part::Jog, TargetKind::Relative));
        }
    }

    /// Everything that came with preset 14 at once, on a mapping like the one
    /// an SC Live 4 owner had: DECK learned as Play on deck D, and both jog
    /// wheels learned again, counting the wrong way. It comes out as the
    /// built-in mapping, with nothing left to Reset.
    #[test]
    fn a_relearned_sc_live_4_mapping_comes_out_as_the_preset() {
        let preset = builtin_preset("SC LIVE 4").unwrap();
        let mut saved = sc_live_4_preset_13();
        saved.bind(Trigger::note(4, 0x1F), Target::Play { deck: 3 });
        for (ch, deck) in [(4, 0), (5, 1)] {
            saved.bindings.retain(|b| b.target != Target::Jog { deck });
            saved.bind(Trigger::cc(ch, 0x36), Target::Jog { deck });
        }
        assert!(saved.upgrade_from(&preset) > 0);
        let changed: Vec<String> = Target::all()
            .iter()
            .filter(|t| saved.differs(**t, &preset))
            .map(Target::label)
            .collect();
        assert_eq!(changed, [] as [String; 0]);
        let mut e = MidiEngine::new(saved, 0.08);
        // DECK switches and plays nothing; SHIFT + LOAD ejects the side's deck.
        assert_eq!(tap(&mut e, 0x94, 0x1F), []);
        send(&mut e, [0x94, 0x1C, 0x7F]);
        assert_eq!(tap(&mut e, 0x9F, 0x01), act(Action::Eject { deck: 2 }));
        send(&mut e, [0x94, 0x1C, 0x00]);
        // The left wheel nudges deck C, by as much as it's turned.
        let turn = ccs(0, 4_000, 4, 0x36, &[1; 250]);
        let acts = jogged(&mut e, &mut jog_room(true), &turn, 0);
        assert!(acts.iter().all(|(_, a)| a.deck() == Some(2)));
        let bend = bend_peak(&acts);
        assert!(bend > 0.01 && bend < 0.05, "{bend}");
    }

    /// Adding a wheel waits until it has been read, as Learn does. One that
    /// drives the deck already isn't added twice, and one that drove it some
    /// other way does only the new thing.
    #[test]
    fn add_takes_a_wheel_once_it_has_been_read() {
        let (room, local) = (RoomState::default(), LocalParams::default());
        let mut e = MidiEngine::new(builtin_preset("DDJ-FLX6").unwrap(), 0.08);
        let platter = Target::JogPlatter { deck: 0 };
        let before = e.mapping.bound(platter).count();
        let add = |e: &mut MidiEngine, target: Target, ch: u8, cc: u8| {
            (e.learn, e.learn_adds) = (Some(target), true);
            let turns = ccs(0, 10_000, ch, cc, &[65, 65, 66, 65, 65, 66, 65, 65, 65, 66]);
            let mut out = Vec::new();
            for (n, (t, m)) in turns.iter().enumerate() {
                let o = e.handle_at(m, *t, &room, &local);
                if n == 0 {
                    assert_eq!(o, [], "one message can't tell how it counts");
                    assert!(e.learn_adds);
                }
                out.extend(
                    o.into_iter()
                        .filter(|o| matches!(o, MidiOut::Learned(_) | MidiOut::AlreadyBound(_))),
                );
            }
            assert_eq!((e.learn, e.learn_adds), (None, false));
            out
        };
        // Another wheel: added, and the others stay.
        let out = add(&mut e, platter, 3, 0x1A);
        assert!(matches!(&out[..], [MidiOut::Learned(b)] if b.trigger == Trigger::cc(3, 0x1A)));
        assert_eq!(e.mapping.bound(platter).count(), before + 1);
        // Its own message: it does that already.
        let out = add(&mut e, platter, 0, 0x22);
        assert!(matches!(&out[..], [MidiOut::AlreadyBound(_)]));
        assert_eq!(e.mapping.bound(platter).count(), before + 1);
        // The edge's message for the platter: it's for both now, and not the
        // edge's alone.
        let (edge, both) = (Target::JogEdge { deck: 0 }, Target::Jog { deck: 0 });
        let out = add(&mut e, platter, 0, 0x21);
        assert!(matches!(&out[..], [MidiOut::Learned(b)] if b.target == both));
        assert_eq!(e.mapping.bound(edge).count(), 0);
        assert_eq!(e.mapping.bound(platter).count(), before + 1);
        // Reset puts each back.
        let preset = builtin_preset("DDJ-FLX6").unwrap();
        for t in [platter, edge, both] {
            assert!(e.mapping.differs(t, &preset));
            e.edit(|m| m.reset_target(t, &preset));
            assert!(!e.mapping.differs(t, &preset));
        }
    }
}
