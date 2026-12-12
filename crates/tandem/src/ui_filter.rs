//! The library's filter: the Filter button by the search box, the panel it
//! opens, and the line under the list's heading while a filter is on. What
//! a filter lets through is `tandem_core::filter`; the list itself is worked
//! out in `TandemApp::refresh_filter`.

use crate::ui_decks::AMBER;
use eframe::egui::{self, vec2, Color32, RichText};
use tandem_core::filter::{bpm_text, parse_bpm, Camelot, FilterCounts, KeySet, TrackFilter};

const RED: Color32 = Color32::from_rgb(240, 90, 90);

/// A deck the filter can match: its letter and colour, and what it plays.
pub(crate) struct DeckNow {
    pub letter: char,
    pub color: Color32,
    /// Its BPM at its tempo now.
    pub bpm: Option<f64>,
    /// The key it sounds in now (after key shift, and its tempo with key
    /// lock off): what MATCH KEY matches.
    pub key: Option<i8>,
}

/// The library's filter, and its boxes as typed.
#[derive(Default)]
pub(crate) struct FilterUi {
    /// What the list is filtered by.
    pub on: TrackFilter,
    /// What it hid when the list was last worked out.
    pub counts: FilterCounts,
    min: String,
    max: String,
    keys: String,
    /// What's wrong with the keys as typed, while they're being typed.
    keys_error: Option<String>,
    /// The key clicked last, where a shift-click's range starts.
    anchor: Option<Camelot>,
}

impl FilterUi {
    /// Off: every track shows again.
    pub fn clear(&mut self) {
        let counts = self.counts;
        *self = Self {
            counts,
            ..Self::default()
        };
    }

    /// A key clicked in the panel: in or out of the filter. With shift,
    /// every key from the last one clicked to this one goes in.
    pub fn click_key(&mut self, c: Camelot, shift: bool) {
        match (shift, self.anchor) {
            (true, Some(a)) => self.on.keys = self.on.keys.union(KeySet::between(a, c)),
            _ => self.on.keys.toggle(c),
        }
        self.anchor = Some(c);
        self.keys_error = None;
    }

    /// Tracks that mix with what a deck plays now: within 5% of its BPM,
    /// in a key next to its key on the wheel. Set once; it doesn't follow
    /// the deck after.
    pub fn match_deck(&mut self, d: &DeckNow) {
        let (lo, hi) = d.bpm.map(TrackFilter::near_bpm).unzip();
        self.on.bpm_min = lo;
        self.on.bpm_max = hi;
        self.on.keys = d.key.map(KeySet::compatible).unwrap_or_default();
        self.keys_error = None;
        self.anchor = None;
    }
}

/// "Deck A plays 124.0 BPM in 8A: …", what MIXES WITH sets for it.
fn match_tip(d: &DeckNow) -> String {
    let plays = match (d.bpm, d.key) {
        (Some(b), Some(k)) => format!("{b:.1} BPM in {}", tandem_core::keys::camelot(k)),
        (Some(b), None) => format!("{b:.1} BPM (no key known)"),
        (None, Some(k)) => format!("in {} (no BPM known)", tandem_core::keys::camelot(k)),
        (None, None) => String::new(),
    };
    let f = TrackFilter {
        bpm_min: d.bpm.map(|b| TrackFilter::near_bpm(b).0),
        bpm_max: d.bpm.map(|b| TrackFilter::near_bpm(b).1),
        half_double: false,
        keys: d.key.map(KeySet::compatible).unwrap_or_default(),
    };
    format!(
        "Deck {} plays {plays}. Show the tracks that mix with it: {}. Taken from the deck now; the filter doesn't follow it after.",
        d.letter,
        f.describe()
    )
}

/// The Filter button, lit while a filter is on, and the panel it opens
/// above it.
pub(crate) fn filter_button(ui: &mut egui::Ui, f: &mut FilterUi, decks: &[DeckNow]) {
    let id = ui.make_persistent_id("library filter");
    let on = f.on.is_on();
    let text = RichText::new("Filter");
    let button = if on {
        egui::Button::new(text.strong().color(Color32::BLACK)).fill(AMBER)
    } else {
        egui::Button::new(text)
    };
    let r = ui.add(button).on_hover_text(if on {
        "A filter is on: the line below says what it hides. Click to change it."
    } else {
        "Show only tracks in a BPM range or in some keys. The filter stays on from list to list until you clear it."
    });
    if r.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup::popup_above_or_below_widget(
        ui,
        id,
        &r,
        egui::AboveOrBelow::Above,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| filter_panel(ui, f, decks),
    );
}

