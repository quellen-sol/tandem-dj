//! Platform-independent core of Tandem.
//!
//! The big idea (see `docs/DESIGN.md`): every booth runs its own audio engine
//! and plays the whole mix locally. Only small, timestamped control events
//! cross the network. Every machine agrees on one shared clock, so applying
//! the same events at the same timestamps gives the same mix everywhere.
//!
//! * [`time`] / [`clock`] — the shared room clock and how peers agree on it.
//! * [`model`] — decks, mixer and the event [`model::Timeline`]; the room's
//!   state at any moment is a pure function of the events before it.
//! * [`render`] — turns a timeline into audio for one output ("lane"),
//!   including the delayed broadcast lane.
//! * [`fx`] — effects (echo, reverb, phaser) after each deck's fader.
//! * [`sweep`] — sweep FX (echo, noise, wash out) on the filter knobs.
//! * [`meter`] — channel and master level meters, measured by the live lane.
//! * [`record`] — recording the set to a WAV file, a broadcast delay behind
//!   the room like the broadcast lane.
//! * [`spin`] — a record let go mid-spin running on and slowing down.
//! * [`grid`] — beatgrids: markers, bars, and the edits a DJ can make.
//! * [`drop_match`] — the Drop Matcher: when to start a track so two
//!   moments of two tracks play together.
//! * [`net`] / [`files`] — rooms over TCP and track transfer.
//! * [`mapping`] / [`wizard`] / [`deck_check`] / [`jog_check`] — MIDI
//!   controller mappings, the step-by-step setup that writes one, and the
//!   checks that find out what a controller's DECK buttons and jog wheels
//!   send ([`wheel`]: how a jog wheel's messages read).
//! * [`filter`] — the library's filter: a BPM range and Camelot keys.
//! * [`session`] — glue the UI talks to.

pub mod analysis;
pub mod audio;
pub mod clock;
pub mod config;
pub mod deck_check;
pub mod drop_match;
pub mod files;
pub mod filter;
pub mod fx;
pub mod grid;
pub mod jog_check;
pub mod keys;
pub mod library;
pub mod logging;
pub mod mapping;
pub mod meter;
pub mod model;
pub mod net;
pub mod protocol;
pub mod record;
pub mod render;
pub mod selftest;
pub mod serato;
pub mod session;
pub mod spin;
pub mod stretch;
pub mod sweep;
pub mod terms;
pub mod time;
pub mod wheel;
pub mod wizard;

pub use model::{Action, DeckState, Event, RoomState, Timeline, TrackId, DECKS};
