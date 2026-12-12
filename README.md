# Tandem

Back-to-back DJing with friends, from anywhere. Up to four DJs in different places share up to four decks and a mixer, each hears the full mix at full quality in their own booth, and one of you, or another PC, can stream the set.

**Personal, non-commercial use only.** See [TERMS.md](TERMS.md).

> **Status: v0.18.** Windows only. Rooms of up to four DJs, your own crates shared live with the room, four decks, BPM and key detection, beatgrid editing, sync with a master you pick, key lock, loops, level meters, crossfader curves, jog wheels that spin on like Serato, effects, a broadcast view for streams, broadcaster-only booths, a step-by-step setup for any MIDI controller and a ready-made DDJ-FLX6 mapping all work. New in this version and not yet tried on a controller: key sync that keeps a deck in the master's key until you release it (the SC Live 4's KEY LOCK button holds for it), a tempo range for each deck up to ±100% (SHIFT + PITCH BEND on the SC Live 4), and sweep FX on the filter knobs: echo, noise and wash out (the SC Live 4's SWEEP FX buttons). New in v0.17.2, and not yet tried in a room: the Drop Matcher, which works out when to start a track so two drops land together and places the hot cues for it, and hot cues saved with the track. New in v0.17.3, and not yet tried on hardware: a [VINYL](#vinyl-mode) button for each deck, on screen, on the SC Live 4 and on the Inpulse 200 MK2 (the DDJ-FLX6 has none bound yet: Learn one), and the SC Live 4's crossfader assign arrows, whose messages are taken from another program's mapping. New in v0.18.0, and not yet tried on a PC: [recording the set](#recording-the-set) to a WAV file with **● REC**. New in v0.18.1, and not yet tried on a PC: reordering your own crates by hand (drag a track up or down the crate's list). New in v0.18.2, and not yet tried on a PC: a [filter](#library-filter) for the library by BPM range and Camelot keys. New in v0.18.3, and not yet tried on a PC: [hot cues](#hot-cues-and-the-drop-matcher) and [beatgrid edits](#fixing-a-beatgrid) are kept when Serato or a tag editor rewrites a file's tags, when they come with a partner's load, and when a saved file can't be read. Everyone in a room needs v0.17.2 or later (v0.17.2 to v0.18.3 share rooms). There are ready-made Denon SC Live 4 and Hercules DJControl Inpulse 200 MK2 mappings, mostly not yet tried on the hardware. This is still an early version for a few friends (and a broadcaster) to try. See [docs/ROADMAP.md](docs/ROADMAP.md) for what's next and a test plan.

## How it works

Every DJ's laptop runs the whole mix locally. Only small, timestamped control messages ("deck A play at 12:04:31.208") cross the internet, and all the machines agree on one shared clock. The same moves at the same timestamps give the same mix on every laptop.

- **Your own controls are instant.** Your partner's moves reach you about half a round trip late, typically 20–80 ms. With more than two of you, everything goes through the host's PC, so a move between two DJs who both joined takes both of their trips to the host.
- **The broadcast is exact.** The streaming feed runs half a second behind, so every DJ's moves land in it exactly where they happened.
- **Tracks are matched by content.** If your partner loads a track you already have, Tandem finds your copy. If you don't have it, it's copied over for the session and deleted when Tandem closes.

The details are in [docs/DESIGN.md](docs/DESIGN.md).

## Install

1. Download `tandem-windows-x64.zip` from [Releases](../../releases) and unzip it anywhere.
2. Run `tandem.exe`. Windows SmartScreen will warn because the app isn't signed: click **More info → Run anyway**.
3. Enter your DJ name and accept the terms.

To check a PC without opening the app, open a terminal in the folder and run:

```
tandem.exe --self-test
```

The self-test lists your audio and MIDI devices, opens your default output for half a second of silence, and runs a full room test over the network stack, with four DJs and a broadcaster. It ends with `SELF-TEST PASSED`.

## Set up your booth

1. **Music.** In the library, click **Add music folder…**. Serato crates from `Music\_Serato_` (and `X:\_Serato_` on external drives) show up automatically. Tandem only reads them and never writes Serato files.
   - **All Music**, at the top of the library's list, shows every track in your folders, **Shared with me**, your crates and your Serato crates in one list, each track once. Search, sorting and **Analyze BPM** work on it like any other list. It's rescanned each time you pick it, so new files and crate changes show up.
   - **⟳ Resync folders** (under your folders) looks again for songs you've added, changed or removed since Tandem started: in your folders, **Shared with me**, your crates and Serato's. The lists stay on screen while it looks, and the status bar then says how many tracks came and went. **Rescan crates** under the Serato crates does the same.
   - **Your own crates.** Under **MY CRATES**, click **➕ New crate** and name it. Then drag tracks from any list onto the crate, or right-click a track → **Add to crate** (dropping a track on **➕ New crate** starts a crate with it). To save the track on a deck, drag one of its waveforms onto the crate instead (see [Saving a track off a deck](#saving-a-track-off-a-deck)). New tracks go on the end. To change the order, drag a track up or down the crate's list: a green line between two rows shows where it will land. The new order is saved, is the order the browse knob walks, and reaches the room if the crate is shared live. That works only while the list is in the crate's own order: sorted by a column, searched or with the [filter](#library-filter) on, a track can't be moved, and the label by the pointer says why (click the column heading until its arrow goes, clear the search, or clear the filter). Sorting, searching or filtering never changes the crate's own order. Right-click a track in a crate → **Remove from this crate**, and right-click the crate to rename, share or delete it. A crate only lists your files: removing a track or deleting the crate never touches the file. Crates are kept in `%LOCALAPPDATA%\Tandem\data\crates.json`. A file you move or delete afterwards drops out of the crate's list, which then says how many are missing.
   - **Click a column heading** (TITLE, ARTIST, BPM, KEY, TIME) to sort the list by it. Click again to reverse it, and a third time to go back to the list's own order. Keys sort in Camelot order (1A, 1B, 2A…). Tracks with no BPM or key yet go last. Tandem remembers the sort.
   - **Search** looks in titles and artists. Every word has to match, and `|` separates alternatives (`house | garage`). The **✖** at the end of the box, or Escape while you're typing, clears it, and the track you had selected stays selected in the whole list.
   - <a id="library-filter"></a>**Filter** (beside the search box) shows only the tracks in a BPM range or in some keys, in whichever list is on show, together with the search and the sort. In the panel it opens:
     - **BPM** from and to (leave one empty for "170 and up" or "up to 100"). A track counts at the BPM the list shows. **Half or double time too** also lets through a track whose BPM halved or doubled is in the range (an 87 in 170–176).
     - **Key:** click Camelot keys to add or take them out (A is minor, B major). Shift-click takes every key from the last one you clicked to this one. Or type them: `8A`, `4-7B` (4B to 7B), `10-12` (both letters), `11-2A` (round the wheel past 12), `Am`, separated by spaces or commas.
     - **Mixes with deck A** (B, C, D) sets the range to that deck's BPM at its tempo, give or take 5%, and the keys next to the key it sounds in on the Camelot wheel: the same, one step either way, and its relative major or minor. It's taken when you click; the filter doesn't follow the deck afterwards.
     - While a filter is on, the **Filter** button is lit and a **FILTER ON** line under the list's name says what it is and how many tracks it hides. A BPM range hides tracks with no BPM yet and keys hide tracks with no key yet; the line says how many (**Analyze BPM** finds both). **✖ Clear filter** shows every track again.
     - The filter stays on as you go from list to list, until you clear it, and Tandem starts without one. The browse knob moves through the tracks shown. Filtering never changes a crate's order, and a crate can't be reordered by hand while the filter is on.
2. **Audio.** Open **Settings → Audio**.
   - **Speakers (master):** your controller's sound card, channels 1/2.
   - **Headphones (cue):** the same device, channels 3/4. Most controllers expose four channels. If the master plays through a Pioneer DDJ-FLX6, DDJ-FLX4 or DDJ-400, leaving this on **Auto** sends the headphones to its jack.
   - Use the **🎧 CUE** buttons on the mixer to send a deck to your headphones, and **phones: cue ↔ master** to blend. Those Pioneer controllers blend cue and master themselves: their **HEADPHONES MIX** knob and **MASTER CUE** button do it, and the slider on screen is greyed out.
   - Pressing CUE with no headphone output set up shows a reminder in the status bar.
3. **Controller.** Close Serato, rekordbox and any other DJ app, because only one app can use the controller at a time. Then open **Settings → Controller** and pick your controller.
   - **Pioneer DDJ-FLX6, DDJ-FLX4 and DDJ-400 map themselves.** Everything on the deck and mixer sections works straight away, including the pads, jog wheels, SYNC, the FLX6's **MASTER** buttons (on a DDJ-400, hold **BEAT SYNC**) and the button lights. On the FLX6, decks 1–4 are Tandem's decks A–D: the **DECK** buttons pick which one each side plays, and mixer channels 3 and 4 are decks C and D. See [Four decks](#four-decks).
   - **Denon SC Live 4 maps itself** too, in computer mode (its DECK buttons, PLAY, LOAD and some faders have been checked on a unit; the rest, the jog wheels included, not yet). The left side is decks A and C and the right side B and D: **DECK** switches a side between its two, and its jog wheel's screen shows which it's on. Mixer channels 1 to 4 are decks A to D. Its pad mode buttons work: **HOT CUE** for hot cues (SHIFT + pad clears one), **LOOP** for beat loops of ¼ to 32 beats and **ROLL** for loop rolls of 1/16 to 8 beats; each deck keeps its own mode, and **SLICER** leaves the pads as they were. SHIFT works as on the FLX6 for CUE, SYNC, LOAD and the tempo fader. **KEY LOCK** works as in Engine OS: a tap turns key lock on or off, holding it half a second turns [key sync](#bpm-sync-and-keys) on, and SHIFT + KEY LOCK releases it. **SHIFT + PITCH BEND −/+** steps that deck's [tempo range](#tempo-ranges). **VINYL** turns [vinyl mode](#vinyl-mode) on or off for the deck the side is on, and lights while it's on. The four **SWEEP FX** buttons pick what every channel's SWEEP FX knob does: see [Sweep FX](#sweep-fx). The **crossfader assign** arrows below each channel put it on the crossfader's left, its right or THRU, and are sent the room's choice for their lights (not yet tried on a unit: see [Crossfader curve](#crossfader-curve)). An SC_LIVE_4.json mapping made by hand for an earlier version becomes the built-in mapping by itself, keeping your jog calibration and any controls you changed.
   - **Hercules DJControl Inpulse 200 MK2 maps itself** too (not yet tried on the unit). The left side is deck A and the right side deck B. In **HOT CUE** mode its four pads are hot cues 1 to 4 (SHIFT + pad clears one); the STEMS, FX and SAMPLER pads do nothing in Tandem. **LOOP** starts a 4-beat loop and leaves it again, **½** and **X2** halve and double it, and with SHIFT they are loop **IN** and **OUT**. After ½ or X2, the first press of LOOP goes back to 4 beats and the second leaves the loop. SHIFT works as on the FLX6 for CUE, SYNC, LOAD and the tempo fader, and SHIFT + pressing **BROWSER** takes the knob to the lists. SHIFT + **LOOP** is **VINYL**: it turns that deck's [vinyl mode](#vinyl-mode) on or off, and LOOP lights while SHIFT is held and vinyl mode is on. Calibrate the jog wheel with your hand on top of the platter before you scratch: the built-in figure is the first Inpulse 200's. What still needs checking on the unit is in [docs/controllers](docs/controllers/hercules-djcontrol-inpulse-200-mk2.md).
   - **Other controllers: set them up step by step.** Click **Set up step by step…** and Tandem goes through the controller with you, one control at a time. See [Setting up a controller step by step](#setting-up-a-controller-step-by-step).
   - **To change one control,** open its group in the list under that button (**Deck A · Transport**, **Mixer**, …) and click **Learn**, then move or press the control. If the controller's SHIFT and pad mode buttons don't change what it sends, learn them too (**SHIFT** and **Pad mode**), then hold SHIFT or pick the pad mode before pressing a control to learn: it then does that only with SHIFT, or only in that pad mode.
   - **Several controls can do the same thing.** **+ Add**, beside **Learn**, gives an action another control and keeps the ones it has (**Learn** replaces them all). Each control has a line of its own, with **✖** to take just that one off and its own **invert** and **1/127 style**. What two buttons hold (CUE, a hot cue, a roll, pitch bend, SHIFT, the jog wheel's touch) ends when the last one is let go, and both buttons' lights follow. Two faders on one action never fight: after one has moved it, the other picks it up again before it does anything, and a second tempo fader moves the tempo from wherever it is. A control that does something else as well says so beside it (**also does …**).
   - **To put one control back,** click **Reset** on its row. On a controller with a built-in mapping, a row has that button when it isn't as the built-in mapping has it, and the group's heading counts them (**2 changed**), so it also shows you what you've changed. Point at it to see what it goes back to. It touches nothing else: not the other controls, not the jog calibration. **Reset the whole mapping…** puts every control back, and the jog calibration and jog settings with them, so it asks first.
   - **The jog wheel's platter and edge are two controls:** turning the top with a hand on it scratches (**platter**), and turning the side nudges a playing track or searches a paused one (**edge**), hand on top or not. A wheel that sends the same message for both has one control instead, **both (touch decides)**: it scratches while its touch sensor says a hand is on top, and nudges otherwise. A platter without a touch sensor takes hold of the record when you turn it, and lets go once it has been still for a tenth of a second.
   - <a id="vinyl-mode"></a>**Vinyl mode** is each deck's own. On, a hand on top of the jog wheel holds the record, so you can scratch. Off, the wheel only nudges a playing track or searches a paused one, hand on top or not. The **VINYL** button beside each deck's name turns it on or off for that deck and is lit while it's on, and so does a controller's VINYL button (the SC Live 4's, the Inpulse 200 MK2's SHIFT + LOOP, or any button you **Learn** as **VINYL**), whose light follows. **Settings → Controller → Vinyl mode** sets all four decks, and every deck starts that way when Tandem starts or a controller connects. It's your own: it changes nothing for the others in the room.
   - **Calibrate the jog wheel** once (Settings → Controller → **Calibrate…**: turn the platter exactly one full turn; the step-by-step setup and the [jog wheel check](#checking-the-jog-wheels) ask for it too). Then scratching moves the record exactly as far as your hand, like a 33⅓ record.
   - **Spin the record and let go, and it keeps spinning,** like in Serato. It carries on at the speed your hand left it and slows down gradually: a hard backspin runs on for over a second, a gentle flick stops quickly. On a playing deck the track then picks up speed and plays on; on a paused deck it comes to a stop. Touch the platter to catch it. Let go with your hand still (or moving with the music) and the record stays exactly where you left it, so drops and cue points are exact.
   - **Faders and knobs use soft takeover.** A control nobody has moved yet takes your hardware position straight away. Once the room value has changed, your fader takes over only when it reaches that value, so you never jump over your partner's mix.
   - **The tempo fader never waits.** After SYNC (or your partner) moves a deck's tempo away from where your fader sits, the fader changes the tempo by exactly as much as you move it, starting from the deck's current tempo. So it does after SYNC is turned off: with the fader at +3% the deck plays at 0%, and pushing the fader up 1% gives +1%. **SHIFT + SYNC** puts the deck back on the fader.
   - <a id="tempo-ranges"></a>**Tempo ranges:** each deck has its own, ±6, 8, 10, 16, 25, 50 or 100%. Click the range beside a deck's tempo slider (**±8%**) to pick another; **Settings → Controller → Tempo fader range, all decks** sets all four. On the SC Live 4, **SHIFT + PITCH BEND −/+** steps it, and other controllers can learn that. Changing the range never moves the tempo: the fader carries on from where the deck is, and its middle is still 0%. At ±100% the bottom of the fader stops the track and the top plays it at double speed.
   - **SHIFT + tempo fader** moves the fader without changing the tempo. Out of travel? Hold SHIFT, slide the fader back, let go and keep going the same way, past the fader's range, as far as stopped or double speed. On another controller, learn **SHIFT + tempo fader** (moving the fader with SHIFT held, if SHIFT is learned too).
   - **SHIFT + CUE** (or right-clicking CUE) jumps back to the start of the track.
   - **SHIFT + LOAD** ejects the track from that LOAD button's deck (or right-click the deck's letter beside **Load to** in the library). With SHIFT held, LOAD only ejects. See **Ejecting** in [BPM, sync and keys](#bpm-sync-and-keys). On another controller, learn **Eject** (pressing LOAD with SHIFT held, if SHIFT is learned too).
   - **Hot cues held while paused are gated.** The deck plays from the hot cue only while you hold the pad. Let go and it snaps back to the hot cue, paused. Press PLAY while holding to keep it playing.
   - **Loops:** **IN**, **OUT** and **RELOOP/EXIT** work as in [Loops](#loops). **SHIFT + IN** is a 4-beat loop, and **CUE/LOOP CALL ◀ / ▶** halve and double the loop. Switch the pads to **BEAT LOOP** (SHIFT + BEAT JUMP) for ¼, ½, 1, 2, 4, 8, 16 and 32-beat loops. The pad of the loop that's playing lights up.
   - **Loop rolls:** switch the pads to **BEAT JUMP** (**ROLL** on the SC Live 4). Hold a pad and the deck loops 1/16, 1/8, ¼ or ½ beat (top row) or 1, 2, 4 or 8 beats (bottom row) while the track runs on underneath. Let go and it carries on where the track has got to, as if it had never rolled. See [Loops](#loops).
   - **Browsing:** the browse knob moves through the tracks. Press it to move through the lists on the left instead (All Music, This room, Shared with me, the lists shared live in the room, your folders, your crates and Serato crates): each list's tracks show as you turn. Press it again to go back into the tracks, pick one and press LOAD. **BACK** also takes the knob to the lists. A blue outline shows which side the knob is on. Clicking a list with the mouse puts the knob back on its tracks, and closing the MY CRATES or SERATO CRATES section makes the knob skip those crates. On other controllers, learn **Library browse press** and **Library back**.
   - **Jog wheel moves the wrong way, only one way, or jumps?** See [Checking the jog wheels](#checking-the-jog-wheels), or **Learn** it again: turn it slowly, and Tandem works out how it counts before it takes it. **1/127 style** and **invert** next to it change that by hand. On a controller with a built-in mapping, **Reset** on its row puts the built-in one back.
   - **The channel level meters** on the FLX6, FLX4 and DDJ-400 show each channel's deck, like the meters on screen: see [Level meters](#level-meters).
   - **The FLX6's Beat FX strip works** the deck banks of [Effects](#effects): FX SELECT, CH SELECT, BEAT ◀ ▶, LEVEL/DEPTH and ON/OFF (mapped from recordings of an FLX6, and not yet tried on one). On other controllers, **Learn** the **FX unit** functions.
   - **MASTER LEVEL and HEADPHONE LEVEL** set your own master and headphone levels, never your partner's, and the sliders on screen follow them. So the master knob works whatever Tandem plays through, your PC's speakers included. They're mapped on the FLX6 and the Inpulse 200 MK2; on other controllers, **Learn** them. When the master (or the headphones) plays through the controller's own sound card, the controller turns it up and down there by itself, so the knob leaves Tandem's level alone rather than turning the sound down twice. Tandem knows the controller's sound card by its name: Windows names it after the controller, e.g. "Line (DDJ-FLX6)". Settings → Controller says what each knob does with your audio settings.

Mappings are saved per controller, so you only do this once. When Tandem's built-in mapping gains new controls, your saved mapping picks them up automatically. Your calibration and changes are kept.

### Setting up a controller step by step

For a controller Tandem has no built-in mapping for, or to add what a mapping lacks: **Settings → Controller → Set up step by step…**

1. **Say what the controller has.**
   - **Decks:** two; two with a **DECK** button on each side that switches it to deck 3 or 4; or four, each with controls of its own.
   - **Pads** on each deck: 8 or 4.
   - **Sections:** jog wheels, transport, tempo, loops, pads, mixer, browse, effects. Untick what it hasn't got (effects start unticked).
   - If controls are mapped already, choose whether to **skip those** and be asked only for the rest, or to **go through every control again**.
2. **Do what each step asks.** "Press PLAY/PAUSE", "Turn the jog wheel slowly clockwise", "Slide the channel fader all the way down, then all the way up". A drawing of a controller shows where the control is. Tandem takes the control you press or move and goes on to the next step by itself.
   - **Space** skips a control your controller doesn't have. **Shift + Space** skips the rest of the group. **Backspace** goes back a step, **Delete** unmaps the step's control, and **Esc** closes, asking whether to keep what's mapped so far.
   - **Another control does this too?** Press **A** (or the button) once Tandem has taken the first, or back on its step, then press or move the other one. Do it again for a third.
   - The list on the left shows every group and how much of it is mapped. Click a group to go to it.
   - A line under the drawing says what Tandem heard and what it made of it: a knob moved where a button was wanted, or a control that's already used for something else, with a button to use it here instead.
3. **Look it over and save.** The last page lists what isn't mapped (click a group to go back to it) and has a **Try it** box: press or move anything and it says what that does now. **Save and close** saves the mapping; the one you had is kept beside it as a `.json.bak` file.

While the setup is open, the controller plays nothing in the room: put the faders and knobs back where they were afterwards. Nothing is saved until you save.

What Tandem works out for you:

- **Which way a fader or knob runs,** from the end you leave it at. A tempo fader whose value falls towards + is inverted.
- **How a jog wheel or the browse knob counts** ("1/127 style" or around 64), and whether clockwise comes out backwards. A wheel that says where it is instead of counting works too.
- **Whether a jog wheel's platter and edge are one control.** They're two steps. If the edge sends what the platter does, they're mapped as one, and the touch sensor tells them apart.
- **What SHIFT does.** If SHIFT + CUE sends what CUE sends, Tandem keeps track of SHIFT itself; if it sends something else, that's simply another control. SHIFT + pad clears a hot cue: when Tandem keeps track of SHIFT, pressing it for pad 1 fills in the other pads.
- **What the pad modes do.** If the pads send the same in every pad mode, Tandem keeps track of the pad mode buttons; if they send something else in each, the buttons are left to the controller.
- **What a DECK button does.** If deck C's controls send something else than deck A's, they're mapped as they come. If they send the same (the Denon SC Live 4 does), Tandem asks whether the side really is on deck C, and then keeps track of the DECK button itself: decks A and C take turns on the same controls, and the rest of deck C's controls are filled in from deck A's. The mixer channels are still asked for, since a mixer may well have four.

## Saving a track off a deck

Drag a deck's waveform onto a crate under **MY CRATES** (or onto **➕ New crate**) to put its track there: the whole-track overview in the deck panel or the scrolling waveform, in the two- or four-deck view, whether the deck is playing or not. The deck carries on as it was. If MY CRATES is closed it opens while you drag, and the list scrolls when you hold the track near its top or bottom edge.

- **Seeking is as before:** click the overview, or drag along it and let go on it. Once you've dragged well out of it (24 points above or below it, 48 past its ends) the track's title follows the pointer, and letting go never moves the deck, wherever that is: not even back on the overview. **Escape** cancels either kind of drag.
- **Your own file goes in the crate.** Tracks are matched by what's in the file, so if another DJ loaded a song you have too, it's your file that's saved: one from your folders or crates if there is one, otherwise the copy in **Shared with me**.
- **A track you only have for the session isn't saved,** since that copy is deleted when Tandem closes. The crate doesn't light up, and the title says whose track it is: ask them to send you a copy (**Share… → Send copies to keep**).

### Checking the jog wheels

For jog wheels that scratch or nudge the wrong way, too far, or not at all: **Settings → Controller → Check the jog wheels…** It asks you to rest a hand on the left wheel and lift it, to turn it with your hand on top and by its edge, both ways, to turn it exactly once round, and to flick it and let go. Then it asks for three of those on the right wheel, and for the rest only if the right wheel sends something else. It takes about two minutes, and moves on by itself after each step (after the full turn, click **That was one turn**).

- A control your mapping knows as something else isn't taken: it says what that was and waits, and **That was it** takes it all the same.
- **◀ Back** and **Do this step again** forget what was heard and ask again. **It sent nothing** goes on when nothing comes.
- While it's open, the controller plays nothing in the room.

At the end it says, in a sentence or two for each side, whether the touch sensor works, whether the platter and the edge send different messages, and whether your mapping fits them. If something came out unclear (the wheel turned the wrong way at a step, a touch that came only sometimes), it says that instead of guessing: do it again. **Fix the mapping** maps the touch sensor, the platter and the edge as it heard them, how they count, which way round and the ticks in a turn, for both of a side's decks if they take turns, and leaves the rest of your mapping alone. **Undo** puts your mapping back.

The report lists your mapping's jog wheels and everything the wheels sent. It's saved in Tandem's data folder as `jog-check-<date>.txt` and written into the log, and **Copy report** puts it on the clipboard to send to us.

## BPM, sync and keys

- **Analyze BPM** (library toolbar) works out the tempo, beatgrid and musical key of every track in the list from its audio, in the background. BPM and key tags in the files aren't used. Each track is only analysed once, and tracks are also analysed when you load them. A grid you've edited always wins over analysis.
  - **Cancel**, beside the progress, stops it once the tracks it's working on are done. Tracks already analysed keep their BPM and key, and **Analyze BPM** carries on with the rest.
  - When a new version of Tandem detects better, its results from older versions are dropped: press **Analyze BPM** again on your lists. Grids you've edited are kept.
  - A track that changes tempo part-way through gets a grid section for each tempo, if the change is big and holds for at least half a minute.
- **Beat markers** run along the top of each scrolling waveform.
- **The master** is the deck the others are matched to, and its **MASTER** button is lit, on screen and on the controller. The first track played becomes the master. Press **MASTER** on another deck (it needs a track with a beat) to make that one the master. If decks are synced, they follow the new master from then on: it joins them if it wasn't synced, and they match its tempo and beats. Between decks already locked together, nothing changes that you could hear.
  - **When the master stops, runs out, is ejected or gets a new track,** a synced deck that's playing becomes the master, or with none, whichever deck has been playing longest. The old master stays synced and follows the new one, so when its track ends you can load the next one on it and press play: it comes in at the master's tempo, on the beat. If the deck that takes over isn't synced (none of the synced decks was playing), the synced decks follow it, its SYNC off or not. With nothing else playing, a stopped master stays the master until another deck starts. Holding CUE or a hot cue on a stopped deck is only a preview: it neither takes nor keeps the master.
  - **MASTER on a stopped deck** works too: it stays the master, whatever else starts, until it has played and stopped.
- **SYNC** matches a deck's tempo and beats to the master, using half or double time when that's closer, and **both decks' SYNC buttons light**. While decks are synced, moving the tempo fader of any of them (or of the master they follow) moves them all, and pressing play on a synced deck starts it on the beat. SYNC does nothing on a master that nobody follows: press SYNC on another deck, or MASTER on another deck first. On a master that synced decks follow, it lights SYNC there too, so that deck follows the next master. (If nothing has played yet, SYNC matches the deck across the crossfader, which becomes the master.)
  - **SYNC stays on until you turn it off on that deck.** The track ending, a new master, loading a new track and ejecting all leave it on. A new track on a synced deck comes up at the master's tempo, in the half or double time nearest its own BPM (at its own BPM until it has a beatgrid), and starts on the beat when you press play. To prepare a deck at its own tempo without moving the others, turn its SYNC off first.
- **SYNC off** (press it again, on any booth) puts the deck back at its track's own BPM, tempo 0%, whatever the tempo fader says, without moving its playhead. From there your fader moves it by exactly as much as you move the fader. Only that deck's SYNC goes out: the other synced decks carry on, locked together at their tempo, even if just one is left. SYNC off on the master passes the master to a synced deck that's playing; if it's the only one playing, it stays the master, and the synced decks, which were waiting for it, take its tempo.
- **SHIFT + SYNC** on the controller, or right-clicking SYNC, turns sync off and puts the deck back on your tempo fader: its own BPM, offset only by where the fader sits.
- **KEY LOCK** is on by default, so changing tempo doesn't change pitch. Turn it off for vinyl-style pitch. Scratching always sounds like vinyl.
- **Keys** show in Camelot notation (8A, 11B…), in green when a deck is harmonically compatible with the master (on the master itself, with the deck it's mixed with: one that's playing, the one across the crossfader first). Use **−/+** to shift a deck by semitones.
- **MATCH KEY** is key sync: it shifts the deck by the smallest amount needed to sit in the key the **master** sounds in, or its relative major/minor, whether or not the deck is synced, turns key lock on, and stays lit. **It keeps the deck in key from then on:** a new master, a new track on the master, a key shift, or the master's tempo with its key lock off, and the deck follows. Pitch bends and nudges on the master don't move it. Click MATCH KEY again (SHIFT + KEY LOCK on the SC Live 4) to release it and put the deck back in its track's own key. Changing the key with **−/+**, turning key lock off, loading or ejecting the deck, or making it the master also ends key sync, and the key stays where it is. The master itself has nothing to match: press MATCH KEY on another deck, or MASTER on another deck first. If the master's key isn't known, MATCH KEY is greyed out and says so. With no master (nothing has played yet), it matches the deck it's mixed with.
- **A loaded track always starts paused** at its start, with any loop off, ready to cue. SYNC stays as it was.
- **You can't load over music the room can hear.** If a deck is playing and audible in the mix, loading onto it is refused, from the library, the controller's LOAD buttons or your partner's booth, with a note at the bottom of the window: *Deck A is playing: pause it or pull its fader down to load onto it.* A playing deck that's as good as silent can be loaded over (it stops and takes the new track):
  - its **channel fader** at about 10% or below (−40 dB),
  - the **crossfader** all the way to the other side (a channel on THRU never counts),
  - its **filter** turned all the way, either way (the last 1% of travel), while the knobs work the filter (not another [sweep FX](#sweep-fx)),
  - or its **trim** all the way down, or all three **EQ** bands killed.

  These add up: the fader at 30% with TRIM well down counts too. Your headphone cue doesn't matter: it's what the room hears. If you load just as your partner brings that deck up, whichever happened first wins, on both booths.
- **Ejecting** (SHIFT + LOAD, or right-clicking the deck's letter beside **Load to**) takes the track off a deck, for everyone in the room. The same rule holds: not a deck the room can hear (*Deck A is playing: pause it or pull its fader down to eject it.*). The track's loop goes with it, as when another track is loaded; its hot cues and a beatgrid you edited are saved, and come back the next time you load it. The deck's fader, knobs, effects, tempo and SYNC stay as they are. A track you were still loading onto that deck doesn't land on it.
- **Bar numbers** run along the bottom of each scrolling waveform, and the deck shows the bar and beat you're on (e.g. `12.3`). Bar 1 is the first grid marker. The bars before it count down **−1, −2…**, so you can park a track a bar or two early, press play and wait for the 1.

## Loops

Each deck has a **LOOP** row, and the controller's loop buttons and BEAT LOOP pads do the same things.

- **IN** marks where a loop starts, on the nearest beat. **OUT** ends it, and the deck goes round the loop. Loops made with IN and OUT are quantized: the loop is **1 bar, ½ bar, ¼ bar …** (down to ¼ beat) **or 2, 4, 8 bars …**, whichever is nearest to when you press OUT. So IN, then OUT about a bar later, makes a 1-bar loop; OUT pressed a little late still gives exactly 1 bar, and the deck carries on round the loop on the beat.
- **While looping,** IN moves the start to the nearest beat, and OUT makes the loop the length nearest to the playhead (keeping its start).
- **Quantize off** (Settings › General › **Quantize loop IN and OUT**): IN and OUT go exactly where the playhead is, and while looping they move the start or the end to the playhead. Tracks without a beatgrid always loop exactly. It's each DJ's own setting: a loop your partner makes follows theirs.
- **RELOOP/EXIT** leaves the loop, and playback carries on through it. Press it again to jump back to the loop and go round it again.
- **Beat loops (¼ to 32 beats)** start on the beat the playhead is in, so they're always on the beat. A ¼-beat loop is the quarter of the beat the playhead is in. Press the same size again to leave the loop. Another size resizes the loop, keeping its start. Without a beatgrid, a beat loop starts at the playhead, at 120 BPM.
- **×½ / ×2** halve and double the loop, keeping its start.
- **Jumping outside the loop** (a hot cue, CUE, clicking the overview) leaves it. RELOOP still brings it back.
- **Loop rolls** (the BEAT JUMP pads on the FLX6) loop only while you hold the pad, and the track runs on underneath, shown as a dashed line on the waveform. Let go and playback carries on from that line, exactly where the track would have been, still on the beat. A roll starts on the beat the playhead is in, like a beat loop. Press another roll pad while holding one to switch size: the roll keeps its start and stays in step with the track. Let go of it and the first pad's roll comes back.
  - Rolls only work on a playing deck. PAUSE, a jump (CUE, a hot cue, a seek) or any loop button lets go of the roll first. Tempo, SYNC and the mixer carry on under it, and scratching moves what you hear while the track runs on.
  - **Over a loop,** the loop keeps going round underneath, and letting go of the roll comes back into it.
- **SYNC keeps working.** A synced deck stays on the beat while it loops. Leaving a loop shorter than a beat puts it back on the beat.
- The loop shows as a green band on the waveforms. Going round is seamless, with no click at the join, and your partner hears it exactly as you do.

### Fixing a beatgrid

Detection isn't always right. It doesn't find bars (the "1"), gradual tempo drifts or every tempo change, and a few tracks come out at half or double the BPM you'd count. Click **GRID** on a deck to edit its grid. The key and tempo rows are replaced by the grid controls.

1. **SET** puts a red marker exactly where the playhead is. Put markers on the first beat of a bar (the 1). Pause and jog onto the kick for the most precise spot.
   - On a detected grid, the first SET moves the whole grid so it lines up there, and that spot becomes bar 1.
   - After that, each SET adds a marker. Add one wherever the tempo changes. If a marker is already within half a beat, SET moves that marker instead.
2. Each marker starts a **section** with its own BPM, running up to the next marker. **ADJUST** and **SLIP** only change the section the playhead is in (its marker is the bright one), so fixing one part never moves another.
   - **ADJUST** stretches the section to the track's tempo. Its marker stays put and the beats further away move more. The buttons are **±.01**, **±.1** and **±1** BPM, plus **½** and **×2** for a grid at half or double time.
   - **SLIP** slides the section's beats earlier (◀) or later (▶) by **1**, **5** or **25 ms**, without changing the BPM.
3. **DELETE** removes the section's marker. **RESET** throws away your edits and goes back to the detected grid.

Your edits are saved for the track and used every time you load it. They're on the disk within a fraction of a second, so closing Tandem, a crash or the PC shutting down doesn't lose them. They're matched by the file's content, so moving or renaming it keeps them, and so does rewriting its tags (Serato writes its own into the file when it analyses a track or saves its cues): Tandem sees it's the same file at the same place, the same length, and keeps them for it. Re-encoding it, or another copy of the song that isn't the same file, doesn't. They're shared with your partner live, and their booth saves them too; your booth likewise keeps the edited grid a partner's track comes with when they load it. Only **RESET** forgets an edit. If a deck is synced, it keeps following: a synced deck re-locks its tempo the moment either track passes a tempo change.

## Hot cues and the Drop Matcher

- **Hot cues are saved with the track.** Whenever a hot cue on a deck changes (set, moved or cleared, by you or anyone in the room), your booth saves it for the deck's track, on the disk within a fraction of a second, so closing Tandem, a crash or the PC shutting down doesn't lose it. Load the track again, on any deck, and its hot cues come back. Like edited beatgrids, they're matched by the file's content, so moving, renaming or retagging it keeps them. Clearing all of a track's hot cues forgets them.
  - **They travel with the load.** When you load a track, its hot cues go to everyone in the room with it, so every booth has the same ones. When your partner loads a track, it comes with *their* hot cues, and your booth keeps those too, in their slots; your own stay in the slots theirs don't use (one in the same slot is replaced). When anyone sets or clears a hot cue on that deck, only that one changes in what your booth saved.
- **The Drop Matcher** (**Drop match** in the top bar; **Drop** on a small window) works out when to start a track so a moment of it plays at exactly the same time as a moment of the track that's playing: typically two drops. It's a window, not a dialog: the decks keep working behind it, so you can scrub a deck to a drop and take its playhead.
  1. **The two decks.** "Playing" starts as the master (or a deck that's playing), "coming in" as the deck across the crossfader. **↔ Swap** swaps them. With more than two tracks loaded, click a deck's letter to pick another. Once you've swapped or picked, Tandem remembers your two decks and uses them whenever both have a track. The incoming deck shows its own BPM and what it becomes when synced (*128.00 → 126.00 BPM*).
  2. **The strip** shows both tracks on one scale, counted in beats, the incoming one shifted so the two moments meet on the white line (*PLAY TOGETHER*). The green line (*START B*) is where the incoming track starts, and the bracket between them is the lead-in.
  3. **These two moments play together:** pick each deck's moment with **« ‹ › »** (4 bars or 1 bar; right-click **‹ ›** for 1 beat), one of its hot cues, its **CUE** point or its **playhead**. Moments are always on a beat, shown as bar.beat (*97.1*). It starts on both playheads.
  4. **Deck B comes in** from its **CUE** point, or **8, 16, 32 or 64 bars** (of the playing track) before. It opens on the one you used last.
  5. **The answer:** *Press PLAY on B when A reaches 65.1*, how far into A that is, the lead-in in bars and time at A's current tempo, and where B starts. The lead-in is the same number of beats on both tracks, counted on each one's own beatgrid, so it holds at any tempo as long as B is synced or beat-matched. Where SYNC would pair the decks in half or double time (87 and 174 BPM, say), B's beats count that way, and it says so.
  6. **Mark it:** tick the hot cues to place: on A where to start B (it gets a small **▶ B** flag on A's waveforms, on your screen only), on B where it starts from, and if you like where they meet. Each uses the first empty hot cue; click its pad to pick another, which replaces what's there. **Park B at its start** puts B there, paused, ready for PLAY (not while B is playing). **Place hot cues** places them for the whole room, and the window stays open.
  - **Your picks are remembered,** through closing Tandem too: the tick boxes, and the hot cue you picked for each mark. A picked hot cue goes with the mark, not the deck: if "start the other track" is hot cue 8, it's hot cue 8 on whichever deck is playing, in use or not (the row says in amber what it replaces). **The first empty one**, in the same picker, goes back to that.
  - **Own window** (bottom left) gives the Drop Matcher a window of its own, to put beside Tandem or on another screen; make it wider and the strip gets wider. **Back into Tandem** puts it back. Tandem remembers which it was, where you left the window and how wide. If that screen isn't there any more, the window opens wherever Windows puts it; and if you can't find it, right-click **Drop match** in the top bar to bring it back into Tandem's window.
  - **When there isn't room:** if B hasn't that much before its moment, it starts from its first beat; if A hasn't, both start together (*Press PLAY on both together: B from 25.1*). It says why in amber. If A is playing and already past the start, it says that too. If B's CUE point is at or after its moment, there's no lead-in from it: pick a length in bars.
  - **Both decks need a beatgrid.** Without one, it says which deck has none: set it with GRID.
  - **One track loaded:** it shows when to start it, a lead-in before its moment, and one hot cue to place.
  - You still press PLAY yourself: there's no countdown or automatic start.

## Four decks

Every room has four decks, A to D. Click **4 decks** in the top bar to show C and D.

- **The four-deck view** puts A over C on the left and B over D on the right, with a four-channel mixer between them in the order C, A, B, D (like a four-channel club mixer and the FLX6), and all four scrolling waveforms underneath. Each deck keeps all its controls in a more compact panel.
- **It switches on by itself** when deck C or D gets a track or starts playing, whether you, your controller or your partner did it, so nothing that's playing is ever off screen. You can switch it off again while C and D are stopped.
- **Loading:** **Load to A B C D** in the library, the right-click menu on a track, or the controller's LOAD buttons. A double-click loads onto the first deck on screen that's stopped, otherwise onto one that's playing but silent in the mix (see [BPM, sync and keys](#bpm-sync-and-keys)).
- **On the DDJ-FLX6,** press a side's **DECK** button to switch it between decks 1 and 3 (or 2 and 4): decks 3 and 4 are C and D, with their own pads, loops, jog and tempo fader. Mixer channels 3 and 4 are C and D's channels, with their meters. A mapping you saved with v0.10 or earlier moves its deck 3 and 4 controls over by itself, keeping your jog calibration and any controls you changed. Soft takeover and the tempo fader work per deck, just as on A and B. Switching never makes a deck's tempo jump: after a switch, the tempo fader moves the deck you switched to by as much as you move it, from that deck's own tempo, as it does after SYNC. **SHIFT + SYNC** puts the deck back on the fader.
- **On the Denon SC Live 4,** press a side's **DECK** button to switch it between decks A and C (or B and D). The controller sends the same whichever deck a side is on, so Tandem keeps track: each side starts on A or B when Tandem connects, and the jog wheel's screen shows 1 to 4. Each deck has its own pad mode, tempo and hot cues, and mixer channels 3 and 4 are C and D's. Switching never makes a deck's tempo jump, as on the FLX6. A mapping you saved with an earlier version picks all this up by itself, keeping your jog calibration and any controls you changed; if you had learned a DECK button as something on deck C or D, it becomes DECK again.
- **Sync and MATCH KEY** work across all four: every synced deck follows the master, and any deck can be made the master with its **MASTER** button. See [BPM, sync and keys](#bpm-sync-and-keys).

### Checking the DECK buttons

For a controller whose DECK buttons don't switch decks in Tandem: **Settings → Controller → Check the DECK buttons…** (shown for the SC Live 4, the FLX6 and mappings you made yourself). It maps nothing unless you ask it to. It asks you to press PLAY, LOAD and DECK on each side, one at a time, and to move the mixer's channel 3 and 4 faders, and moves on by itself after each press. A control your mapping knows as something else isn't taken (a jog wheel brushed, CUE pressed for PLAY): it says what that was and waits, and **That was it** takes it all the same. Press each button once: the result says if DECK seems to have been pressed twice. **◀ Back** does a step again (but never back past a DECK press: **Start again** instead), and **It sent nothing** goes on when a press shows nothing. On the SC Live 4 it also asks the left jog wheel's screen to show deck 3, and asks you whether it did.

While it's open, the controller plays nothing in the room. At the end it says what DECK does on your controller:

- **It doesn't switch decks itself:** after DECK, the controller sends exactly what it sent before, so Tandem has to keep track of DECK. The SC Live 4 does this, and Tandem's built-in mapping for it keeps track. For another controller, **Set up step by step…** can map it: choose two decks with a **DECK** button on each side, and skip the controls that are mapped.
- **It switches decks itself:** after DECK, a side sends on another MIDI channel. **Map decks C and D** copies deck A's and B's controls to where it heard decks 3 and 4, so DECK works straight away (**Undo** puts your mapping back).

The report is saved in Tandem's data folder as `deck-check-<date>.txt` and written into the log. **Copy report** puts it on the clipboard to send to us.

## Level meters

The mixer has a level meter on the inside of each channel fader, and a stereo master meter between them. They read peaks in dBFS: **green** up to −9 dB, **orange** in the top 9 dB, and **red** over full scale (0 dB). The light just above a falling bar holds the loudest peak of the last second.

- **Channel meters** read the channel before its fader, after TRIM, EQ and the filter (or sweep FX), like a DJ mixer. They keep moving with the fader down, so use them to match the decks with TRIM.
- **The master meter** reads the mix after the faders and crossfader, before your own master level. Both of you see the same levels, whatever your speakers are set to.
- **Red means the peaks are over full scale**, so they get soft-clipped on the way out. Loud, modern masters can do this at TRIM's centre: the EQ's crossovers shift the low end's phase against the rest, which raises an already-limited track's peaks by up to about 5 dB. Turn TRIM down a little if a channel's red light keeps coming on.
- **On the controller,** the FLX6's five lights per channel come on at −24 and −14 dB (green), −8 and −3 dB (orange), and over 0 dB (red), the same marks as on screen. Channels 3 and 4 show decks C and D.
- **The broadcast view** shows the meters too, as late as the broadcast feed.

## Crossfader curve

**CURVE**, under the crossfader, sets how the crossfader shares the volume between its two sides. The small picture next to it shows each side's volume (left orange, right blue) from one end of the fader to the other.

- **Constant power** (the default): both decks at −3 dB in the middle, so a blend of two tracks stays about as loud as one. A deck playing on its own gets a little quieter as the crossfader reaches the middle.
- **Full centre:** both decks at full volume in the middle. Each fades out only on the far half, so a deck playing on its own stays at full volume until the crossfader passes the middle. Blends get louder in the middle, so ride the channel faders.
- **Linear:** straight fades, with both decks at −6 dB in the middle, for long, gentle blends.
- **Scratch:** both decks at full volume almost all the way across. A deck cuts in within the last 3% of travel, for cuts and scratching.

**◀ • ▶**, next to each channel's 🎧 CUE, is its crossfader assign switch: the channel is on the crossfader's left side (◀), its right side (▶), or through (•), where only its channel fader sets its level. Decks A and C start on the left and B and D on the right, and the letters at the crossfader's ends show which decks are on each side. Like the curve, the switches are part of the room.

**On the SC Live 4,** the arrows below each channel set its switch, for the whole room, and Tandem sends them the room's choice, whoever changed it, for their lights. This follows another program's mapping and hasn't been tried on a unit. If the arrows do nothing, open **Settings → Controller**, press one and look at **Last message**; if each arrow sends a message of its own, learn them as **Crossfader assign ◀** and **▶** in the deck's channel group. On other controllers, learn the same rows: ◀ and ▶ for a button on each side (pressing the one for the side the channel is on puts it through), or **Crossfader assign (◀ • ▶ in one)** for a switch that says where it is.

The room has one curve, like the curve switch on a club mixer, so changing it changes it for your partner and the stream too. Tandem remembers the curve you last picked and starts on it. When you join a room, you get the host's.

## Effects

Every deck has a bank of three effect slots, after its channel fader and the crossfader. Each slot holds an effect, is on or off, and has a depth; the bank has one **BEATS** value, from 1/16 to 32 beats of that deck. The slots run in series, 1 → 2 → 3. A new bank has ECHO, REVERB and PHASER, all off at half depth, BEATS 1.

- **ECHO** repeats the sound every BEATS, each repeat a little quieter and duller. Depth sets how loud the echoes are and how long they go on.
- **REVERB** puts a room round the sound. Up to half depth it adds reverb under it; past half the sound itself fades, to reverb alone at full depth. BEATS sets how long it rings: 60 dB in twice BEATS (between 0.3 and 10 seconds).
- **PHASER** sweeps notches up and back once every BEATS, locked to the beatgrid. Depth sets how deep they cut.

How they behave:

- **After the fader.** Close the channel fader or cut the deck with the crossfader and an echo or reverb rings on: echo out of a track, then bring the next one in. Your headphone cue hears the deck without its effects.
- **Switching an effect off lets its tail ring out.** Turning its depth down silences it at once. Picking another effect in a slot that's on switches at once, and the old one rings out.
- **They're part of the room,** like the EQ: your partners and the broadcast hear exactly what you hear. A track loaded on a deck keeps the deck's effects, and you can load over a deck whose echo is still ringing once its fader is down.
- **Timed by the deck,** from its BPM and tempo, or 120 BPM on a track without a beatgrid. Echoes longer than 2 seconds are halved until they fit.

**On screen,** **FX** in the top bar opens and closes the effects panel: the FX strip under the scrolling waveforms, with every deck's bank (A and B, then C and D in the four-deck view). Tandem remembers whether you left it open. Closing it only hides the controls: effects that are on stay on. Click an effect's name to switch it on and off: it lights in the deck's colour. The menu beside it picks the effect, the slider sets its depth (double-click: 50%), and **◀ ▶** step BEATS. Hover over anything to see what it does for that effect. A deck with an effect on shows **FX** in its header, and the broadcast view shows the effects that are on under each channel.

**On the DDJ-FLX6** the Beat FX strip works the banks. FX1 and FX2 are two FX units, each working one deck's bank:

- **CH SELECT** picks the deck: CH1–4 are decks A–D. On **MST** the unit does nothing (there's no master bank yet).
- **FX SELECT** picks the slot, 1 to 3 on either unit. **LEVEL/DEPTH** and **ON/OFF** work the slot it's on, and ON/OFF flashes while that slot is on. **BEAT ◀ ▶** step the deck's BEATS, and the BEAT lights show it.
- **The knob never makes a running effect jump.** On a slot that's off it sets the depth straight away. Switching a slot on sets its depth to where the knob is, so with the knob down an effect comes in from nothing as you turn up. On a slot that's already on (your partner switched it on, or you moved the knob for another slot), the knob takes over once it reaches the slot's depth, like the faders. Pressing FX SELECT never changes a depth.
- **Both units start on deck A,** as the FLX6 does when it's switched on, and Tandem follows them from there: CH SELECT tells it, and so does FX SELECT moving onto the other unit. If the strip works the wrong deck (the channels were changed before Tandem started), press CH SELECT once round, or move FX SELECT across to the other unit and back.

**On other controllers,** learn the **FX unit** functions in Settings → Controller: each slot's on/off, depth and next effect, a depth knob for all three slots, BEATS ◀ and ▶, and which deck the unit works.

### Sweep FX

Every channel's filter knob can work an effect instead of the filter. One choice covers the whole mixer, as on the Denon SC Live 4, and the room shares it:

- **FILTER**, where every room starts: low-pass to the left, high-pass to the right, as it always was.
- **ECHO:** to the left, shorter echoes (down to ¼ beat); to the right, longer ones (up to 1 beat); more feedback the further you turn. The track stays at full level.
- **NOISE:** pink noise to the left, white to the right, louder the further you turn, and only while the deck plays.
- **WASH OUT:** the track fades into its own echo, 1 beat to the left and ½ beat to the right. All the way, the track is gone and the echo carries on.
- **Off:** the knobs do nothing (they're greyed out on screen).

They sit where the filter is, before the channel fader, so your headphone cue hears them and the fader takes them away with the track. Echoes are timed from the deck's BPM (120 without a beatgrid) and ring out when the knob comes back to the middle. With the knob in the middle nothing is added, and nothing runs.

**On screen,** the two-deck mixer has the four buttons in its title row; in the four-deck and compact mixers, click the knob row's name (FILTER, ECHO, NOISE, WASH or OFF). Clicking the one that's lit turns sweep FX off. **On the SC Live 4,** its four SWEEP FX buttons pick them, lit while chosen. On other controllers, learn the **Sweep FX button** rows in the Mixer group.

## Recording the set

**● REC** in the top bar records the set to a WAV file on your PC. It starts the moment you press it. Press it again (it shows **■ REC** and how long it's been going) to stop, and the file is saved by itself, with no questions: Tandem says where, and **📁** beside REC shows it in Explorer.

- **Where:** your Music folder (Windows' own, wherever you've moved it), as `Tandem recording 2026-12-11 19-42-05.wav`, the date and time you pressed REC. It never overwrites a file: another one from the same second gets ` (2)`. **Settings → Audio → Recordings folder** picks another folder.
- **What:** the room's master mix, as the master meter reads it: every deck after its channel fader, the crossfader and the effects. Not your headphone cue, and not your own master level, so how loud your speakers are doesn't change the recording. Lossless 24-bit, 48 kHz stereo WAV, about 1 GB an hour. Red on the master meter is soft-clipped in the recording too.
- **Every move in its place.** The recording runs as far behind the room as the broadcast feed (half a second, or your broadcast delay), so your partners' moves are in it exactly where they made them, not half a round trip late as you heard them. That's why it takes that long to save after you stop.
- **Only your PC records.** Each DJ who wants a copy presses REC on their own. Copies of the same moments are the same, whoever records them.
- **Long sets:** a WAV file can't be over 4 GB, so after about 4 hours 8 minutes the recording goes on in `… part 2.wav`, with nothing lost at the join.
- **Closing Tandem** while recording saves the file first. **If Tandem crashes,** the file plays up to about the last second, and the next start repairs it and says where it is.
- It keeps recording while you host, join or leave a room. Joining switches to the room's clock, which can leave a short gap at that moment.

## Small screens

Tandem fits laptop screens, down to a 1080p laptop at 175% display scaling.

- **It opens maximised** when its usual window doesn't fit the screen.
- **On a short window the library gets less height first.** Then the two decks switch to compact panels with a shorter mixer: each channel's knobs sit beside its fader, and **🎧 LEVELS** opens your headphone and master levels.
- **Every scrolling waveform stays on screen.** With four decks on a very short window, the deck panels and mixer scroll instead (a scroll bar shows beside them).
- **The FX strip pushes the library down,** by about 20 points with two decks and 45 with four, and never under the library's 150 points: close it with **FX** in the top bar to give the library the height back. On a window where its rows don't fit without making the deck controls scroll (two decks under about 540 points tall, four decks under about 685), each deck's effects show in the corner of its waveform instead: click one to work that deck's effects.
- **Drag the top edge of the library** to change its height. Tandem keeps your height from then on, but the library never covers the waveforms.

## Play together

1. **Get connected.** The easiest way is for both of you to install [Tailscale](https://tailscale.com) (free) and sign in. You'll each get a `100.x.y.z` address that works from anywhere. Without it, the host has to forward TCP port 47800 on their router.
2. **Host.** One of you clicks **Host a room**, then sends the others one of the listed addresses and the room code. Click **Allow** if Windows Firewall asks. Only the host needs to be reachable: everyone else connects to the host.
3. **Join.** The others click **Join a room**, enter the address and code, and join. Up to three can join as DJs, so a room holds four.
4. **Check the connection.** The top bar shows who you're playing with, the round-trip time and **✔ in sync**. On the host's PC each DJ has their own round trip; on everyone else's, it's the trip to the host. If it says **⚠ no reply for N s** instead, nothing has arrived from that PC for a while: its connection has stalled. The room carries on if it comes back within 15 seconds.

Every DJ can work every deck and the whole mixer: there are no deck assignments, so agree among yourselves who takes which.

**If the connection drops,** the joining PC gets back into the room by itself. Its top bar says **Reconnecting to … attempt N** while it tries (for up to 5 minutes), and the host's says **Waiting for … to reconnect**. The decks play on meanwhile, and everyone can keep going: once it's back, what each of you did meanwhile comes into the room on every PC, at the moment it was done. On a control more than one of you touched, whichever move came later wins. The others' moves land when you're back together, so a fader they moved meanwhile jumps to where they left it, and a deck they started plays on from where it would be by now. A load onto a deck another DJ had playing out loud by then is refused, with the usual note. A track that was being sent either way pauses and carries on from where it got to once you're back together, and a deck waiting for it comes in where the room is. The room keeps your place while it waits, so nobody else can take your seat as a DJ. **Give up** stops trying; joining the same room again within the 5 minutes still brings your moves. Leaving on purpose, or the host closing the room, never starts this. When a DJ who joined leaves, the room carries on for everyone else; when the host leaves, the room closes.

**Sync click** in the top bar plays a metronome on the shared room clock. Put both laptops side by side, or on a phone call, and the clicks should line up.

### Sharing crates

Pick one of your crates, a folder or a Serato crate, click **Share…** above its tracks (or right-click the crate → **Share live with the room…**), confirm you have the right to share it, and pick how:

**📡 Share it live** (for building a set together):

- Every other DJ in the room sees the list in their library under **SHARED LIVE IN THIS ROOM**, as *list · your name*, with titles, artists, BPMs, keys and lengths. Nothing is copied to them.
- Any of them can load a track from it, from the screen or the controller, onto any deck. Only then does that one track come over, from your PC (through the host's when you both joined), exactly as when a DJ loads a track the others don't have: a session copy that goes when Tandem closes. The deck says **Receiving this track… N%** meanwhile.
- A track you haven't analysed (no BPM in your list) comes over to the DJ who loaded it first and is analysed there, so it lands on the deck with its beatgrid and key, as a track from their own library would. That takes as long as the download.
- Changes you make reach the others within a second or so: tracks you add to the crate or take out, a new order, a rename, a resync that finds new songs. BPMs you analyse follow every 10 seconds.
- It stays shared until you click **Stop sharing** (or right-click the crate), delete it, or leave the room, and it goes with you if you leave. Through a dropped connection it carries on, and a DJ who joins later gets it too. Broadcasters don't see it.
- Up to 500 tracks can be shared live (the whole list goes out again on each change, on the connection your moves use): put the tracks you want in a crate. Your list shows **📡 Shared live (N)** while it's shared, and the crate a 📡 on the left.

**⬇ Send copies to keep:**

1. Every other DJ in the room gets a popup, and each must agree to use the tracks for personal, non-commercial purposes before anything downloads to them.
2. Tracks they already have are skipped. The rest are saved to `Music\Tandem Shared\<your name>\<crate>` and show up under **Shared with me**.

A share between two DJs who both joined goes through the host's PC. The host passes the tracks on without keeping them: they sit in its session folder, which is emptied when Tandem closes, unless the host accepts the share too. **All Music** and **Shared with me** can only be sent as copies.

Every agreement is written to a local consent log (Settings → General → Logs and consent record), live shares included.

### Streaming the set

The easiest way is a third PC that joins as a broadcaster: see [Streaming from another PC](#streaming-from-another-pc). To stream from one of the DJs' PCs instead:

1. On the broadcaster's PC, install [VB-Audio Virtual Cable](https://vb-audio.com/Cable/).
2. Set **Settings → Audio → Broadcast feed** to **CABLE Input**.
3. In OBS, add an *Audio Input Capture* of **CABLE Output**.

The broadcast feed is delayed by 500 ms by default, so both DJs' moves are on time in it. If you add a camera in OBS, delay the video by the same amount.

**Show the decks.** Click **Broadcast view** in the top bar. It opens a second window made for viewers: the decks, the mixer and the scrolling waveforms (decks C and D too while either has a track), with the name of whoever last touched each deck. It runs the same delay behind the room as the broadcast feed, so the picture matches the sound.

- **OBS:** add a *Window Capture* of "Tandem broadcast". It needs no delay filter.
- **Discord:** share the "Tandem broadcast" window with its sound **off**, and set Discord's input device to **CABLE Output**, with noise suppression, echo cancellation and automatic gain control turned off. Discord captures everything Tandem plays, not just the broadcast feed, so don't share the window's sound.
- Keep the window visible, on a second screen if you have one. A minimised window can't be captured.
- It redraws at the **Screen frame rate** (Settings → General), 60 fps by default. That's already as smooth as the stream: Discord shares at 30 fps (60 with Nitro), and OBS usually records at 30 or 60.

### Streaming from another PC

Any other PC with Tandem can join the room **as a broadcaster**: a spare laptop, or a friend who runs the stream. It plays only the broadcast feed and shows the broadcast window, so there's no audio routing to set up.

1. On the streaming PC, click **Join a room**, enter the host's address and room code, tick **Broadcaster only**, and join.
2. The broadcast window opens. The PC plays the broadcast feed on **Speakers (master)** (Settings → Audio), and its headphones output is off.
3. **Discord:** share the "Tandem broadcast" window with its sound **on**. Tandem on that PC plays nothing but the broadcast feed, so that's all Discord picks up: no virtual cable, no microphone tricks.
4. **OBS:** a *Window Capture* of "Tandem broadcast" and an *Application Audio Capture* of Tandem (or a capture of its speakers). Neither needs a delay.

What a broadcaster can and can't do:

- **It can't change anything.** Its main window has no decks, mixer or library, only the DJs' names, whether the decks' tracks have arrived, the feed's level and these instructions. A controller plugged into it does nothing, and the host ignores anything it sends.
- **It doesn't need your music.** Tracks come from the host as the DJs load them, and are deleted when Tandem closes, like the session copies a DJ gets of their partner's tracks. A track takes a few seconds to arrive (a joining DJ's goes through the host), and its deck is silent on the stream until it has.
- **It runs 1000 ms behind the room,** twice a DJ's broadcast delay, because the joining DJs' moves reach it through the host. That leaves room for slow connections, and viewers can't tell. It's its own setting: Settings → Audio → Broadcast delay changes it while you're broadcasting, and your delay as a DJ stays as it was.
- **TIMING,** in its main window, shows how long the DJs' moves take to get there (the longest in the last minute). If that gets too close to the delay, some moves land late on the stream: TIMING turns amber, the top bar warns, and one click raises the delay enough. The stream repeats that much once as it changes, so do it between tracks if you can.
- **Every DJ sees it** in the top bar (📡 and its name). Up to 4 broadcasters can join a room, alongside up to four DJs. Tandem remembers the **Broadcaster only** tick for next time.
- **If the connection drops,** it gets back into the room by itself, and the stream plays on meanwhile as the room last was. **If the host leaves,** or it can't get back in within 5 minutes, its decks empty and it goes quiet. Join again to carry on.

## Trying it on one PC

Run a second, completely separate copy with its own settings:

```
tandem.exe --data-dir C:\temp\tandem-bob
```

Host in one window and join `127.0.0.1` from the other.

## Known limits in v0.18

- **Decks and DJs:** 4 decks and up to 4 DJs per room, plus up to 4 broadcasters. Every DJ can touch every deck: there are no deck assignments. There's one sync master: you can't sync two groups of decks to two different tempos. The host's PC carries everyone's moves and tracks, so its connection matters most.
- **Beatgrids:** detection finds big, steady tempo changes but not gradual drifts, and doesn't find bars (the "1"). Some tracks come out at half or double time (87 instead of 174, say): **½** and **×2** under GRID fix that. Set markers by hand for both: see [Fixing a beatgrid](#fixing-a-beatgrid). A grid can have up to 32 markers, and every bar is 4 beats. Hot cues and play aren't snapped to the beat, except on a synced deck (loops are: see [Loops](#loops)). Quantized loops count bars from the beat you press IN on, not from the grid's bar 1.
- **Loops:** loop rolls are the only slip feature (no slip mode for scratching, hot cues or loops), there's no beat jump (the FLX6's BEAT JUMP pads roll) and no slicer, no fine-adjusting IN/OUT with the jog wheel, and loops aren't saved with the track (hot cues are).
- **Keys:** detection is good but not perfect: on a test library it matched reference tools on about 3 tracks in 4, and most misses were a compatible neighbour (the relative major/minor, or one step round the Camelot wheel). A track gets one key, even if it changes key part-way through.
- **Mixer:** EQ is a 3-band isolator, plus trim and a filter knob per channel that works the filter or one of three sweep FX (echo, noise, wash out), the same for every channel.
- **Effects:** echo, reverb and phaser only, a bank per deck. There's no master bank (the FLX6's CH SELECT on MST does nothing), no effects in the headphone cue, no repeater, no pad FX or Merge FX, and the DDJ-FLX4 and DDJ-400 Beat FX strips aren't mapped (they send other messages than the FLX6's). Effects add level to a mix that may already reach full scale, so watch the master meter.
- **Controllers:** MIDI only. Controllers that only speak HID aren't supported. The step-by-step setup maps what a controller sends, not its lights: a control mapped that way stays dark, and only the built-in mappings light a controller (a control you map again to the message it had keeps its light).
- **CPU:** the screen redraws use more CPU than the audio does, and the broadcast window adds about half again. They run at 60 fps by default. **Settings → General → Screen frame rate** goes from 30 fps up to your monitor's full rate, which costs two to three times as much CPU on a 120–144 Hz monitor. Key lock costs under 2% of one core per deck. A reverb costs about 0.3% of one core in each place it's heard (your speakers, the broadcast feed), an echo or phaser about 0.1%, and an effect that's off and has rung out nothing.
- **Audio driver:** WASAPI shared mode, roughly 10–20 ms of output latency. No ASIO yet.
- **Serato data:** crates are read, but Serato cue points and beatgrids aren't imported yet.
- **Hot cues** have no names or labels; the Drop Matcher's **▶ B** flag is only on your screen and goes when Tandem closes. Each booth saves its own hot cues and edited grids, by the file's content: another copy of a song that isn't the same file (another download or encoding) doesn't share them, and a file whose tags were rewritten while it was on a deck gets them the next time it's loaded. They're kept in `hotcues.json` and `beatgrids.json` beside `crates.json`; one that can't be read is put aside (`hotcues.unreadable-<time>.json`) rather than written over, and the log says so.
- **Library filter:** BPM and key only (not genre, length or date added), one range of BPM, and it isn't kept when Tandem closes. **Mixes with deck** reads the deck once, when you click it.
- **Crates:** a crate remembers each track by where the file is, so a file you move drops out of it. There's no picking several tracks at once: drag them in one at a time (a whole folder can be shared live as it is), and move them within a crate one at a time. Only your own crates can be reordered by hand: folders, Serato crates and lists other DJs share keep their own order (sort them by a column).
- **Sharing live:** up to 500 tracks a list, and only the DJ who shares a list can change it. Lists aren't shared again by themselves in your next room.
- **Recording:** WAV only (no MP3 or FLAC), the master mix only (no separate decks or microphone), at 48 kHz. Each DJ records on their own PC.
- **Security:** traffic isn't encrypted by Tandem itself. Use Tailscale, which is encrypted. The room code is a simple gate, not a password.

## Troubleshooting

- **Can't connect.**
  - Check that the address and room code are right.
  - The host must click **Allow** on the Windows Firewall prompt (or allow `tandem.exe` in firewall settings).
  - Without Tailscale, the host needs TCP 47800 forwarded.
  - **"This room already has 4 DJs":** to join just to stream, tick **Broadcaster only**. A DJ whose connection dropped keeps their seat for 5 minutes while they reconnect.
- **The broadcaster says moves arrive late.** Click the raise button in its TIMING. If it only happens while tracks are being sent, lower **Upload speed limit** (Settings → General) on the host. That limit covers all of a PC's uploads together, so it keeps track transfers from filling the connection that carries the DJs' moves.
- **Controller not listed.** Close other DJ software, replug it, then click **Refresh**.
- **DECK doesn't switch decks.** Run **Settings → Controller → Check the DECK buttons…** and send us the report it saves. See [Checking the DECK buttons](#checking-the-deck-buttons).
- **A control does nothing, or the wrong thing.** Record what the controller sends: close Tandem, double-click **record-midi.bat** (next to `tandem.exe`), type a name for the recording, then press the controls you were asked to, about a second apart. Each message shows up as it arrives. Press Enter when you're done. The file is saved next to `tandem.exe`, and a window opens showing it, ready to send to whoever is fixing the mapping.
- **No sound.** Pick the right devices in **Settings → Audio** and check **Status** there.
- **Logs.** `%LOCALAPPDATA%\Tandem\data\tandem.log`. Settings → General has buttons to open every folder.

## Build from source

You need Rust (stable) and the Visual Studio Build Tools (C++ workload). The C++ compiler builds the vendored time-stretcher.

```
cargo build --release -p tandem      # target\release\tandem.exe
cargo test -p tandem-core            # core tests, including a room test over TCP
```

`tandem-core` is platform-independent and its tests also run on Linux and macOS. Windows builds and releases are produced by GitHub Actions (`.github/workflows/build.yml`). Push a `v*` tag to publish a release.

## License

[PolyForm Noncommercial 1.0.0](LICENSE). The source is available for any non-commercial use. This is intentionally *not* an OSI open-source license, because those can't forbid commercial use.

Tandem includes [Signalsmith Stretch](https://github.com/Signalsmith-Audio/signalsmith-stretch) for key lock and key shift (MIT). See [THIRD_PARTY.md](THIRD_PARTY.md).