/// A BPM box: shows the filter's value unless it's being typed in, and
/// takes what's typed as soon as it's a BPM (red until it is).
fn bpm_box(ui: &mut egui::Ui, text: &mut String, value: &mut Option<f64>, hint: &str) {
    let id = ui.make_persistent_id(("filter bpm", hint));
    if !ui.memory(|m| m.has_focus(id)) {
        *text = value.map(bpm_text).unwrap_or_default();
    }
    let parsed = parse_bpm(text);
    let mut edit = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .desired_width(46.0);
    if parsed.is_err() {
        edit = edit.text_color(RED);
    }
    if ui.add(edit).changed() {
        if let Ok(v) = parse_bpm(text) {
            *value = v;
        }
    }
}

/// What's in the panel the Filter button opens.
pub(crate) fn filter_panel(ui: &mut egui::Ui, f: &mut FilterUi, decks: &[DeckNow]) {
    ui.set_min_width(440.0);
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new("BPM").strong());
        bpm_box(ui, &mut f.min, &mut f.on.bpm_min, "from");
        ui.label("–");
        bpm_box(ui, &mut f.max, &mut f.on.bpm_max, "to");
        ui.checkbox(&mut f.on.half_double, "Half or double time too")
            .on_hover_text("Also show a track whose BPM halved or doubled is in the range: an 87 BPM track in 170 to 176.");
        if f.on.bpm_on() && ui.small_button("✖").on_hover_text("No BPM range").clicked() {
            f.on.bpm_min = None;
            f.on.bpm_max = None;
        }
    });
    ui.label(RichText::new("Key").strong()).on_hover_text(
        "Camelot keys: A minor, B major. Neighbours on the wheel mix well: one number up or down, or the other letter. To type them, separate keys with spaces or commas: 8A; 4-7B is 4B to 7B; 10-12 is both letters; 11-2A goes round past 12. Names work too: Am, F#.",
    );
    let shift = ui.input(|i| i.modifiers.shift);
    for minor in [true, false] {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for num in 1..=12 {
                let c = Camelot::new(num, minor);
                let on = f.on.keys.has(c);
                let text = RichText::new(c.to_string()).size(12.0);
                let button = if on {
                    egui::Button::new(text.strong().color(Color32::BLACK)).fill(AMBER)
                } else {
                    egui::Button::new(text)
                };
                let r = ui
                    .add(button.min_size(vec2(33.0, 20.0)))
                    .on_hover_text(format!(
                    "Click: {} {c}. Shift-click: every key from the last one clicked to this one.",
                    if on { "take out" } else { "add" }
                ));
                if r.clicked() {
                    f.click_key(c, shift);
                }
            }
        });
    }
    ui.horizontal(|ui| {
        let id = ui.make_persistent_id("filter keys");
        if !ui.memory(|m| m.has_focus(id)) {
            f.keys = f.on.keys.to_string();
            f.keys_error = None;
        }
        let r = ui.add(
            egui::TextEdit::singleline(&mut f.keys)
                .id(id)
                .hint_text("or type: 8A, 4-7B, 10-12, Am")
                .desired_width(220.0),
        );
        if r.changed() {
            let typed = f.keys.parse::<KeySet>();
            if let Ok(k) = &typed {
                f.on.keys = *k;
            }
            f.keys_error = typed.err();
        }
        if f.on.keys_on() && ui.small_button("✖").on_hover_text("No keys").clicked() {
            f.on.keys = KeySet::NONE;
            f.anchor = None;
        }
    });
    if let Some(e) = &f.keys_error {
        ui.label(RichText::new(e).small().color(RED));
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Mixes with deck").strong());
        ui.spacing_mut().item_spacing.x = 3.0;
        for d in decks {
            let known = d.bpm.is_some() || d.key.is_some();
            let letter = RichText::new(d.letter.to_string()).strong().color(d.color);
            let r = ui
                .add_enabled(known, egui::Button::new(letter).min_size(vec2(24.0, 0.0)))
                .on_hover_text(match_tip(d))
                .on_disabled_hover_text(format!(
                    "Deck {} has no track with a BPM or key.",
                    d.letter
                ));
            if r.clicked() {
                f.match_deck(d);
            }
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(f.on.is_on(), egui::Button::new("Clear filter"))
            .clicked()
        {
            f.clear();
        }
        ui.label(
            RichText::new("Tracks with no BPM or key yet are hidden by that part of the filter. A crate's own order never changes.")
                .small()
                .weak(),
        );
    });
}

/// The line under the list's heading while a filter is on: what it shows,
/// how many tracks it hides, and a ✖ that clears it. True when that was
/// clicked.
pub(crate) fn filter_line(ui: &mut egui::Ui, f: &TrackFilter, counts: FilterCounts) -> bool {
    ui.horizontal(|ui| {
        ui.label(RichText::new("FILTER ON").small().strong().color(AMBER));
        ui.label(RichText::new(f.describe()).color(AMBER));
        let hides = ui.label(RichText::new(counts.describe()).weak());
        if counts.no_bpm + counts.no_key > 0 {
            hides.on_hover_text(
                "Analyze BPM finds a track's BPM and key. Until a track has one, a BPM range or keys hide it.",
            );
        }
        ui.small_button("✖ Clear filter")
            .on_hover_text("Show every track again")
            .clicked()
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    /// The filter on a screen of its own, a frame at a time: its panel and
    /// line, or (`button`) the Filter button at the bottom as in the
    /// library, with the panel opening above it.
    struct Panel {
        ctx: egui::Context,
        f: FilterUi,
        decks: Vec<DeckNow>,
        button: bool,
        shapes: Vec<egui::epaint::ClippedShape>,
        cleared: usize,
    }

    impl Panel {
        fn new(decks: Vec<DeckNow>) -> Self {
            let mut p = Self {
                ctx: egui::Context::default(),
                f: FilterUi::default(),
                decks,
                button: false,
                shapes: Vec::new(),
                cleared: 0,
            };
            // egui's first frame lays out differently: click on the second.
            p.frame(vec![]);
            p.frame(vec![]);
            p
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.frame_with(events, egui::Modifiers::default());
        }

        fn frame_with(&mut self, events: Vec<egui::Event>, modifiers: egui::Modifiers) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    pos2(0.0, 0.0),
                    vec2(800.0, 500.0),
                )),
                events,
                modifiers,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let out = ctx.run(input, |ctx| {
                if self.button {
                    egui::TopBottomPanel::bottom("library").show(ctx, |ui| {
                        filter_button(ui, &mut self.f, &self.decks);
                    });
                    return;
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    filter_panel(ui, &mut self.f, &self.decks);
                    if self.f.on.is_on() && filter_line(ui, &self.f.on, self.f.counts) {
                        self.f.clear();
                        self.cleared += 1;
                    }
                });
            });
            self.shapes = out.shapes;
        }

        /// Where the text `s` is drawn, the first place if more than one.
        fn find(&self, s: &str) -> Option<egui::Pos2> {
            self.shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == s => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
        }

        /// Whether something is filled with `color`.
        fn lit(&self, color: Color32) -> bool {
            self.shapes.iter().any(|c| match &c.shape {
                egui::Shape::Rect(r) => r.fill == color,
                _ => false,
            })
        }

        fn click_with(&mut self, s: &str, modifiers: egui::Modifiers) {
            let at = self
                .find(s)
                .unwrap_or_else(|| panic!("no \"{s}\" on screen"));
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            };
            self.frame_with(vec![egui::Event::PointerMoved(at)], modifiers);
            self.frame_with(vec![button(true)], modifiers);
            self.frame_with(vec![button(false)], modifiers);
            self.frame(vec![]);
        }

        fn click(&mut self, s: &str) {
            self.click_with(s, egui::Modifiers::default());
        }

        fn click_at(&mut self, at: egui::Pos2) {
            for e in [
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ] {
                self.frame(vec![e]);
            }
            self.frame(vec![]);
        }

        fn shift_click(&mut self, s: &str) {
            self.click_with(s, egui::Modifiers::SHIFT);
        }

        /// Click on `at` (a box's text, or its hint while empty), go to the
        /// end of what's there and type `text`.
        fn type_in(&mut self, at: &str, text: &str) {
            self.click(at);
            self.frame(vec![
                egui::Event::Key {
                    key: egui::Key::End,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                },
                egui::Event::Text(text.into()),
            ]);
            self.frame(vec![]);
        }

        fn keys(&self) -> String {
            self.f.on.keys.to_string()
        }
    }

    fn deck(letter: char, bpm: Option<f64>, key: Option<&str>) -> DeckNow {
        DeckNow {
            letter,
            color: Color32::WHITE,
            bpm,
            key: key.and_then(tandem_core::keys::parse),
        }
    }

    #[test]
    fn keys_are_clicked_in_and_out_and_shift_click_takes_a_range() {
        let mut p = Panel::new(vec![]);
        assert!(!p.f.on.is_on());
        p.click("8A");
        assert_eq!(p.keys(), "8A");
        p.click("9A");
        assert_eq!(p.keys(), "8-9A");
        p.click("8A");
        assert_eq!(p.keys(), "9A", "a second click takes it out");
        // From 4B (clicked last) to 7B.
        p.click("4B");
        p.shift_click("7B");
        assert_eq!(p.keys(), "4-7B 9A");
        // A range from one letter to the other takes both, the short way
        // round the wheel.
        p.click("11A");
        p.shift_click("1B");
        assert_eq!(p.keys(), "4-7B 9A 11-1");
    }

    #[test]
    fn keys_and_bpm_can_be_typed() {
        let mut p = Panel::new(vec![]);
        p.type_in("or type: 8A, 4-7B, 10-12, Am", "4-7A, Em");
        assert_eq!(p.keys(), "4-7A 9A");
        p.type_in("from", "120");
        p.type_in("to", "128,5");
        assert_eq!(p.f.on.bpm_range(), Some((120.0, 128.5)));
        // Not a BPM: the filter keeps the last one.
        p.type_in("120", "x");
        assert_eq!(p.f.on.bpm_min, Some(120.0));
        p.click("Half or double time too");
        assert!(p.f.on.half_double);
        // What's typed that isn't a key is said, and changes nothing.
        p.type_in("4-7A 9A", " 13Z");
        assert_eq!(p.keys(), "4-7A 9A");
        let error = p.f.keys_error.clone().unwrap();
        assert!(error.contains("13Z"), "{error}");
        assert!(p.find(&error).is_some(), "the error is on screen");
    }

    #[test]
    fn mixes_with_deck_takes_the_decks_bpm_and_neighbouring_keys() {
        let mut p = Panel::new(vec![
            deck('A', Some(124.0), Some("Am")),
            deck('B', None, None),
            deck('C', Some(174.0), None),
        ]);
        p.click("A");
        assert_eq!(p.f.on.bpm_range(), Some((118.0, 130.0)));
        assert_eq!(p.keys(), "7-9A 8B");
        // Deck B has nothing to match: its button does nothing.
        p.click("B");
        assert_eq!(p.keys(), "7-9A 8B");
        // Deck C has no key: the keys go, so they don't hide its tracks.
        p.click("C");
        assert_eq!(p.f.on.bpm_range(), Some((165.0, 183.0)));
        assert!(!p.f.on.keys_on());
    }

    #[test]
    fn the_line_says_what_the_filter_hides_and_one_click_clears_it() {
        let mut p = Panel::new(vec![]);
        assert_eq!(p.find("FILTER ON"), None, "no line while it's off");
        p.click("8A");
        p.type_in("from", "120");
        p.f.counts = FilterCounts {
            hidden: 28,
            no_bpm: 5,
            no_key: 2,
        };
        p.frame(vec![]);
        assert!(p.find("FILTER ON").is_some());
        assert!(p.find("120 BPM and up · key 8A").is_some());
        assert!(p
            .find("hides 28 tracks (5 have no BPM yet, 2 no key yet)")
            .is_some());
        p.click("✖ Clear filter");
        assert_eq!(p.cleared, 1);
        assert!(!p.f.on.is_on());
        assert_eq!(p.find("FILTER ON"), None);
        assert!(p.find("from").is_some(), "the BPM box is empty again");
    }

    #[test]
    fn the_filter_button_opens_the_panel_and_lights_up_while_on() {
        let mut p = Panel::new(vec![]);
        p.button = true;
        p.frame(vec![]);
        assert_eq!(p.find("Half or double time too"), None);
        assert!(!p.lit(AMBER));
        p.click("Filter");
        assert!(p.find("Half or double time too").is_some(), "opened");
        let (button, panel) = (p.find("Filter").unwrap(), p.find("8A").unwrap());
        assert!(panel.y < button.y, "above the button, in the window");
        p.click("8A");
        assert!(p.f.on.is_on());
        assert!(p.lit(AMBER), "the button and 8A are lit");
        // A click outside closes it; the filter stays on.
        p.click_at(pos2(700.0, 30.0));
        assert_eq!(p.find("Half or double time too"), None);
        assert!(p.f.on.is_on() && p.lit(AMBER));
    }
}
