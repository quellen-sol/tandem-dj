# Roadmap

## Round 1 (v0.1): what's in

- **Sync core:** shared clock, event timeline, read heads that chase it, delayed broadcast lane, state digests with automatic resync.
- **Decks:** 2 decks with CDJ-style cue, 4 hot cues, tempo (±6–50%), pitch bend, jog nudge, overview and scrolling waveforms.
- **Mixer:** 3-band isolator EQ, channel faders, constant-power crossfader, per-booth headphone cue.
- **Rooms:** host or join over TCP, with clock sync, round-trip and in-sync display.
- **Tracks:** matched by content hash; missing tracks are transferred automatically for the session.
- **Sharing:** crate sharing with sender and receiver consent and a local consent log.
- **Library:** folders, Serato crates (read-only), Shared with me, search.
- **Controllers:** MIDI learn with 14-bit faders, relative jogs and encoders, and soft takeover.
- **Audio routing:** master, headphones and broadcast to any device or channel pair.
- **Self-test:** `--self-test`, plus `--data-dir` for a second copy on one PC.

## Test plan for you and your buddy

Work through these in order and note anything that fails. `tandem.log` (Settings → General) helps a lot.

1. **Each PC on its own.** Does `tandem.exe --self-test` end with `SELF-TEST PASSED`?
2. **Solo booth.** Add a music folder and load two tracks.
   - Do play, CUE (hold to preview), hot cues and tempo work?
   - Does the controller map with Learn?
   - Do faders pick up correctly?
   - Is headphone cue on the right output?
3. **Connect.** Host on one PC and join from the other, over Tailscale.
   - Does the top bar show the round trip and **✔ in sync**?
4. **Clock check.** Turn on **Sync click** on both and get on a call.
   - Do the clicks line up? Any audible flam is worth reporting.
5. **Same track, both libraries.** Load a track you both have.
   - Does the other booth show it ready without a transfer?
6. **Missing track.** Load a track only one of you has.
   - Does the other booth show "Receiving…" and then play it?
7. **Real B2B.** One mixes in while the other preps, then swap roles. Try touching the crossfader on both controllers.
   - Does soft takeover feel right?
8. **Stream it.** The broadcaster routes **Broadcast feed** to VB-Cable and records it in OBS.
   - Listen back: are the other DJ's cuts and hot cues tight in the recording?
9. **Share a crate.** Share a crate and accept it on the other side.
   - Is the popup clear?
   - Do the files land in `Music\Tandem Shared`?
10. **Stress.** Pull the network cable mid-set.
    - Do both booths keep playing?
    - Can you rejoin?

## Round 2 (v0.2): done

- **DDJ-FLX6 support:** built-in mapping (FLX4 and DDJ-400 too), vinyl scratching with jog calibration, ring pitch-bend nudging, filter and trim, button and pad lights, keep-alive, and saved mappings that pick up new controls.
- **BPM and beatgrid detection,** with beat markers, plus key detection in Camelot notation. Both are cached per file and run in the background with Analyze BPM.
- **SYNC:** tempo and beat match with half/double time, locked tempos, synced decks starting on the beat, and SHIFT + SYNC (or right-click) to return to the deck's own BPM.
- **Key lock** (on by default), semitone key shift and MATCH KEY, using Signalsmith Stretch.
- **Loading onto a playing deck** starts the new track on the beat.
- **Library:** analysed BPM and key columns; "Title - Artist" file names detected; `|` in search means "or".

### v0.2.1

- **Tempo fader responds straight away after SYNC.** It used to wait for pickup (the fader had to reach the synced tempo first), which could take seconds or never happen. Now, whenever the deck's tempo isn't where the fader sits, the fader moves it relatively.

## Round 3 (v0.3): done

- **Beatgrid editing**, Serato-style. Press **GRID** on a deck, then **SET** puts a marker at the playhead. **ADJUST** (±.01/.1/1 BPM, ½, ×2) stretches the grid and **SLIP** (±1/5/25 ms) slides it. Both act only on the section under the playhead.
  - Several markers handle tracks whose tempo changes, and synced decks re-lock at every tempo change.
  - Edits are saved per track (by content hash) and shared with your partner.
- **Bar numbers** on the waveforms and a bar.beat readout. The first marker is bar 1 and the bars before it count down from −1, for counting a track in.
- **SHIFT + CUE** (or right-click CUE) jumps back to the start of the track. Saved FLX6/FLX4 mappings pick it up automatically.
- **Gated hot cues:** a hot cue pressed while paused plays only while held, then snaps back to the hot cue, paused. While playing, hot cues jump as before.
- **Filter mutes at the ends.** The low-pass sweeps down to 20 Hz and the high-pass up to the top of the audio band. The last 10% of travel fades out, so a knob turned all the way is silent.
- Protocol version 5: both booths need this version.

### Test plan for beatgrid editing

1. Load a track whose detected grid is off. Press GRID, pause on the first kick of a bar, and press SET.
   - Does the grid snap there?
   - Is that spot bar 1, with −1, −2 before it?
2. Play it. Where the beats drift away from the kicks, press ADJUST until they line up, then SLIP if they're all early or late.
3. Find a track that changes tempo. Press SET at the change, then ADJUST the new section.
   - Does the first section stay put?
4. Sync another deck to it and play through the tempo change. Do the beats stay locked?
5. Reload the track.
   - Is your grid still there?
   - Does RESET bring back the detected one?
6. In a room: edit a grid on one PC. Does the other PC's waveform follow straight away?

## Round 4 (v0.4): done

- **Loops.** IN, OUT and RELOOP/EXIT, beat loops of ¼ to 32 beats on the beat, and halve/double. They're on every deck's LOOP row and on the FLX6/FLX4/DDJ-400.
  - FLX6 controls: SHIFT + IN for a 4-beat loop, CUE/LOOP CALL ◀ / ▶ to halve and double, and BEAT LOOP pad mode (SHIFT + BEAT JUMP).
  - Loop, pad and button lights follow.
  - Going round is seamless and click-free, with key lock too. Synced decks stay on the beat.
  - Saved FLX6/FLX4 mappings pick up the loop controls automatically.
- **Library sorting.** Click a column heading to sort by title, artist, BPM, key (Camelot order) or time. Click again to reverse, and a third time for the list's own order. The sort is remembered, and the selected track stays selected.
- Protocol version 6: both booths need this version.

### Test plan for loops

1. Play a track and press a beat loop (deck LOOP row, or the FLX6 pads in BEAT LOOP mode).
   - Does it loop on the beat with no click at the join?
   - Is the band on the waveform, and is the pad lit?
2. Press the same pad again: the loop ends and the track plays on. Try ¼ and ½ loops, and switch between sizes while looping.
3. IN, then OUT a few beats later.
   - Does it loop between them?
   - Does RELOOP/EXIT leave the loop, and pressing it again go back?
   - Do ◀ / ▶ (CUE/LOOP CALL) halve and double it?
4. Turn key lock off and on while looping. Any clicks or drift?
5. Sync deck B to deck A, loop deck B, then leave the loop. Are they still on the beat?
6. In a room: loop on one PC.
   - Does the other PC loop at the same moment?
   - Is the broadcast recording clean?

## Round 5 (v0.5): BPM and key detection

- **BPM and key come only from the audio.** A key tag no longer overrides detection, a BPM tag no longer steers it, and tag BPMs aren't shown in place of a detected one.
- **Better BPM.** Dotted and triplet rhythms no longer win over the beat: R&B and jungle that came out at 116 instead of 87/174 are fixed, and 2-step garage stays at 135. Fewer tracks end up with no grid.
  - On a 253-track test library, checked against madmom, Essentia and Spotify's data, the tempo is right (up to half/double time) on 214 of the 229 tracks where the references agree, up from 201.
- **Better keys.** Exactly right on 72% of the tracks where the references agree, up from 55%. Most misses are a compatible neighbour.
- **Tempo changes are detected.** A big tempo change that holds for half a minute or more starts a new grid section.
- Detection results from older versions are redone on the next **Analyze BPM** (edited grids are kept).

### Test plan for detection

1. Press **Analyze BPM** on a list analysed by an older version. Do the BPMs and keys fill in again?
2. Load tracks you know: R&B or hip-hop around 85–95, jungle or DnB, and UK garage.
   - Is the BPM right, or at most half/double?
   - Does the key match what you hear (or a Camelot neighbour)?
3. Load a track that changes tempo part-way through. Is there a second marker at the change, and do synced decks follow it?
4. Load a track you've edited the grid of. Is your edit still there?

## Round 6 (v0.6): broadcast view and frame rate

- **Broadcast view.** A second window for the stream, opened from the top bar. It shows both decks, the mixer and the scrolling waveforms, exactly as far behind the room as the broadcast feed, so a Discord or OBS capture of it matches the sound. Each deck, and the crossfader, shows the name of whoever touched it last. Nothing in it is clickable.
- **Screen frame rate** (Settings → General): 30, 60, 75, 120 or 144 fps, or match the monitor. The default is 60. Until now the screen redrew at the monitor's full rate (144 fps on a 144 Hz monitor), so 60 fps cuts the UI's CPU use by more than half there. Controller moves never wait for the screen.
- No protocol change: v0.5 and v0.6 can share a room.

### Test plan for the broadcast view

1. Host a room and click **Broadcast view**.
   - Does the header read "*you* b2b *partner*"?
   - Does each deck's name pill change when the other DJ touches that deck?
2. Have your partner do something sharp: a hot cue, a cut on the crossfader. Watch the broadcast window, and listen to the broadcast feed (CABLE Output).
   - Does the move appear in the window at the moment it's heard?
3. Discord: share the window (sound off) with CABLE Output as your microphone, and join from a phone or second account.
   - Do picture and sound line up? If not, by roughly how much?
4. Close the broadcast window with its ✕. Does the main window carry on?

## Round 7 (v0.7): level meters

- **Level meters** on the mixer: one per channel, before the fader, and a stereo master meter between them, in dBFS with a one-second peak hold. The broadcast view shows them too, as late as the feed.
- **On the controller:** the DDJ-FLX6, FLX4 and DDJ-400 channel meters show decks A and B. The FLX6's light thresholds were measured on the hardware, so its lights come on at the same levels as the screen's marks. Saved mappings pick the meters up automatically.
- **The controller's lights now go out reliably when Tandem closes.** Closing used to race the last "lights off" messages.
- No protocol change: v0.6 and v0.7 can share a room.

### Test plan for level meters

1. Play a loud track at TRIM's centre.
   - Does the channel meter bounce in the orange, with red on the loudest peaks?
   - Turn TRIM down a little. Does the red stop?
2. Pull the channel fader down. Does the channel meter keep moving while the master meter falls?
3. On the FLX6, do the CH1 and CH2 meters match the screen? Do CH3 and CH4 stay dark?
4. Open the broadcast view and cut a deck with its fader. Does the broadcast window's master meter drop when the cut is heard in the feed, not before?

### v0.7.1

- **All Music** in the library: every track in your folders, Shared with me and your Serato crates in one list, each track once. Search, sorting and Analyze BPM work on it. It's rescanned each time you pick it, while the last list stays on screen.
- Rescanning a list of more than 500 tracks (a crate, or Shared with me after a share arrives) keeps the old list on screen until the new one is ready, instead of cutting it short to 500 while it scans.

## Round 8 (v0.8): crossfader curves

- **Crossfader curve:** **CURVE**, under the crossfader, picks Linear, Constant power, Full centre or Scratch. A small picture beside it shows each deck's volume across the fader.
  - With **Full centre**, a deck playing on its own stays at full volume with the crossfader in the middle. Constant power, the only curve until now, drops it 3 dB there. Constant power is still the default.
  - **Scratch** keeps both decks at full volume until the last 3% of travel, for cuts.
  - The room has one curve, like a club mixer's curve switch: both booths and the broadcast hear the same one. Your booth remembers the curve you last picked and starts on it. Joining a room takes the host's.
- **The browse knob no longer flickers** near the end of a short list. Each tick used to draw one frame with the list scrolled too far.
- Protocol version 7: v0.8 can't share a room with v0.7 or earlier, so both booths need v0.8.

### Test plan for crossfader curves

1. Play one deck alone with the crossfader on its side, then move the crossfader to the middle.
   - With Constant power, does it get a little quieter?
   - With Full centre, does it stay at full volume?
2. Blend two tracks across on each curve. Linear dips the most in the middle; Full centre gets louder there.
3. On Scratch, does the far deck cut in within the first couple of millimetres, with no click?
4. Restart Tandem. Is your curve still picked?
5. In a room: change the curve on one PC.
   - Does the other PC's CURVE follow?
   - Does the broadcast recording change at the same moment?

### v0.8.1

- **Cancel for Analyze BPM.** A **Cancel** button beside "Analysing BPM 12/300" stops the analysis once the tracks it's working on are done; it says "Stopping analysis…" until then. Tracks already analysed keep their BPM and key, and pressing **Analyze BPM** again carries on with the rest.
- No protocol change: v0.8.0 and v0.8.1 can share a room.

## Round 9 (v0.9): records that spin on

- **Spin the record and let go, and it keeps spinning,** like in Serato. A hard backspin on a playing deck runs back for over a second, slowing down, then the track winds back up and plays on. A record flicked on a paused deck coasts to a stop, and you hear it. Touch the platter to catch it.
  - Let go with your hand still, or moving with the music, and nothing changes: drops and cue points stay exact.
  - Lifting your hand off a still FLX6 platter used to nudge a paused deck about 0.1 s, because the platter flicks on a little. It no longer moves the deck.
  - Both booths and the broadcast hear the same spin.
- Protocol version 8: v0.9 can't share a room with v0.8 or earlier, so both booths need v0.9.

### Test plan for spinning records

1. Play a track. Touch the platter, spin it back hard and let go.
   - Does the track keep going backwards, slow down gradually, then wind up and play on?
   - Does it play on from the right place, with no jump or click?
2. Pause a deck. Flick the platter forward and let go. Do you hear the track coast and slow to a stop? Flick it backwards too.
3. While a record is spinning on, touch the platter. Does it stop dead under your hand?
4. Scratch, then let go on a beat with your hand still. Does the track start exactly as before, with no extra slide?
5. On a paused deck, scratch to a kick and lift your hand off. Does the playhead stay on the kick?
6. Backspin hard near the very start of a track. Does it stop at 0:00 without hanging there?
7. In a room: backspin on one PC. Does the other PC hear the same spin, and does the broadcast recording have it?

## Round 10 (v0.10): broadcaster-only booths

- **Join a room as a broadcaster.** Tick **Broadcaster only** in Join a room, on a PC that isn't DJing. That PC plays only the broadcast feed and opens the broadcast window, so Discord can share the window with its sound on, or OBS can capture it, with no virtual cable.
  - A broadcaster can't change anything: no decks, mixer or library on screen, its controller does nothing, and the host ignores anything it sends.
  - It doesn't need the music: the host sends it every track on a deck, including the joining DJ's.
  - Both DJs see who's broadcasting in the top bar. Up to 4 broadcasters per room.
  - If the host leaves, the broadcaster's decks empty and it goes quiet.
- **A broadcaster runs 1000 ms behind the room** (its own setting; a DJ's broadcast delay stays 500 ms), since the joining DJ's moves reach it through the host.
- **TIMING** on the broadcaster shows how long the DJs' moves take to get there. Too close to the delay, it warns (and the top bar does) and offers a longer delay in one click.
- **The upload speed limit covers all uploads together,** not each one, so a host sending tracks to its partner and broadcasters at once can't fill its connection and delay the DJs' moves. Two transfers at once now share it, so each goes at half the speed.
- A third DJ trying to join is told to tick **Broadcaster only**.
- The self-test now runs a room with two DJs and a broadcaster.
- Protocol version 9: v0.10 can't share a room with v0.9 or earlier, so both DJs and the broadcaster need v0.10.

### Test plan for broadcasters

1. Host and join as usual, then join from a third PC with **Broadcaster only** ticked.
   - Do both DJs' top bars show 📡 and the broadcaster's name?
   - Does the broadcaster's window show "*host* b2b *partner*", and the broadcast window open by itself?
2. Load a track on each DJ's PC that the broadcaster doesn't have.
   - Does the broadcaster's DECKS list go from "receiving" to "ready" for both?
3. Play and mix. On the broadcaster's PC, do the sound and the broadcast window match the DJs' moves, 1000 ms late?
4. Discord: share the broadcaster's "Tandem broadcast" window with sound on, and join the call from a phone.
   - Is the sound clean, with no other sounds from that PC?
   - Do picture and sound line up?
5. Plug a controller into the broadcaster and move things. Does nothing in the room move?
6. Check TIMING on the broadcaster during the set, and while a DJ loads a track it doesn't have. Does it stay green? If it turns amber, does the raise button fix it?
7. Close Tandem on the host. Does the broadcaster go quiet and say it's no longer broadcasting?

## Round 11 (v0.11): four decks

- **Decks C and D.** Every room has four decks. **4 decks** in the top bar shows them: A over C on the left, B over D on the right, a four-channel mixer (C A B D) between them, and four scrolling waveforms. It switches on by itself when deck C or D gets a track or starts playing, from either booth.
- **Sync master.** Synced decks follow one master deck, shown as **MASTER**. A tempo change on any synced deck, or the master, carries them all. When the master stops or loads a new track, a synced deck that's playing takes over, so the stopped deck can be prepared without dragging the one you're hearing.
- **Crossfader assign** (◀ • ▶) on every channel: left, through or right. A and C start on the left, B and D on the right. Part of the room, like the curve.
- **DDJ-FLX6:** decks 3 and 4 drive C and D, and mixer channels 3 and 4 and their level meters are mapped. Saved FLX6 mappings move their deck 3 and 4 controls over by themselves, keeping jog calibration and custom controls.
- **Broadcast view** shows decks C and D while either has a track, and so does a broadcaster booth's DECKS list.
- Settings saved by older versions keep working (headphone cues included).
- Protocol version 10: v0.11 can't share a room with v0.10 or earlier, so every booth (broadcasters too) needs v0.11.

### Test plan for four decks

1. Load tracks onto C and D (library **Load to**, right-click, or the FLX6's DECK 3/4 and LOAD).
   - Does the four-deck view come on by itself?
   - Do C and D play, loop, hot cue and scratch like A and B?
2. Sync B to A, then C, then D.
   - Does A show MASTER, and do all three follow it?
   - Move C's tempo fader: do A, B and D all move with it?
3. Stop A while B is playing synced. Does B become the master? Load a new track on A and move its tempo: does B stay put?
4. Put D on THRU (•) and move the crossfader. Does D stay at the same level? Do the crossfader's end letters change?
5. On the FLX6: switch the left side to deck 3.
   - Do the pads, loop buttons, jog and tempo fader drive C, and do C's lights show?
   - Do mixer channels 3 and 4 move C and D, with their meters lit?
   - Switch back to deck 1: does the tempo fader pick up without a jump?
6. In a room: load and play deck D on one PC.
   - Does the other PC switch to four decks and play it too?
   - Does the broadcast window show C and D, on a DJ's PC and on a broadcaster's?
7. Switch **4 decks** off with C and D stopped. Are A and B back to the big layout?

### v0.11.1

- **A stalled connection shows in the top bar.** When nothing has arrived from your partner for 3 seconds (from the host, on a broadcaster booth), the dot turns amber and **⚠ no reply for N s** replaces the round trip, which used to sit at its last value until the room gave up. If the connection comes back within 15 seconds the room carries on; after that it drops, as before.
  - Test: in a room, unplug one PC's network for about 5 seconds. Does **⚠ no reply** appear after about 3 seconds on both PCs, and the round trip come back once it's plugged in?
- No protocol change: v0.11.0 and v0.11.1 can share a room.

### v0.11.2

- **Pressing the browse knob switches between the lists and the tracks.** Turn it on the lists (All Music, folders, Serato crates…) to see each one's tracks, and press it again to go into one and pick a track. **BACK** also goes to the lists. A blue outline shows which side the knob is on, and clicking a list puts the knob on its tracks. Saved FLX6 mappings pick up the press and BACK by themselves, and other controllers can learn them.
  - Test: on the FLX6, press the browse knob, turn to a crate, press again, turn to a track and press LOAD. Does the outline move each time, and does the track load? Does BACK go to the lists?
- No protocol change: v0.11.1 and v0.11.2 can share a room.

### v0.11.3

- **Clear the library search in one click.** While the search box has text, a **✖** sits at its right end: click it, or press Escape while typing, to empty the box. The track you had selected stays selected in the whole list, scrolled into view, and the cursor stays in the box for the next search.
  - Test: search for an artist, pick the third result, then click **✖**. Is the whole list back, with that track still highlighted and on screen? Search again and press Escape: the same?
- No protocol change: v0.11.2 and v0.11.3 can share a room.

### v0.11.4

- **Loop IN and OUT are quantized.** IN goes on the nearest beat, and OUT makes the loop 1 bar, ½ bar, ¼ bar … or 2, 4, 8 bars …, whichever is nearest to when you press it. IN, then OUT about a bar later, is exactly 1 bar, even if you're a little late, and the deck goes round on the beat. While looping, IN moves the start to the nearest beat and OUT sets the length the same way. Turn it off in Settings › General (**Quantize loop IN and OUT**) to loop exactly at the playhead; it's each DJ's own setting. Tracks without a beatgrid loop exactly, as before.
  - Test: press IN off the beat, then OUT about a bar later. Does the green band start on a beat line and end exactly a bar later, with the **4** pad lit? Does OUT about half a bar after IN give ½ bar (the **2** pad)? With quantize off, does the loop start right where you pressed?
- Protocol version 11: v0.11.4 can't share a room with earlier versions, so every booth needs v0.11.4.

### v0.11.5

- **SHIFT + tempo fader moves the fader, not the tempo.** Run out of travel? Hold SHIFT, slide the fader back, let go and keep going the same way, past the fader's range, up to ±50%. It used to jump back by however far you'd slid it. It works the same on synced decks (the synced decks follow as usual) and when your partner has moved the deck. Saved FLX6 mappings pick it up by themselves, and other controllers can learn **SHIFT + tempo fader**.
  - Test: move deck A's tempo fader to the bottom (−8%), SHIFT + slide it back to the centre (the tempo stays at −8%), then move it down again. Does the tempo go on smoothly to −16%? Then press SHIFT + SYNC: does the deck go to where the fader sits?
- No protocol change: v0.11.4 and v0.11.5 can share a room.

### v0.11.6

- **A dropped connection rejoins by itself.** When a joining DJ's or a broadcaster's connection drops, Tandem gets it back into the same room: its top bar says **Reconnecting to … attempt N** (with **Give up**) and it keeps trying for 5 minutes, while the host's says **Waiting for … to reconnect**. The decks play on meanwhile, and a broadcaster's stream doesn't go silent. Once it's back, the decks follow the room again, as after a fresh join, so anything the joining DJ changed while cut off is dropped (since v0.11.16 they come into the room instead: see below). Leaving, or the host closing the room, never starts it.
  - Test: in a room, unplug the joining PC's network for about 30 seconds, then plug it back in. Does it say **Reconnecting to …**, then get back in within a few seconds with its decks following the host's?
- No protocol change: v0.11.5 and v0.11.6 can share a room, but only a v0.11.6 booth rejoins by itself, and a v0.11.5 host takes a booth back only after its old connection times out (15 s).

### v0.11.7

- **Loop rolls on the DDJ-FLX6's BEAT JUMP pads.** Hold a pad and the deck loops 1/16, 1/8, ¼ or ½ beat (top row) or 1, 2, 4 or 8 beats (bottom row) while the track runs on underneath, shown as a dashed line on the waveform. Let go and it carries on from that line, exactly where the track would have been, still on the beat. Press another pad while holding one to switch size; the pad that's rolling lights up. Rolls work over a loop (letting go comes back into it), on synced decks and while scratching, and your partner and the stream hear them exactly as you do. Saved FLX6 mappings pick up the pads by themselves (the FLX4 and DDJ-400 too).
  - Test: switch deck A's pads to BEAT JUMP and, on a playing deck, hold pad 4 (½ beat) for a few bars, then let go. Does the track carry on in time, as if it had never rolled? Hold pad 5 (1 beat), press pad 4 and let it go again: does it go ½ beat, then back to 1 beat?
- Protocol version 12: v0.11.7 can't share a room with earlier versions, so every booth needs v0.11.7.

### v0.11.8

- **No more loading over the music.** Loading onto a deck that's playing and audible in the mix is refused, whether from the library, the controller's LOAD buttons or your partner's booth, with a note at the bottom of the window: *Deck A is playing: pause it or pull its fader down to load onto it.* A deck that's playing but silent in the mix can still be loaded over: its fader at about 10% or below, the crossfader all the way across, its filter turned all the way, or its trim or all three EQs down. If you load just as your partner brings that deck up, whichever happened first wins, on both booths.
- **A loaded track always starts paused** at its start, with sync, loops and rolls off, ready to cue. It used to start playing on the beat if the deck had been playing.
  - Test: play deck A with its fader up and press LOAD on A. Is it refused, with the note? Pull A's fader down and press LOAD again: does the new track sit paused at 0:00?
- Protocol version 13: v0.11.8 can't share a room with earlier versions, so every booth needs v0.11.8.

### v0.11.9

- **Master and headphone level knobs.** The controller's MASTER LEVEL and HEADPHONE LEVEL knobs now set your own master and headphone levels (never your partner's), and the sliders on screen follow them, so the master knob works through your PC's speakers or a headset too. They're mapped on the DDJ-FLX6; on other controllers, Learn them in Settings → Controller. Saved FLX6 mappings pick them up by themselves.
- When Tandem plays through the controller's own sound card, the controller turns that output up and down by itself, so Tandem's level stays put and the sound isn't turned down twice. Tandem knows the sound card by its name ("Line (DDJ-FLX6)"). The mixer says so under the level sliders, and Settings → Controller says what each knob does with your audio settings.
  - Test: with Speakers (master) on your PC's speakers, turn the FLX6's MASTER LEVEL knob. Does the master slider follow it (after you turn the knob past the slider, if you'd moved the slider on screen)? Then pick "Line (DDJ-FLX6)" for Speakers: does the knob change only the FLX6's own volume, with the slider staying put?
- No protocol change: v0.11.8 and v0.11.9 can share a room.

### v0.11.10

- **Small screens.** Tandem now fits laptop screens. It opens maximised when its usual window doesn't fit, and goes down to a 1080p laptop at 175% display scaling. On a short window the library gets less height first, then the two decks switch to compact panels with a shorter mixer: each channel's knobs beside its fader, and your headphone and master levels (with the level knobs' notes) under **🎧 LEVELS**. Every scrolling waveform stays on screen; with four decks on a very short window, the deck controls scroll instead.
- Drag the library's top edge to set its height yourself: Tandem keeps it from then on, but the library never covers the waveforms. On a narrow window the top bar keeps the room's address and clock spread in the hover text of the room name and round trip.
  - Test: on a laptop at 150% display scaling (or a window about 1280 × 640), are both waveforms moving, and do every deck control, the mixer and the library still work? Does **🎧 LEVELS** open your headphone and master levels? Switch on **4 decks**: are all four waveforms there?
- No protocol change: v0.11.9 and v0.11.10 can share a room.

### v0.11.11

- **The Denon SC Live 4 maps itself, and its ROLL pads roll.** Press ROLL and hold a pad: the deck loops 1/16, 1/8, ¼ or ½ beat (top row) or 1, 2, 4 or 8 beats (bottom row) while the track runs on underneath, as on the FLX6, and the pad lights up. HOT CUE gives hot cues (SHIFT + pad clears one) and LOOP gives beat loops of ¼ to 32 beats; each side keeps its own mode, and SLICER leaves the pads as they were. SHIFT + CUE, SHIFT + SYNC, SHIFT + tempo fader, the browse press, MASTER and the headphone level work too. A hand-made SC_LIVE_4.json becomes the built-in mapping by itself, keeping its jog calibration. Not yet tried on the hardware.
- Other controllers whose SHIFT and pad mode buttons don't change what they send can learn **SHIFT** and **Pad mode**: hold SHIFT or pick the mode before learning a control, and it does that only with SHIFT, or only in that pad mode.
  - Test (on the SC Live 4, in computer mode before opening Tandem): press ROLL on the left and hold pad 4 on a playing deck A for a bar, then let go. Does it stutter ½ beat and carry on in time, with ROLL and the pad lit? Press HOT CUE: are the pads hot cues again, with the right side unchanged? Does SHIFT + pad clear a hot cue?
- No protocol change: v0.11.10 and v0.11.11 can share a room.

### v0.11.12

- **A track on its way carries on after the connection drops.** If the link drops while a track is being sent (either way, or to a broadcaster), the transfer pauses instead of failing, and the deck says **paused at N% until the link is back**. Once you're back together it carries on from there (**resumed at N%**) instead of starting over, and the deck that was waiting comes in exactly where the room is. Shares carry on too.
  - Test: load a track your partner doesn't have. While their deck says **Receiving this track… N%**, unplug the joining PC's network for 20 seconds. Does it say paused, then carry on from about where it stopped once the PC is back, with the deck coming in playing in time?
- No protocol change: v0.11.11 and v0.11.12 can share a room, but a transfer with a v0.11.11 or older booth starts over.

### v0.11.13

- **Resumed transfers no longer stall on Windows after a connection goes quiet.** When the link went silent (Wi-Fi gone, rather than the connection closing) and the booth got back in, the old transfer could stay stuck on its dead connection for 30 seconds, and the resumed one waited behind it: the joining DJ's download could stall for up to half a minute, and the host could give up on the joining DJ's track until the link next dropped. Now the resumed transfer takes over at once and the stuck one can't touch the file. A stuck upload also no longer shows as failed in the transfers list while the resumed one carries on.
- v0.11.12's build was never published (its Windows tests failed on this), so v0.11.13 is the first build with resumable transfers: see the v0.11.12 notes above.
  - Test: as for v0.11.12, but turn off the joining PC's Wi-Fi for 20 seconds instead of unplugging the cable. Does the track carry on within a few seconds of it reconnecting, on both PCs?
- No protocol change: v0.11.12 and v0.11.13 can share a room.

### v0.11.14

- **Channel CUE on the FLX6 plays in your headphones.** With **Headphones (cue)** left on Off, the cue had nowhere to go: only MASTER CUE worked, because the FLX6 does that by itself. Now, when the master plays through a DDJ-FLX6, FLX4 or DDJ-400 and no headphone output is picked, the headphones go to its jack (channels 3/4; Settings shows **Auto**).
- **The HEADPHONES MIX knob blends cue and master on the controller.** Those controllers mix their headphones in hardware, so Tandem now sends their jack only the cued decks: the knob goes from your cue to the master, and MASTER CUE adds the master. Before, Tandem mixed the master in a second time from the same knob. The **phones: cue ↔ master** slider on screen is greyed out there, and Settings → Controller says what the knob does. Through any other sound card the knob and slider set Tandem's mix as before.
- Pressing CUE with no headphone output shows a reminder in the status bar.
  - Test (FLX6, master through the FLX6, Headphones on Auto): play deck 1 with its fader down and CH1 CUE on, and deck 2 with its fader up. Sweep HEADPHONES MIX from CUE to MASTER: does it go from deck 1 to deck 2? (Checked on the laptop's FLX6 with a test build.) On a four-deck FLX6, does CH3 and CH4 CUE work the same?
- No protocol change: v0.11.13 and v0.11.14 can share a room.

### v0.11.15

- **Switching decks on the FLX6 no longer makes the tempo jump.** One tempo fader drives decks 1 and 3 (or 2 and 4). Move it on deck 3, switch back to deck 1, and deck 1's first move used to jump by however far the fader had gone on deck 3. Now, after a DECK switch, the fader moves the deck you switched to by exactly as much as you move it, starting from that deck's own tempo, as it does after SYNC. The fader then usually doesn't sit where that deck's tempo is; the screen shows the real tempo, and **SHIFT + SYNC** puts the deck back on the fader. Saved FLX6 mappings pick it up by themselves.
  - Test (four-deck FLX6): set deck 1 to −4% with the tempo fader, press DECK to switch to deck 3 and push the fader up to +4%, then switch back to deck 1 and nudge the fader up a little. Does deck 1 go up a little from −4%, with no jump? Does deck 3 stay where you left it?
- No protocol change: v0.11.14 and v0.11.15 can share a room.

### v0.11.16

- **Moves made while cut off come through.** When the joining PC's connection drops and it gets back in, what you both did meanwhile is now in the room on both PCs, at the moment it was done. On a control you both touched, whichever move came later wins, whoever made it. A deck your partner started while you were apart comes in playing from where it would be by now, and a fader they moved jumps to where they left it. A load onto a deck the other DJ had playing out loud by then is refused, with the usual note. **Give up**, then joining the same room again within 5 minutes, brings your moves too.
  - Test: in a room, unplug the joining PC's network. While it says **Reconnecting…**, move the crossfader on the host and deck A's fader on the joining PC, then plug it back in. Once it's back, do both PCs show both moves?
- Protocol version 14: v0.11.16 can't share a room with earlier versions, so every booth needs v0.11.16.

### v0.11.17

- **The Hercules DJControl Inpulse 200 MK2 maps itself.** Pick it in Settings → Controller: the left side is deck A and the right side deck B. PLAY, CUE, SYNC, LOAD, the jog wheels, the tempo faders, GAIN, HIGH, LOW, FILTER, the volume faders and crossfader, the headphone cue buttons, the BROWSER knob and the MASTER and HEADPHONES knobs all work, and the lights on PLAY, CUE, SYNC, LOOP, the headphone cue buttons and the hot cue pads follow Tandem. In HOT CUE mode the four pads are hot cues 1 to 4 (SHIFT + pad clears one). LOOP starts a 4-beat loop and leaves it again, ½ and X2 halve and double it, and with SHIFT they are loop IN and OUT. SHIFT + CUE, SHIFT + SYNC and SHIFT + tempo fader work as on the FLX6, and SHIFT + pressing BROWSER takes the knob to the lists. The STEMS, FX and SAMPLER pads do nothing in Tandem.
- **It hasn't been tried on the hardware yet.** Hercules publishes no MIDI list for the MK2, so the mapping comes from mappings and programs other people made with one, read against Hercules' list for the first Inpulse 200. Which way the tempo fader runs and how many steps the jog wheel counts per turn are taken from its sibling models, so calibrate the jog wheel first (Settings → Controller → **Calibrate…**, with your hand on top of the platter). [controllers/hercules-djcontrol-inpulse-200-mk2.md](controllers/hercules-djcontrol-inpulse-200-mk2.md) says where each control's message came from, how sure it is, and what to check.
  - Test (on an Inpulse 200 MK2, with DJUCED and Serato closed): does Settings → Controller list "DJControl Inpulse 200 Mk2", and do PLAY and CUE work and light up on both sides? Move a tempo fader down, towards +: does the BPM rise? Set a hot cue with pad 1, then press SHIFT + pad 1: does it clear, and does the pad's light go out? Press LOOP on a playing deck, then ½, X2 and LOOP again: does it loop 4 beats, halve, double and leave? The notes file has the full list of 17 checks.
- **For adding the next controller:** a `controller-profile` skill for Claude Code (in `.claude/skills`) researches a controller's MIDI messages and lights from several sources, then writes the mapping, its tests and a notes file like the one above. `cargo run -p tandem-core --example preset_table -- "<port name>"` prints a built-in mapping to check, and with `--json` a mapping file to try on a Tandem that doesn't have it built in yet.
- No protocol change: v0.11.16 and v0.11.17 can share a room.

## Round 12 (v0.12): rooms of up to four DJs

- **Up to four DJs in a room:** the host and up to three who join. Everyone works every deck and the whole mixer, and everyone hears every move.
  - Everything goes through the host: each DJ's moves, tracks and shares reach the others from the host's PC, so only the host needs to be reachable, as before.
  - A track only one DJ has reaches all the others through the host, the way a joining DJ's always reached a broadcaster.
  - Moves between two DJs who both joined take both of their trips to the host, so they arrive about a round trip late instead of half of one. The broadcast still has them exactly where they were made.
  - The host's top bar shows each DJ with their own light and round trip; everyone else's shows the other DJs by name and the round trip to the host. The broadcast window names everyone: "*A* b2b *B* b2b *C*".
  - A fifth DJ is told **This room already has 4 DJs** and can tick **Broadcaster only** to stream it instead. Up to 4 broadcasters still fit alongside.
- **A share goes to every other DJ,** and each accepts or declines for themselves. Between two DJs who both joined, the host passes the tracks on without keeping them, whether or not it accepted.
- **A dropped connection, per DJ.** Each joining DJ whose connection drops gets back in by itself, as before, and the room keeps their seat while it waits. What they did meanwhile reaches every DJ, not just the host. A DJ who joined leaving doesn't end the room for anyone else; the host leaving still closes it.
- **A track that's still on its way to the host no longer shows as failed** on a broadcaster or a joining DJ: their download waits and asks again until the host has it.
- **Fixed:** a resync could apply some of your own recent moves a second time (a jog nudge from just before it could move the deck twice).
- The self-test now runs a room with four DJs and a broadcaster, and checks that a fifth DJ is turned away.
- Protocol version 15: v0.12 can't share a room with v0.11 or earlier, so everyone in the room, broadcasters included, needs v0.12.

### Test plan for four DJs

1. Host on one PC and join from three others.
   - Does the host's top bar show each DJ with a green light and a round trip?
   - Does each joining DJ's top bar show the other three by name?
   - Does a fifth PC trying to join as a DJ get "This room already has 4 DJs"? Does it get in with **Broadcaster only** ticked?
2. Each DJ loads a track only they have onto a different deck. Does every PC get every track, "receiving" then ready?
3. Mix with all four.
   - Do two DJs who both joined hear each other's moves promptly, about a round trip to the host late?
   - Is every cut on time in the broadcast?
4. Share a crate from a joining DJ.
   - Do the other three each get the popup?
   - Have another joining DJ accept and the host ignore it. Do the tracks arrive, and does the host's `Music\Tandem Shared` stay empty?
5. Unplug one joining DJ's network for 20 seconds while the others keep playing.
   - Does the host say **Waiting for *name* to reconnect…** while the rest carry on?
   - Once it's back, does every PC have what that DJ did meanwhile, and that DJ what the others did?
6. Have one joining DJ leave. Do the others carry on, and can someone else join in their place?

### v0.12.1

- **record-midi.bat records what a controller sends,** for fixing a mapping from afar. It's next to `tandem.exe` in the zip. Double-click it with Tandem closed, type a name, press the controls you were asked to, then press Enter. Each message shows up as it arrives, and they're all saved to a text file next to `tandem.exe`. The window then opens showing the file, ready to send. It works with an older `tandem.exe` too, so it can be sent on its own.
- **The recorder listens to the right controller:** one Tandem has a mapping for before any other MIDI device. It sends nothing to a controller unless it's a Pioneer, which needs its keep-alive.
  - Test: with Tandem closed and a controller plugged in, run record-midi.bat, type `test` and press a few buttons. Does each press show up? Press Enter: does `test.txt` next to `tandem.exe` hold the same lines, and does a window open showing it? Run it again with the same name: is the new one saved as `test-2.txt`? With Tandem open, does it ask you to close Tandem first?
- No protocol change: v0.12.0 and v0.12.1 can share a room.

### v0.12.2

- **Fixed: a fast cut on a joining DJ's controller could leave the crossfader (or any fader) stuck partway,** not following the hardware until it was swept back past that point. Each joining PC re-checks its clock against the host's about once a second, and a check that put it a few milliseconds earlier made the next move look older than the one before. The room kept the earlier value, and the controller let go as if someone else had moved it. Moves now never go back in time: after such a check they wait on the last time, for at most half a second, until the clock catches up. The host's own controller was never affected.
  - Test: join a room with a controller and make fast crossfader cuts, edge to edge, for a few minutes. Does the on-screen crossfader always end where the hardware is, on your PC and the host's?
- No protocol change: v0.12.0, v0.12.1 and v0.12.2 can share a room. The fix is on the joining DJ's side, so joining DJs need v0.12.2 for it.

## Round 13 (v0.13): your own crates, shared live, and resync

- **⟳ Resync folders** looks again for songs added, changed or removed since Tandem started, in your folders, Shared with me, your crates and Serato's (Serato's **Rescan crates** does the same). The lists stay on screen while it looks, then the status bar says how many tracks came and went.
  - Test: with Tandem open, copy two new songs into one of your music folders and delete one. Click **⟳ Resync folders**. Does the status bar say *2 new, 1 gone*, and does the folder's list show the new songs?
- **Your own crates.** **➕ New crate** under MY CRATES, then drag tracks onto it from any list, or right-click a track → **Add to crate**. Right-click a crate to rename, share or delete it, and a track in it to take it out. Crates keep the order you added tracks in, live in `crates.json`, and never touch your files. The browse knob moves through them too.
  - Test: make a crate, drag three tracks onto it from different folders, then restart Tandem. Is it still there, in that order? Remove one: is the file still in its folder?
- **Share a crate live with the room.** **Share…** above a crate's tracks (or a folder's, or a Serato crate's) now offers **📡 Share it live** as well as sending copies. The other DJs see the list under **SHARED LIVE IN THIS ROOM** and can load any track from it onto any deck, from the screen or the controller. Nothing is copied until someone loads a track: that one track then comes over from its owner, as any track a DJ loads does, and goes when Tandem closes. Tracks you add or take out, a rename and a resync reach the others within a second or so, and BPMs you analyse every 10 seconds. It lasts until you stop sharing it or leave, carries on through a dropped connection, and reaches DJs who join later; broadcasters don't get it. Up to 500 tracks a list.
- A track its owner hasn't analysed comes over to the DJ who loaded it first and is analysed there, so it lands with a beatgrid and key, like a track from their own library.
- A DJ back from a dropped connection sends their lists again, but the host passes on only the ones that changed meanwhile: the lists go on the same connection as the moves, so the others' moves don't wait behind a list they already have.
- The self-test now shares a list live and loads a track from it through the host.
- Protocol version 16: v0.13 can't share a room with v0.12 or earlier, so everyone in the room, broadcasters included, needs v0.13.

### Test plan for crates shared live

1. Host on one PC and join from two others.
2. On a joining PC, make a crate of five tracks, at least one never analysed (no BPM), and **Share… → Share it live**.
   - Do the other two see it under SHARED LIVE IN THIS ROOM, named after the crate and its DJ, with its five tracks, and nothing in their transfers?
3. On the other joining PC, load an analysed track from it onto deck A, and the unanalysed one onto deck B.
   - Does deck A load at once and say **Receiving this track…** until it arrives, on every PC?
   - Does deck B say it's loading, then load with a BPM and key once the track has arrived?
   - Do the two tracks play in step on every PC, and on a broadcaster?
4. Drag two more tracks onto the shared crate, and rename it. Do the others see both within a couple of seconds?
5. Unplug the sharing PC's network for 20 seconds. While it's out, click **Stop sharing**. Once it's back, has the crate gone from the others' libraries, with the tracks on the decks still playing?
6. Share it again and have that DJ leave the room. Does it go from the others' libraries?

## Round 14 (v0.14): effects

- **A bank of three effects on every deck,** after the channel fader and the crossfader: ECHO, REVERB and PHASER, each slot with its own on/off and depth, and one BEATS value (1/16 to 32 beats) per bank, timed by the deck's BPM. Slots run in series, 1 → 2 → 3.
  - **Part of the room,** like the EQ: your partners and the broadcast hear exactly what you hear, and the broadcast has every effect move where it was made.
  - **Switching an effect off lets its tail ring out;** turning its depth down silences it at once. Close the fader or cut the crossfader and an echo rings on: echo out of a track.
  - Your headphone cue hears the deck without its effects.
- **The FX strip,** under the scrolling waveforms and above the library, has every deck's bank: click a name to switch it on (it lights in the deck's colour), pick the effect, set the depth, step BEATS. **FX** in the top bar opens and closes it. Open, it pushes the library down, never under its least; on a window too small for it, each deck's effects show in the corner of its waveform instead. A deck with an effect on shows **FX** in its header, and the broadcast view names the effects that are on under each channel.
- **The DDJ-FLX6's Beat FX strip works:** FX SELECT, CH SELECT (CH1–4 are decks A–D; MST does nothing yet), BEAT ◀ ▶ and their lights, LEVEL/DEPTH and ON/OFF with its light. Saved FLX6 mappings pick it up (preset version 13). Other controllers can learn the FX unit functions.
- Effects cost little: a reverb about 0.3% of one core where it's heard, an echo or phaser about 0.1%, and one that's off nothing.
- The self-test switches effects on and checks every booth renders them the same.
- Protocol version 17: v0.14 can't share a room with v0.13 or earlier, so everyone in the room, broadcasters included, needs v0.14.

### Test plan for effects

1. **Solo, with a track playing.**
   - Click ECHO on deck A. Does it repeat on the beat, every BEATS? Step BEATS with ◀ ▶: does the echo follow, without a click? Move the tempo fader while it echoes: does it stay on the beat?
   - Pull deck A's fader down, then switch the echo off: does the tail ring on and die away?
   - Turn the depth down while it echoes: does it go quiet at once?
   - REVERB: up to half depth, is it under the dry sound? At full depth, is it reverb alone? Does a longer BEATS ring longer?
   - PHASER: does the sweep line up with the beat (one sweep per BEATS)? At depth 0 is it the dry sound?
   - With all three on, loud: does the master meter stay out of the red more often than not? (Effects add level; tell us if it's too much.)
   - Switch a slot from ECHO to REVERB while it's on: does the echo ring out?
2. **On the DDJ-FLX6** (decks A and B playing):
   - Power the FLX6 on, start Tandem, press FX SELECT round both units. Does no depth on screen change?
   - Press CH SELECT on FX1 round its channels (CH2, CH4, MST, CH3, CH1). Does ON/OFF work the right deck's slot each time, and nothing on MST?
   - With FX1 on CH1 and slot 1 off, turn LEVEL/DEPTH: does slot 1's slider follow? Turn it right down, press ON/OFF, turn up: does the effect come in from nothing?
   - Turn the slider on screen to 80% while the slot is on, then turn the knob from the bottom: does nothing happen until the knob reaches 80%?
   - Move FX SELECT to another slot, turn the knob, come back: does the first slot's depth stay where it was until the knob reaches it?
   - Does ON/OFF flash while its slot is on and go steady when off? After FX SELECT moves, does the new slot's light show its own state?
   - BEAT ◀ ▶: do the BEAT lights show 1/4 … 32 (3/4 on its own light, 2 lighting 1 and 4, 1/16 and 1/8 blinking 1/4)? On MST, are they all dark?
   - SHIFT + ON/OFF, SHIFT + BEAT, MERGE FX and the PAD FX pads should do nothing in Tandem.
   - Close Tandem: do the BEAT lights go dark and ON/OFF stop flashing?
3. **Together, with a broadcast.**
   - One DJ switches an echo on; does the other hear it, and the broadcast have it on the beat?
   - Both DJs work the same slot (one on screen, one on the FLX6): does the knob wait for pickup rather than jump?
   - Leave an echo ringing on a deck with its fader down and load a new track onto it: is the load allowed, and does the tail ring on?
4. **Small screens.** At 1280 × 641 (1080p at 150%): is the strip there with two decks, and with four decks are the effects shown on the waveforms? Click **FX** in the top bar: does the strip close and the library grow, with the playing decks still marked **FX**, and is it still closed next time Tandem starts?

## Round 15 (v0.15): setting up a controller step by step

- **Settings → Controller → Set up step by step…** goes through a controller one control at a time: "Press PLAY/PAUSE", "Slide the channel fader all the way down, then all the way up". You press or move the control and Tandem goes on to the next by itself. A drawing of a controller shows where each control is.
  - First it asks what the controller has: two decks, two with DECK buttons for decks 3 and 4, or four; 8 or 4 pads; which sections (effects start left out). With controls mapped already, it asks whether to skip those or go through everything again.
  - **Space** skips, **Shift + Space** skips the rest of a group, **Backspace** goes back, **Delete** unmaps, **Esc** closes and asks whether to keep what's mapped. Click a group in the list to go to it.
  - It says what it heard and why it didn't take it: a knob where a button was wanted, a fader not left at its end, a control already used for something else (with a button to use it here instead).
  - The last page lists what isn't mapped and has a **Try it** box that says what the control you touch does now. Nothing is saved before **Save and close**, and the old mapping is kept beside the new one as `.json.bak`.
  - While it's open, the controller plays nothing in the room.
- **It works these out, so nobody ticks boxes:** which way each fader and knob runs; how a jog wheel and the browse knob count and which way; a jog wheel's second message from its edge, and its ticks per turn; whether SHIFT and the pad modes change what the controller sends, or Tandem has to keep track of them; and the same for the DECK buttons.
- **Decks that take turns.** On a controller whose DECK button changes nothing it sends (the Denon SC Live 4), decks A and C can now share one side's controls, and B and D the other's: Tandem keeps track of the DECK button itself. One button for both of a side's decks switches back and forth, and lights while the side is on C or D. Only the setup makes such a mapping so far; the SC Live 4's built-in mapping still has decks A and B only.
- **The mapping list** in Settings → Controller is grouped by part of the controller, each group folded with "n of m mapped", and has the SHIFT + pad hot cue clears, which could only come from a built-in mapping before. A control with several messages (a jog wheel's top and edge) shows them all.
- No change to the room or the mapping files' format: v0.15 shares rooms with v0.14, and older mapping files load as they are.

### Test plan for the controller setup

Not yet tried on a controller: the tests replay the built-in Pioneer, Denon and Hercules mappings through it as pretend controllers.

1. **On the DDJ-FLX6, from nothing.** Copy your mapping file somewhere safe, then in Settings → Controller choose **Set up step by step…**, "Two decks, each with a DECK button", 8 pads, and "Go through every control again".
   - Does every step take the control it names at the first try, and go on by itself? Which steps didn't?
   - SHIFT: is it taken at the first step, and are SHIFT + CUE and SHIFT + SYNC taken as controls of their own (no "SHIFT +" in the line under the drawing)?
   - Jog wheel by its edge: with your hand still on top, does it tell you to let go rather than take the top's message for the edge's?
   - Jog wheel: hand on top, then turned by the edge. Does it say "counts around 64" both times, and count about 6,400 ticks for one full turn?
   - Tempo fader left at +: is it taken, and not marked "inverted"? Is the channel fader?
   - Does a fader you're still moving when the step changes get left alone, and does pressing PLAY again at the CUE step say it's already used?
   - Pads: HOT CUE, then SHIFT + each pad, then BEAT LOOP mode, then BEAT JUMP mode for the rolls. Are all taken?
   - DECK 3: after pressing it, do deck C's steps take the left deck's controls without asking whether the decks share them?
   - On the last page, does **Try it** name each control you touch? After **Save and close**, does the controller play as it did with the built-in mapping (lights aside: the setup maps no level meters, and the Beat FX strip isn't part of it)? Is the old file there as `.json.bak`?
   - Put your own mapping file back afterwards, or click **Reset to built-in mapping**.
2. **On the DDJ-FLX6, with the built-in mapping.** Open the setup and choose "Skip the controls that are mapped": is it asked for the pitch bend buttons only (the one thing the built-in mapping lacks)? Skip them and save: is the mapping unchanged?
3. **On a controller without a built-in mapping** (any MIDI controller, or a keyboard for the buttons).
   - Do the questions on the first page make sense for it? Is anything it has missing from the steps, or asked for that no controller has?
   - Are the words in the steps the ones printed on it? Tell us which weren't.
   - Does the drawing help find the control, or mislead?
4. **On the Denon SC Live 4** (with Nerg): choose "Two decks, each with a DECK button". After the DECK step for deck C, does the first control ask whether decks A and C share their controls? After saying yes, are the rest of deck C's controls filled in, and mixer channel 3 asked for? Saved: does DECK switch the left side between A and C, with the button lit on C?
5. **Small screens.** At 1280 × 641 (1080p at 150%): does the whole window fit, buttons included?

### v0.15.1

- **Settings → Controller → Check the DECK buttons…** finds out what a controller's DECK buttons send, for the Denon SC Live 4 owner whose DECK does nothing in Tandem. It asks for PLAY, LOAD and DECK on each side, one at a time (PLAY before DECK, after one press and after the second), then the mixer's channel 3 and 4 faders, and moves on by itself after each press. While it's open the controller plays nothing in the room.
  - **What it tells apart:** a controller that leaves deck switching to the software (after DECK it sends what it sent before), one that switches decks itself (after DECK a side sends on another MIDI channel, as the FLX6 does), and a DECK button that sends nothing. It says which in a sentence or two, with the details and every message underneath.
  - **Switches decks itself:** **Map decks C and D** copies the side's controls to the channel it heard, and mixer channels 1 and 2 to where channels 3 and 4 were heard, so DECK works at once. It says what it couldn't map, and **Undo** puts the mapping back.
  - **On the SC Live 4** it also asks the left jog wheel's screen to show deck 3 (with Mixxx's messages) and asks the DJ whether it did, so Tandem can show there which deck a side is on.
  - The report is saved as `deck-check-<date>.txt` in the data folder and written into the log; **Copy report** puts it on the clipboard.
- **If DECK changes nothing the controller sends,** the check points to v0.15.0's **Set up step by step…**, which can map it: a test goes from the SC Live 4's built-in mapping, skipping what's mapped, and ends with DECK switching both sides, mixer channels 3 and 4 on decks C and D, and every built-in control and light kept.
- **Setup and check don't overlap:** opening the setup closes the check.
- **Why the SC Live 4's DECK does nothing:** the built-in mapping binds nothing to DECK and has no decks C and D. Mixxx's mapping (tested on a unit) and Traktor's both have DECK change nothing the unit sends, so the software must switch decks; the owner thought the unit switches them itself, which it does without a computer. Research and what to build: [controllers/denon-sc-live-4.md](controllers/denon-sc-live-4.md).
- System exclusive messages now reach Tandem (the check records them); the mapping ignores them as before.
- No protocol change: v0.15.1 shares rooms with v0.14 and v0.15.0.

#### Test plan for the DECK button check

Nothing here has been tried on a controller yet: the check was tested with a pretend one.

1. **On the Denon SC Live 4**, in computer mode before opening Tandem: Settings → Controller → **Check the DECK buttons…**, then **Start**.
   - Does each press move it on by itself, with "Got it."? Did any step need **It sent nothing**?
   - At the jog wheel screen step, did the left screen show 3? Does it show 1 again after answering?
   - What does the last page say? Click **Copy report** and send it over, or send the `deck-check-….txt` file (**Show the file**).
   - Afterwards, does the controller play the room as before?
2. **On the DDJ-FLX6** (it switches decks itself: deck 3 is MIDI channel 3): does the check say so, "channel 3 instead of 1" on the left? **Map decks C and D** shouldn't be offered (the mapping has decks C and D already).

## Round 16 (v0.16): the sync master, controllers, eject and saving tracks

- **MASTER buttons.** Every deck has a MASTER button, on screen and on the DDJ-FLX6 (hold BEAT SYNC on a DDJ-400), lit on the deck the others are matched to. The first track played becomes the master; MASTER on another deck moves it, and synced decks follow the new one.
  - **SYNC lights both decks.** SYNC on a deck lights its SYNC and the master's. On a master nobody follows, SYNC does nothing: press it on another deck, or MASTER on another deck first.
  - **SYNC off goes back to the track's own BPM,** whatever the tempo fader says. From there the fader moves the tempo by exactly as much as you move it, with no jump. SHIFT + SYNC still puts the deck back on the fader.
  - **Handover.** When the master stops, runs out, is ejected or gets a new track, a synced deck that's playing takes over, or else the deck playing longest. The old master leaves the group then, so a stopped deck can be prepared without dragging the one you're hearing; one deck left on its own isn't synced any more, and keeps its tempo.
  - **MATCH KEY matches the master,** synced or not, and is greyed out on the master or when the master's key isn't known. Green keys compare with the master too.
  - **FLX6: SHIFT + MASTER no longer turns sync off, and SHIFT + SYNC now does.** Saved mappings pick both up by themselves.
- **SHIFT + LOAD ejects** the track from that LOAD button's deck, for everyone in the room. A deck the room can hear can't be ejected ("Deck A is playing: pause it or pull its fader down to eject it."). The deck's fader, knobs, effects and tempo stay; its hot cues and loop go with the track. A track you were still loading onto the deck doesn't land on it. Right-clicking a deck's letter beside **Load to** does the same. It's in the built-in DDJ-FLX6, DDJ-FLX4/DDJ-400, SC Live 4 and Inpulse 200 MK2 mappings (saved ones pick it up), in Learn and in the step-by-step setup.
- **Several controls on one action.** Settings → Controller lists each control on its own line with its own ✖, invert and 1/127 style; **+ Add** beside **Learn** adds one (Learn replaces them all). Two faders on one action each pick it up, a second tempo fader moves the tempo from where it is, and what two buttons hold ends with the last one let go. The step-by-step setup takes another control with **A**.
- **Reset one control.** A row that isn't as the built-in mapping has it shows **Reset**, and its group says how many are changed. It puts that one action back and touches nothing else. **Reset the whole mapping…** asks first and says it clears the jog calibration too.
- **Jog wheels: the platter (scratch) and the edge (nudge) are separate controls;** a wheel with one message for both keeps one, and its touch sensor decides. A platter without a touch sensor holds the record by turning. The FLX6's jog is unchanged: a 25-minute recording of one replays bit for bit.
  - **Learn works out how a wheel counts,** recognises or refuses a wheel that sends its position, and never takes a wheel for a button. Until now it took every wheel to count around 64, so a wheel that counts 1 and 127 (the SC Live 4's, by Traktor's mapping) only went one way, much too fast. Saved mappings get a wrongly learned encoding back.
  - **Settings → Controller → Check the jog wheels…** asks for touch, platter, edge, one full turn and a flick; says whether the mapping fits; fixes it, with Undo; and saves a report.
  - **The SC Live 4's jog is read both ways its sources give** (ticks or a position): the check will say which is right. See [controllers/denon-sc-live-4.md](controllers/denon-sc-live-4.md).
- **Save a track off a deck:** drag a deck's overview or scrolling waveform onto a crate or ➕ New crate. Your own file goes in, matched by content, never a session copy of another DJ's track. Dragging out of an overview never seeks, Escape cancels, and MY CRATES opens while you drag.
- **DECK works on the Denon SC Live 4.** A DJ's check on the unit confirmed that it leaves deck switching to the software, so the built-in mapping (preset 14) now does it: DECK switches the left side between decks A and C and the right between B and D, LOAD included; mixer channels 3 and 4 are C and D's; and each jog wheel's screen shows the deck its side is on.
  - **Saved mappings pick it up by themselves,** with the DJ's own controls and calibration kept and carried over to C and D. A DECK button learned as something on deck C or D becomes DECK again (that DJ's left one played deck D); one used for anything else is left alone.
  - **Learn** on a side whose decks take turns makes a control that takes turns too.
- **The DECK button check no longer takes the wrong button.** On that unit it took a brushed jog wheel for DECK and CUE for PLAY, and said the left side switches decks itself. Now a control the mapping knows as something else isn't taken: it says what it was, with **That was it** to take it anyway, and a wrong button after DECK is never read as a verdict.
- Protocol version 18: v0.16 can't share a room with v0.15 or earlier, so everyone in the room, broadcasters included, needs v0.16. An older Tandem doesn't know the new controls: it falls back to the built-in mapping with a mapping file v0.16 saved.

Nothing here has been tried on a controller or by hand yet, apart from the DECK messages.

### Test plan for the sync master

On the DDJ-FLX6, on your own:

1. Load A and B, play A: is A's MASTER lit, and only A's? Press SYNC on A: does nothing happen?
2. Press SYNC on B: do both SYNC buttons light, on the controller and on screen? Start B: is it on the beat?
3. Press MASTER on B: does its light move, with nothing to hear? Press it on A: back?
4. Move either tempo fader: do both decks move?
5. A's fader at +3%, press SYNC on A (off): does A go to 0.00%? Push the fader up 1%: exactly +1.00%, with no jump?
6. Switch the side to deck 3 and back, move the fader: no jump on deck 1?
7. Restart Tandem with the fader at +5%. Sync a deck, turn SYNC off, then touch the fader for the first time: does the tempo stay at 0%?
8. SHIFT + SYNC: sync off, and the deck on its fader? SHIFT + MASTER: nothing?
9. Stop the master while B plays: does MASTER move to B? Does A's fader leave B alone?
10. Let the master run off the end of its track: does MASTER move by itself?
11. MATCH KEY on B: A's key, or its relative? Greyed out on A? Press MASTER on B: does it swap?
12. Decks 3 and 4: MASTER and SYNC, and their lights.

In a room with two DJs:

1. DJ 1 plays A, DJ 2 presses SYNC on B: both SYNCs lit in both booths?
2. DJ 2 presses MASTER on B: does it move in both booths?
3. DJ 1 turns SYNC off on B: 0.00% in both, whatever DJ 2's fader says? Does DJ 2's fader then move it from there?
4. Both press MASTER on different decks at once: do both booths end on the same one?
5. Pull one DJ's network for 20 s, with moves on both sides: same master and SYNC lights afterwards?
6. Watch a broadcaster booth: MASTER and SYNC chips only while decks are synced?

### Test plan for eject

1. FLX6: load A and B, paused. SHIFT + LOAD left: does A go empty, B stay, and nothing load? The same on the right.
2. Press DECK on both sides and repeat for C and D. Does SHIFT + LOAD eject C and D, not A and B?
3. Play A with its fader up and press SHIFT + LOAD: is there a note at the bottom, and does A play on? Pull the fader down and press again: does it go empty, with no click in the headphones?
4. After an eject, are PLAY, CUE, SYNC, loop and pad lights dark? Press LOAD: does it load at once and play?
5. Press VIEW and SHIFT + VIEW: does neither eject anything?
6. SC Live 4: the same on both sides before and after DECK, with either SHIFT. Does LOAD without SHIFT still load, and never both?
7. In a room: each DJ ejects a deck the other loaded. Does it go empty on both?
8. Right-click A beside **Load to** in the library: does deck A (paused) go empty?

### Test plan for several controls and Reset

1. FLX6, **+ Add** a spare button to Deck A · Cue. Hold both CUEs on a paused deck, let go of one: does it keep playing until the second? Do both lights follow?
2. **+ Add** a spare knob to Deck A · Channel fader. Fader up, then the knob from 0: silent until it reaches the fader, then in control? Back to the fader: no jump?
3. **+ Add** a spare fader or knob to Deck A · Tempo fader on a playing deck. Move one, wait, move the other: any jump? Is SHIFT + SYNC on the one moved last?
4. With a second tempo fader bound, switch DECK 1 → 3 → 1 and move the fader: any jump?
5. **+ Add** a control the action already has: "does … already", and nothing added? Add one that does something else: "also does …"?
6. Remove one of the jog platter's two messages with ✖, scratch and nudge, then **Reset**: both back, calibration kept?
7. **Reset the whole mapping…**: does it ask, and does Cancel change nothing?
8. Setup: after PLAY is taken, press **A** and another button: do both play?

### Test plan for the jog wheels

On the Denon SC Live 4, in computer mode before opening Tandem:

1. Before changing anything, try both jog wheels: hand on top, then by the edge, on decks 1/2 and 3/4. What happens?
2. Settings → Controller → **Check the jog wheels…**, all steps, then **Copy report** and send it, whatever it says.
3. If it offers **Fix the mapping**, click it and repeat 1. **Undo**, then fix again.
4. Learn "Deck A · Jog wheel, both (touch decides)" by turning slowly: does it finish, and go both ways? **Reset** on that row afterwards.
5. Scratch, backspin and let go, nudge by the edge while playing, search while paused.

On the DDJ-FLX6:

1. Jog as before: scratch, backspin, let go still, nudge by the edge, search paused, decks 1–4, vinyl mode off. Nothing should feel different.
2. The mapping list shows the platter (0x22, 0x23) and the edge (0x21), and the calibration is kept.
3. **Check the jog wheels…** should say the mapping is right, measure about 6387 ticks, and ask the right side only three steps.

### Test plan for saving a track off a deck

1. With a deck playing out loud, drag its overview onto a crate: "Added to …", and the deck plays on. Again: "Already in …". Same with the scrolling waveform, four decks and a stopped deck.
2. Click the overview and drag along it: it seeks. Drag out and let go on the library, then back on the overview: no jump. Escape mid-drag: nothing happens.
3. Close MY CRATES, then drag: it opens, and closes after. On a short window, hold the drag at the list's bottom edge: it scrolls.
4. In a room, drag a track only the other DJ has: the crate stays unlit, and dropping names them. Have them send copies, then drag again: it goes in from Shared with me.
5. Drag a track the other DJ loaded that you also have: your own file goes in.
6. Drop onto a crate shared live: the others see the track within a second or so.
7. On a short window, click the FX chip on a waveform: its effects open.

### Test plan for DECK on the Denon SC Live 4

In computer mode before opening Tandem. Only the check's own messages have been seen on a unit.

1. On connecting, do the jog wheel screens show **DECK 1** and **DECK 2**?
2. Press DECK on the left: does the screen show 3 at once? Load a track with LOAD: does it go on deck C (four decks appear by themselves)? Do PLAY, CUE, SYNC, the pads, the jog wheel and the tempo fader work deck C, and the button lights show it? Press DECK again: is deck A back, and did its tempo stay where it was?
3. The same on the right, for decks B and D.
4. Do mixer channels 3 and 4 (gain, EQ, sweep FX, fader, cue) work decks C and D?
5. Hold a pad or the jog wheel and press DECK, then let go: does anything stay held?
6. Does DECK have a light, and is it lit on C and D?
7. Leave it a while, and play: does either screen ever show the wrong number or flicker?

## Round 17 (v0.17): key sync, tempo ranges and sweep FX

Asked for by an SC Live 4 owner: the unit's KEY LOCK / KEY SYNC button, its SHIFT + PITCH BEND tempo ranges and its four Sweep FX buttons, each working as in Engine OS.

- **KEY LOCK / KEY SYNC on the Denon SC Live 4**, as in Engine OS: tap KEY LOCK for key lock, hold it for half a second to key sync the deck to the master, and press SHIFT + KEY LOCK to release key sync and go back to the track's own key. The light is lit while key synced, dim with key lock on and dark with it off, on all four decks.
  - **Key sync stays on until it's released.** The deck follows the master's key (or the key of the deck it's mixed with) as it changes: a new master, a new track, a key shift, key lock, or the master's tempo with its key lock off. Pitch bends and nudges on the master don't move it. Changing the key by hand, turning key lock off, loading, ejecting or making the deck the master ends key sync, and the key stays where it is. If the deck it follows goes away, it keeps its key and matches again when one comes back.
  - **MATCH KEY on screen is now key sync:** lit while it's on; click again to release it.
  - **Learn** has Key lock, Key sync on/off, Key sync off, and Key lock (tap) / key sync (hold) for other controllers.
- **Tempo ranges, one for each deck: ±6, 8, 10, 16, 25, 50 or 100%.** The range shows beside each deck's tempo slider; click it to pick another. Settings → Controller sets all four decks at once (it says "mixed" when they differ). The range you had goes to all four.
  - **On the SC Live 4, SHIFT + PITCH BEND −/+** makes that deck's fader reach less far or further, stopping at ±6% and ±100%. DECK switches it with the side, and a message names the new range. Any controller can learn it, and the step-by-step setup gives it to any mapping with a SHIFT that Tandem keeps track of.
  - **Changing the range never moves the tempo.** At ±8% with the fader at +4%, switch to ±50%: still +4%. Push the fader up and it rises from there; bring the fader back to the middle and it's exactly 0%. From the middle on, the new range applies.
  - **At ±100%** the bottom of the fader stops the track and the top plays it at double speed. Those are now the room's limits (they were ±50%), synced decks included: a synced deck follows its master all the way. A deck stopped by its tempo is silent, key lock or not.
  - **The middle of a 7-bit tempo fader is exactly 0%** on every range (the SC Live 4's was +0.06% at ±8%, and would have been +0.8% at ±100%). This also changes, very slightly, the first reading of a 14-bit fader such as the FLX6's, before its fine half arrives.
- **Sweep FX: what the filter knobs do, for the whole mixer.** **FILTER** (where every room starts, so nothing changes until someone picks another), **ECHO**, **NOISE** or **WASH OUT**, or off, when the knobs do nothing. They sit where the filter is, before the channel fader, so the headphone cue hears them and the fader takes them away.
  - **ECHO:** left, shorter echoes (down to ¼ beat); right, longer ones (up to 1 beat); more feedback the further it's turned. The track stays at full level.
  - **NOISE:** pink noise to the left, white to the right, louder the further the knob is turned, and only while the deck plays.
  - **WASH OUT:** the track fades into its own echo: 1 beat all the way left, ½ beat all the way right, where the track is gone and the echo carries on.
  - Echoes are timed from the deck's BPM and ring out when the knob comes back to the middle. In the middle, the knobs make no sound and cost nothing.
  - **On the SC Live 4** its four SWEEP FX buttons pick them, lit while chosen. Pressing the lit one turns sweep FX off. **On screen,** the two-deck mixer has the four buttons in its title row; in the four-deck and compact mixers, the knob row's name (FILTER, ECHO, NOISE, WASH or OFF) opens them. Other controllers can learn them (Mixer group).
  - Only the filter counts towards the "can the room hear it" rule for loading and ejecting: a deck washed out to its echo still counts as heard.
- **Saved SC Live 4 mappings pick all of it up by themselves** (preset 15), keeping the DJ's own controls: SHIFT + KEY LOCK goes where KEY LOCK is, and SHIFT + PITCH BEND where the pitch bend buttons are.
- Protocol version 19: v0.17 can't share a room with v0.16 or earlier, so everyone in the room, broadcasters included, needs v0.17.

None of this has been tried on an SC Live 4 or listened to yet. The MIDI messages come from Mixxx's SC Live 4 mapping, not from the unit (see [controllers/denon-sc-live-4.md](controllers/denon-sc-live-4.md)).

### Test plan for key sync

On the SC Live 4:

1. Load A and B with detected keys and play A. Tap B's KEY LOCK: does its light go from dim to dark, and KEY LOCK on screen go off? Tap again: dim again?
2. Hold B's KEY LOCK: does key sync come on after about half a second, before you let go? Is the light fully lit, MATCH KEY lit on screen, and B's key shift A's key or its relative?
3. Shift A's key with + on screen: does B follow? Turn A's key lock off and move its tempo fader a long way: does B follow?
4. Hold pitch bend on A: does B stay put?
5. SHIFT + KEY LOCK on B: does key sync go off and the key go to +0, with key lock still on (dim)?
6. Turn key sync on again, then press − on B: does key sync go off and the key stay where you put it?
7. Press MASTER on B: does key sync go off and B keep its key? Load a new track on B: does it go off?
8. Press DECK and repeat 1–2 on decks C and D. Do the lights follow DECK?
9. Does the KEY LOCK light really go dark with key lock off, rather than dim?
10. Hold KEY LOCK on a deck with no detected key: nothing happens?

In a room with two DJs:

1. DJ 2 holds KEY LOCK on B: is MATCH KEY lit, and B's key the same, in both booths?
2. DJ 1 changes A's key: does B follow in both booths?
3. Pull one DJ's network for 20 s while keys change: same keys and lights afterwards?

### Test plan for tempo ranges

On the SC Live 4, in computer mode before opening Tandem:

1. Left fader in the middle: does deck A show +0.00%? Step SHIFT + PITCH BEND + up to ±100%: still +0.00%?
2. SHIFT + PITCH BEND + five times on the left: does the range beside A's slider go ±10, 16, 25, 50, 100% and stay there, with a message each time? SHIFT + PITCH BEND − down to ±6%: does it stop there?
3. PITCH BEND without SHIFT: does it still bend? With the right SHIFT held and the left PITCH BEND: the range?
4. Press DECK on the left, then SHIFT + PITCH BEND: does deck C's range change and deck A's stay? Back to A: is A's as you left it?
5. ±8%, fader about three quarters up (+4%): switch to ±50%. Does the tempo stay at +4%, with nothing heard? Nudge the fader up: does it rise smoothly from +4%? Back to the middle: exactly 0%?
6. ±50% at about +25%, then down to ±8%: does it stay +25%? Back to the middle: 0%?
7. ±100%: fader all the way down. Does the track stop, silent, with KEY LOCK on and off? All the way up: double speed, with no crackle?
8. Two decks synced, one at ±100%: pull its fader to the bottom, then up again. Do both stop and come back on the beat, with no freeze?
9. SYNC on a deck, SYNC off (0%), change the range: does the fader still move the tempo from 0% with no jump?
10. Settings → Controller: with decks on different ranges, does the "all decks" box say "mixed"? Pick ±16%: do all four range labels change, with no tempo moving?
11. Restart Tandem: are the four ranges as you left them?
12. Map SHIFT + PITCH BEND on another controller with Learn (hold SHIFT while learning): does it work there too?

### Test plan for sweep FX

On the SC Live 4:

1. On connecting, is FILTER lit and the other three dim? Do the SWEEP FX knobs filter as before?
2. Press ECHO: does it light, FILTER go dim, and the mixer say ECHO on screen? Turn a playing channel's knob left, then right: shorter echoes left, longer right, on the beat, and more of them further out? Back to the middle: does the echo die away rather than stop dead?
3. NOISE: pink hiss to the left, brighter white hiss to the right, louder as you turn, never painfully loud? Silent on a paused deck?
4. WASH OUT all the way left: does the track go and a 1-beat echo carry on? All the way right: a ½-beat echo?
5. Press the lit button again: do all four go dim, the knobs grey out on screen, and do nothing?
6. Is anything heard with every knob in the middle, whichever is chosen?
7. Switch from ECHO to FILTER while a knob is turned: no click, and the echo rings out?
8. Channel fader down while echoing: does the echo go with it? Headphone cue: is the sweep FX heard there too?
9. Decks C and D (mixer channels 3 and 4): the same?
10. Load onto a playing deck whose fader is up and whose knob is at WASH OUT's end: is the load refused (its echo is still heard)?
11. Press DECK on either side, and hold SHIFT: do the four buttons still do the same?
12. With a mapping saved by an older version: do the four buttons work, with your own controls and jog calibration kept?

In a room: does a sweep FX chosen in one booth light the same button and sound the same in the other, and in the broadcast?

### v0.17.1

- **SYNC stays on until you turn it off on that deck.** It used to go out by itself when the master's track ended (the master handed over and left the synced decks, and with two decks the one left on its own lost its SYNC too), when a deck got a new track or was ejected, and on the other decks when SYNC was turned off on one of them. Now only pressing SYNC (or SHIFT + SYNC, or right-clicking it) on a deck turns that deck's SYNC off.
  - **When a synced master's track ends,** the deck that takes over leads and the old master follows it. Load the next track on it and press play: it comes in at the master's tempo, on the beat, with nothing to press.
  - **A new track on a synced deck** comes up at the master's tempo, in the half or double time nearest its own BPM, as if you'd pressed SYNC (at its own BPM until it has a beatgrid), still paused at its cue. It goes on the beat when it plays.
  - **A synced deck's tempo fader still moves the whole group,** a stopped one too. Turn SYNC off to prepare a deck at its own tempo.
  - **If a deck nobody synced takes over** (none of the synced decks was playing), the synced decks follow it, though its SYNC stays off, and its tempo fader moves them. Press SYNC on it to have it follow the next master too.
  - **SYNC off on the master while it's the only deck playing** keeps it the master, and the synced decks take its tempo, instead of all going out.
  - Ejecting a deck leaves its SYNC lit, on screen and on the controller.
- Fixed: MASTER pressed on an unsynced deck while others were synced could nudge that deck's tempo by a hair (it was matched to itself).
- Protocol version 20: v0.17.1 can't share a room with v0.17.0 or earlier, so everyone in the room, broadcasters included, needs v0.17.1.

Not yet tried on a controller or in a room.

#### Test plan for SYNC staying on

On the DDJ-FLX6, on your own:

1. Play A, press SYNC on B, start B. Let A's track run out: does MASTER move to B, and do both SYNC lights stay lit?
2. Load a new track on A: does its tempo show B's BPM (or half or double), with A still paused at its cue? Press play: is it on B's beat?
3. Press SYNC on A (off): does only A's light go out, and B's stay lit? Move B's fader: does A stay put?
4. SHIFT + LOAD to eject B: does its SYNC stay lit? Load a track on B: does it come up at A's tempo?
5. Stop both. Play C, which isn't synced: does MASTER go to C, and do A's and B's SYNC stay lit? Move C's fader: do A and B follow? Press SYNC on C: does it light?
6. A and B synced and stopped, A the master. Play A only, press SYNC on A (off): does A stay the master at 0%, with B's SYNC still lit? Start B: on A's beat?

In a room with two DJs: does every SYNC and MASTER light match in both booths after steps 1, 3 and 5?

### v0.17.2

Asked for while planning mixes: make two moments of two tracks (two drops, say) play at exactly the same time. The look was agreed from a working sketch.

- **The Drop Matcher** (**Drop match** in the top bar, **Drop** on a small window; not for broadcasters): a window that stays open beside the decks, so you can scrub a deck to a drop and take its playhead.
  - **The two decks:** playing (the master, else a deck that's playing) and coming in (across the crossfader first), with **↔ Swap**, and with more than two tracks loaded, the letters pick any deck with a track. The incoming deck shows its BPM and what it becomes synced (*128.00 → 126.00 BPM*).
  - **The strip:** both overviews on one scale in beats, the incoming one shifted so the moments meet on a white line, the green start line, bar.beat tags on both lines in each lane, the lead-in between the lanes, and the incoming track dimmed before its start.
  - **The moments:** **« ‹ › »** (4 bars, 1 bar, right-click 1 beat), the deck's hot cues, CUE or the playhead, always on a beat.
  - **The lead-in:** from the incoming deck's CUE, or 8, 16, 32 or 64 bars of the playing track. The same number of beats on both decks, each counted on its own grid (tempo sections included), and in half or double time where SYNC would pair them so.
  - **The answer:** *Press PLAY on B when A reaches 65.1*, how far into A, the lead-in in bars and time at A's tempo, and where B starts; in amber, why it's shorter than asked (a track hasn't that much before its moment) or that A is already past the start.
  - **Mark it:** hot cues on A where to start B, on B where it starts, and where they meet (off by default), each on the first empty slot or one you pick (which replaces it), and parking B at its start. **Place hot cues** sends them, says so in the status bar, and leaves the window open. The start hot cue on A gets a **▶ B** flag on A's waveforms, on this screen only.
  - With one track loaded, it says when to start that one.
  - **It remembers what you set,** in your settings: the two decks once you've swapped or picked (used whenever both have a track), the lead-in, the tick boxes, and the hot cue picked for each mark, which goes with the mark and not the deck, in use or not. **The first empty one** in the picker goes back to that.
  - **Own window** gives it a window of its own, for beside Tandem or another screen, as wide as you make it and as tall as its content; **Back into Tandem** puts it back. Tandem remembers which, where and how wide; a place no screen shows any more isn't used, and right-clicking **Drop match** brings it back inside.
- **Hot cues are saved with the track,** in each booth's `hotcues.json`, by content hash: whenever a deck's hot cues change, whoever changed them, the booth saves them for its track, and they come back on the next load. A booth's saved hot cues go to the whole room with its load. Another DJ's arriving with their load aren't saved until a hot cue on that deck changes. Ejecting and loading another track still take them off the deck.
- **SetHotCue,** a new room action: a hot cue at a given position, replacing the slot, without jumping.
- `--dev-drop-match [place|own]` opens it in the demo for screenshots (`own`: in its own window).
- Protocol version 21: v0.17.2 can't share a room with v0.17.1 or earlier, so everyone in the room, broadcasters included, needs v0.17.2.

Nothing has been tried in a real room or on a controller: it's been checked with the unit tests and in the demo on one PC (the window at 1440 × 930 and 1024 × 520, placing hot cues, the flag; its own window opening, fitting its content, and coming back at a saved place and width with saved picks). Two screens with different scaling haven't been tried.

#### Test plan for the Drop Matcher

On your own, with two tracks with beatgrids on A and B:

1. Open **Drop match**. Is A playing and B coming in (or the master and its partner)? Do both moments show the playheads, on a beat?
2. Scrub B to its drop with the overview while the window is open, then click **playhead** on B's row: does the moment follow? Step it with **‹ ›**, **« »** and right-click **‹ ›**: one bar, four bars, one beat?
3. Pick A's drop from one of its hot cues. Does the strip put both drops on the white line, and does the green line move as you pick 8, 16, 32 and 64 bars?
4. Read *Press PLAY on B when A reaches …*. Place the hot cues with parking ticked. Start A from well before; press PLAY on B on the beat when A reaches the hot cue with the **▶ B** flag. Do the two drops land together? Try it with B synced and with B beat-matched by hand.
5. A track at 87 and one at 174 BPM (or 64 and 128): does it say "counted in half time", and do the drops still land together?
6. A track with a tempo change (a grid with two markers) as B, the drop after the change: do they land together?
7. Pick a moment near B's start with 32 bars: does it shorten and say why in amber? Near A's start: *Press PLAY on both together*?
8. **from its CUE** with B's CUE after its moment: does it say there's no lead-in?
9. Pick a hot cue slot that's in use: does the row say what it replaces, and does placing replace it? With all eight set, is nothing picked until you pick one?
10. After placing: do the rows say "already at", and is **Place hot cues** greyed?
11. Eject B or load another track while the window is open: does it pick the decks again without trouble? Does the flag go?
12. Load a track, set hot cues, load another, then the first again: are its hot cues back? Close Tandem and open it again: still?
13. On a controller: do the pad lights show the placed hot cues?
14. Open it on a window of 1024 × 520: does the top bar still fit, and does the window scroll?
15. Swap the decks, pick 32 bars, untick parking and pick hot cue 8 for "start B here". Close the window and open it again, then close Tandem and open it again: is everything as you left it? Load another track on one of the two decks: are they still the two decks? Swap: is hot cue 8 now the start on the other deck? Pick **The first empty one**: is it back to the first empty hot cue?
16. Click **Own window** and drag it to another screen. Do the decks still work while it's open, and does it grow and shrink with its content? Close it and open **Drop match** again: same place, same width? Close Tandem and open it again: still? Click **Back into Tandem**: is it back inside?
17. With it on a second screen, close Tandem, unplug that screen and open **Drop match**: does the window open on the screen you have? Right-click **Drop match**: does it come back into Tandem's window?

In a room with two DJs:

18. Place hot cues in one booth: does the other see them on its decks (but no flag)?
19. Load a track with saved hot cues: does the other booth get them? Does the broadcast stream (and broadcast view) behave as before, with no window or flag?
20. In the other booth, load the same track from its own library: does it bring that booth's hot cues? Change one there: are they saved in that booth, and not in the first until it changes one too?

### v0.17.3

Two stories asked for by an owner: a VINYL button on every deck ([#5](https://github.com/quellen-sol/tandem-dj/issues/5)) and the SC Live 4's crossfader assign arrows ([#6](https://github.com/quellen-sol/tandem-dj/issues/6)).

- **VINYL on every deck: scratch or nudge.** Each deck has its own vinyl mode. On, a hand on top of the jog wheel holds the record, as before; off, the wheel only bends a playing track or searches a paused one. It's this DJ's own setting: the room never sees it.
  - A **VINYL** toggle beside each deck's name on screen (two-deck and four-deck views), lit while it's on.
  - **Denon SC Live 4:** VINYL (note 0x23 on each side's channel) works the deck the side is on, lit while on and dim while off.
  - **Hercules Inpulse 200 MK2:** SHIFT + LOOP is VINYL; LOOP shows it while SHIFT is held.
  - **DDJ-FLX6: not bound.** It has no button labelled VINYL, and the message for its vinyl toggle (under JOG CUTTER, by Pioneer's diagram) isn't known. **Learn** "Deck A · VINYL" (and B to D) onto any button meanwhile.
  - **Settings → Controller → Vinyl mode** still sets all four decks, and is where every deck starts when Tandem starts or a controller connects.
  - **Learn** has VINYL for any controller, in each deck's jog group.
- **The crossfader assign arrows on the Denon SC Live 4.** The arrows below each mixer channel put it on the crossfader's left, its right or THRU, for the whole room, like ◀ • ▶ on screen, and Tandem sends them the room's choice for their lights. The messages are Mixxx's reading (note 0x0F on channels 1 to 4, the value saying where), which it copied from its Prime 4 mapping: not yet tried on a unit. Saved SC Live 4 mappings pick it up (preset 16), unless the DJ put something else on those notes.
- **Learn** has the crossfader assign for any controller, in each deck's channel group: **◀** and **▶** for a button on each side (pressed again on the side the channel is on: THRU), lit for the side, or **◀ • ▶ in one** for a switch that says where it is.
- Preset 16 brings both: saved SC Live 4 mappings pick up VINYL and the crossfader assigns, and saved Inpulse 200 MK2 mappings VINYL, except on a control the DJ has put something else on.
- Protocol version 21, as v0.17.2: v0.17.3 and v0.17.2 can share a room.

**Nothing in v0.17.3 has been tried on hardware.** VINYL and the crossfader assign arrows were checked with the unit tests only; the on-screen VINYL toggle was built in CI (the Windows build and its self-test) but nobody has seen it running. The arrows' MIDI messages are a guess: Mixxx's SC Live 4 mapping, which copied them from its Prime 4 mapping, where the control is a three-position switch.

#### Test plan for VINYL

On the SC Live 4, in computer mode:

1. Start Tandem with **Settings → Controller → Vinyl mode** ticked. Are both VINYL buttons lit, and every deck's **VINYL** on screen?
2. Press VINYL on the left side: do deck A's VINYL on screen and the button go dim (dim, not dark)? Touch the top of the left wheel while A plays: does it carry on playing, and does turning it bend the speed? Paused, does turning it search?
3. Press it again: lit, and does a hand on top hold the record and scratch again?
4. Switch the left side to deck C with DECK: does VINYL show C's mode, and does pressing it change C alone? The right side: B and D alone?
5. Click **VINYL** beside a deck's name on screen: does the unit's button follow?
6. Untick and tick **Vinyl mode** in Settings: do all four decks follow? Unplug and plug the unit back in: does every deck start as the setting says?

On the Inpulse 200 MK2:

7. Hold SHIFT: is LOOP lit (vinyl mode on)? Press SHIFT + LOOP on the left: does deck A's **VINYL** on screen go dark, and LOOP with it while SHIFT is held? Touch the top while A plays: no stop under the hand, and turning bends? SHIFT + LOOP again turns it back on; the right side's works deck B alone.

On the DDJ-FLX6:

8. **Learn** "Deck A · VINYL" onto a spare button: does it toggle deck A's vinyl mode? With Settings → Controller open, press JOG CUTTER and SHIFT + JOG CUTTER and note what **Last message** says, so the preset can bind it.

In a room with two DJs:

9. Turn VINYL off on one booth's deck A: does the other booth's deck A keep its own mode?

#### Test plan for the crossfader assign on the SC Live 4

On the SC Live 4, in computer mode before opening Tandem, with Settings → Controller open:

1. Press each arrow below channel 1. What does **Last message** say for each? (Note 0x0F on ch 1 with 0, 1 or 2 is what Tandem expects.)
2. Close Settings. Press the left arrow on channel 1: does deck A's ◀ light on screen, and do the unit's arrows show left? The right arrow: ▶, and right? What gets you to THRU (•), and what do the arrows show then?
3. Do the same on channels 2, 3 and 4 (decks B, C and D), with a side switched to C or D by DECK, and with SHIFT held: always the channel's own deck?
4. Put a deck on each side, play both and move the crossfader: does each follow its side, with the curve you picked? Put one on THRU: does the crossfader leave it alone?
5. Click ◀ • ▶ on screen: do the unit's arrows follow? In a room with two DJs, does the other DJ's click move them too?
6. Unplug the unit, put channel 1 on THRU on screen, and plug it back in (choose it again in Settings → Controller if it doesn't reconnect): do its arrows show THRU?

## Round 18 (v0.18): recording the set

Asked for by the owner ([#9](https://github.com/quellen-sol/tandem-dj/issues/9)): a button that records the session to an audio file, starting the moment it's pressed and saved by itself on stop, in the Music folder.

- **● REC in the top bar.** It starts recording at once; **■ REC** with the time so far stops it, and the file is saved with no dialog. Tandem says where it went (a message, and **📁** beside REC shows it in Explorer); hovering over the button while it records shows the file.
- **The file:** `Tandem recording <date> <time>.wav` in the Music folder (`directories`' audio folder: Windows' known Music folder), or the folder picked in **Settings → Audio → Recordings folder**. It never overwrites a file (` (2)`, ` (3)` …). Lossless: 24-bit, 48 kHz stereo WAV (`WAVE_FORMAT_EXTENSIBLE`). Past 4 GB (about 4 h 8 min) it goes on in `… part 2.wav`.
- **What's in it:** the room's master mix as the master meter reads it, as the roadmap's "recording the broadcast lane" had it: rendered from the room's timeline a broadcast delay behind, so every DJ's moves are exactly where they were made, and the same on every booth. Not the headphone cue, not this booth's master or broadcast level, not the sync click.
- **The sound card never waits for it.** The recorder is a thread of its own that renders the room itself (`record::Recorder`); the audio callbacks are unchanged.
- **Closing or crashing:** closing Tandem finishes the file. The header is brought up to date every second, so after a crash the file plays to within a second of the end, and the next start repairs it from `recording.txt` in Tandem's data folder and says where it is.
- Protocol version 21, as v0.17.2 and v0.17.3: they share a room with v0.18.0.

**Not tried on a PC.** The recorder was checked by the unit tests (the file's format, that a standard decoder reads it back, sample for sample against the master bus, the parts past 4 GB, never overwriting, a crash and its repair, falling behind) and by the self-test, which records the same second on two booths and gets the same file, and records on its own thread for 0.3 s. The Windows build and its self-test pass in CI. Nobody has pressed REC in the app, seen the button, listened to a recording, used the folder picker, checked the file name's local time or the Music folder on a real PC, closed Tandem or crashed it mid-recording, or recorded for hours (the second part past 4 GB was tested with small files only).

### Test plan for recording

1. Start Tandem, play a track and press **● REC**. Does it turn red and count up? Hover over it: is the file in your Music folder, named with today's date and the time you pressed it?
2. Mix for a minute (fader, crossfader, EQ, an effect), with a deck cued in the headphones and your master level turned down. Press **■ REC**. After about half a second, does a message say where the file was saved? Does **📁** open Explorer on it?
3. Play the file: does it start when you pressed REC and end when you stopped? Is it the mix, at full level, without the headphone-only deck? Does it play in Windows Media Player and in your DAW, at 24-bit 48 kHz?
4. Press REC twice within the same second (REC, stop, REC): is the second file `… (2).wav`, and the first one untouched?
5. In a room with two DJs, both press REC, the other DJ does a few cuts, both stop. Are the cuts in your file exactly where they were made? Are the two files the same?
6. **Settings → Audio → Recordings folder → Change…**: pick another folder. Does the next recording go there? **Music folder** puts it back; **Open** opens it.
7. Record, then close Tandem with the window's ✕: is the file there and complete? Record, then end `tandem.exe` in Task Manager: does the file play up to about then, and does the next start say it was saved?
8. Record for a long set (an hour or more) with the CPU busy: any gaps or clicks?

### v0.18.1: reordering your own crates by hand

Asked for by the owner ([#11](https://github.com/quellen-sol/tandem-dj/issues/11)): "How do I reorder songs in crates in Tandem? Is there a way? if not, let's implement". There was no way.

- **Drag a track up or down one of your crates** (under **MY CRATES**) to move it. A green line between two rows shows where it will land, and the label by the pointer shows **↕**. Let go and it's there, selected. Held near the top or bottom edge of the list, the list scrolls, so a long crate can be reordered end to end.
- **The order is the crate's own:** saved in `crates.json` at once, the same after a restart, the order the browse knob walks, and, for a crate shared live, the order the other DJs see within a second or so, as with a track added or a rename. A file that has gone missing keeps its place among the others.
- **Only in the crate's own order.** Sorted by a column or filtered by a search, the rows aren't in the crate's order, so a track can't be moved there: no line, the pointer says no, and the label says why (sorted by BPM: click BPM until its arrow goes; searching: clear the search). Sorting and searching never change the saved order.
- **As before:** dragging a track onto another crate on the left puts it there, and so does dragging a deck's waveform onto a crate. Folders, Serato crates, Shared with me, All Music and lists other DJs share can't be reordered.
- A DJ showing a list shared live sorted by a column now sorts it again when its DJ reorders it, even if the tracks that swapped have the same BPM and key.
- Protocol unchanged (21): v0.18.1 shares a room with v0.17.2 to v0.18.0.

**Not tried on a PC.** Checked by the unit tests in tandem-core (moving to the top, the end and the middle, moves that change nothing, the order after a restart, a missing file), by the UI tests (the line between the right two rows, letting go there, scrolling at the list's edge, no line and the reason while sorted or searched, a track from the crate still going into another crate) and by the self-test, in which a crate shared live and reordered reaches three other booths in its new order. These ran on Linux; the Windows build and its self-test pass in CI. Nobody has dragged a track in a crate in the app, seen the line or the reason on screen, restarted Tandem after a move or walked a reordered crate with a controller.

#### Test plan for reordering a crate

1. Make a crate of six tracks. Drag the fourth up: does a green line follow, between two rows? Let go above the first: is it first now, and selected?
2. Drag the first track down below the last one (into the empty space under the list too): is it last?
3. Close Tandem and open it: is the crate in the new order? Turn the browse knob through it: same order?
4. Click **BPM**: sorted. Drag a track within the list: no line, the pointer says no, and the label says why. Let go: does anything change? Click BPM until its arrow goes: is the order from step 3 back, unchanged? The same with a search typed in.
5. With a crate of 40 tracks and a short library, drag the first and hold it at the list's bottom edge: does it scroll to the end? Let go there: is it last?
6. Drag a track from the crate onto another crate on the left: is it added there and still in this crate, in its place? Drag a deck's waveform onto the crate: added at the end?
7. In a room, share the crate live and reorder it: does the other DJ see the new order within a second or two? With their view of it sorted by a column, does it stay sorted correctly?
8. In a Serato crate, a folder and a list another DJ shares live, drag a track up or down: nothing moves.

### v0.18.2: filtering the library by BPM and key

Asked for by the owner ([#15](https://github.com/quellen-sol/tandem-dj/issues/15)): "a comprehensive filtering system to the library browser, where people can filter by ranges of bpm and keys".

- **Filter**, beside the search box, opens a panel: **BPM** from and to (either may be empty), **Half or double time too**, the 24 Camelot keys to click (shift-click for every key from the last one clicked), a box to type keys in (`8A`, `4-7B`, `10-12` for both letters, `11-2A` round past 12, `Am`), and **Mixes with deck A–D**, which sets the deck's BPM ±5% and the keys next to its key on the wheel (the same, one either way, its relative major or minor), once, when clicked.
- **Every list:** All Music, folders, your crates, Serato crates, Shared with me, the room's tracks and lists shared live. It works with the search and the sort, and stays on from list to list until cleared; Tandem starts without one.
- **Plainly on:** the button is lit amber and a **FILTER ON** line under the list's name says what the filter is and how many tracks it hides, with how many of those have no BPM or no key yet (a BPM range hides tracks with no BPM, keys hide tracks with no key). **✖ Clear filter** on that line clears it in one click.
- A BPM counts as the list shows it, to 0.1 (a track reading 128.0 is in "up to 128"); a range typed the wrong way round is the same range.
- The browse knob moves through the tracks shown. Changing the filter keeps the selected track if it still shows. Filtering never changes a crate's order, and a crate can't be reordered by hand while it's on: the label says "Can't reorder while filtered (clear the filter)".
- The filter's logic is `tandem_core::filter`. Nothing changes in the room protocol (21, as v0.17.2 to v0.18.1), the library cache or `crates.json`.

**Not tried on a PC.** Checked by the unit tests in tandem-core (typing keys and ranges and writing them back, the short way round for a shift-click, the Camelot neighbours, BPM ranges open at one end or typed backwards, half and double time, what's hidden and counted, the order kept) and by the UI tests (clicking keys and shift-click ranges, typing keys and BPMs, a bad key said and ignored, Mixes with deck, the Filter button opening its panel above it and lit while on, the FILTER ON line's text and ✖ Clear filter, the filter with the search and each sort, the knob stepping only through the tracks shown, the selected track kept, no reordering while filtered). These ran on Linux; the Windows build and its self-test pass in CI. Nobody has opened the panel on a real screen, seen whether it fits above the library on a small window, filtered a real library, used Mixes with deck on a playing deck, or turned a controller's browse knob through a filtered list.

#### Test plan for the library filter

1. Open **All Music** and click **Filter**. Does the panel open above the button, inside the window, with the BPM boxes, the 24 keys and Mixes with deck? Type 120 and 128: is the list only 120–128 BPM tracks, the button amber, and a **FILTER ON** line saying "120–128 BPM" and how many it hides?
2. Clear the "to" box: "120 BPM and up"? Type 128 in "from" and 120 in "to": the same as 120–128?
3. Click 8A, then 9A, then 8A again: is the list in 9A only? Click 4B, shift-click 7B: are 4B to 7B lit? Type `11-2A, Em` in the key box: 11A, 12A, 1A, 2A and 9A? Type `13Z`: does it say that's not a key, and keep the keys you had?
4. In a list with tracks that haven't been analysed, filter by BPM: does the line say how many have no BPM yet? Click **Analyze BPM**: do they come in as they're analysed?
5. Load a track on deck A and play it. **Mixes with deck A**: is the range its BPM ±5% and the keys its key, one either side and the relative key? Move the tempo fader: the filter stays as it was?
6. With a filter on, type a search and sort by BPM: only tracks that match both, in BPM order? Go to another list: still filtered?
7. Turn the browse knob through a filtered list: does it skip the hidden tracks and stop at the last one shown? Load one with the knob: is it the one selected?
8. In one of your crates, with the filter on, drag a track within the crate: no line, and "Can't reorder while filtered"? **✖ Clear filter**: is the crate in the order it was, and can you reorder it again?
9. Try **Half or double time too** with 170 to 176: does an 87 BPM track show?

### v0.18.3: hot cues and grid edits always saved

Asked for by the owner ([#13](https://github.com/quellen-sol/tandem-dj/issues/13)): "We also need Hot Cues and Beatgrid changes to save permanently". Since v0.17.2 they were saved, but some never were or didn't last:

- **A file whose tags were rewritten** (Serato does that when it analyses a track or saves its cues) got a new content hash, so its hot cues and edited grid were left behind. Now, when a file at the same place changes but keeps its length, what was saved for it before goes with it (`was` in the library cache). The old entries stay, for any copy still as it was. Another song saved under the same name, of another length, gets nothing.
- **What a partner's load brought** (their hot cues, their edited grid) wasn't saved by your booth, nor what a resync brought (joining a room, or the room remade after a cut). Now everything a deck shows is watched, however it got there: each hot cue that changes is saved, every one a load brings, and a grid when it's an edit. Only a reset forgets an edited grid; a partner's load without an edit leaves yours.
- **A partner's change wiped your other hot cues.** When your partner loaded one of your tracks without your hot cues and then set one, your booth saved the deck's set as it was, losing the ones you'd set. Now only the hot cue that changed is saved over; yours stay in the other slots.
- **A file that couldn't be read** (`hotcues.json`, `beatgrids.json` or `crates.json`, damaged or held by another program) was replaced by an empty one at the next save. Now it's put aside as `<name>.unreadable-<time>.json`, with what it held, and the log says so; if it can't even be put aside, it isn't written over until Tandem starts again.
- **A save that failed** (the disk full, the file held open) was never tried again. Now it's tried every 200 ms until it works.
- **Each write reaches the disk** (flushed before it replaces the old file), so a power cut can't leave an empty file, and it's done outside the session's lock, so a slow disk never holds up MIDI or the screen.

Nothing changes in a room: protocol version 21, as v0.17.2 to v0.18.2.

**Not tried on a PC or a controller.** Checked by the unit tests only (each gap above has a test that failed before the fix, run on Linux here and on Linux and Windows in CI), and the Windows build and self-test in CI. Nobody has set hot cues or edited a grid in the app and restarted it, retagged a file in Serato, closed Tandem with the window, shut Windows down or pulled the power with it open, or tried any of it in a room.

#### Test plan for saving hot cues and grids

1. Load a track, set three hot cues and edit its grid (GRID, SLIP). Close Tandem with the window's ✕ and open it again. Load the track: are all three hot cues and the grid back?
2. Set a hot cue, wait a second, then end `tandem.exe` in Task Manager. Open Tandem: is that hot cue there?
3. Load a track in Tandem, set hot cues and edit the grid, and close Tandem. Open the track in Serato and analyse it (or change a cue there) so Serato writes its tags. Open Tandem and load it: are Tandem's hot cues and grid still there?
4. In a room: your partner loads a track you have, with hot cues of theirs and a grid they edited. Close Tandem, open it, and load that track yourself: are their hot cues and grid there? Your own hot cues for it in other slots: still there?
5. Your partner loads one of your tracks that has your hot cues, from their own copy without them, and sets one hot cue. Load the track yourself later: are yours all there, with theirs beside them?
6. With Tandem closed, open `%LOCALAPPDATA%\Tandem\data\hotcues.json` in Notepad, delete a few characters in the middle and save. Open Tandem: is there a `hotcues.unreadable-….json` beside it, and does the log say so? Set a hot cue and restart: is it kept?

## Next candidates

Rough priority order:

1. **Automatic downbeats (bars)** in the detected beatgrid, plus quantize for hot cues and play (loop IN/OUT are quantized). Grids already have bars; for now you set bar 1 by hand.
2. **Beatgrid editing from the controller**, and placing markers by clicking the waveform.
3. **More loop tools:** beat jump, slip mode for scratching and hot cues (loop rolls are done), and fine-adjusting IN/OUT with the jog wheel.
4. **Lower UI CPU:** redraw waveforms only when they change (the frame rate cap is done).
5. **Serato cue points and loops** from the Markers2 tag.
6. **Lower-latency audio:** WASAPI exclusive mode or ASIO.
7. **More effects:** a repeater (capturing a beat-long slice every lane agrees on), flanger, filter-echo and echo-out; a master bank for the FLX6's MST; effects in the headphone cue; a DDJ-SB2/SB3 profile with its strip, and the FLX4/DDJ-400 strips; PAD FX and Merge FX on the FLX6.
8. **Encrypted transport** (QUIC/TLS) and an optional relay server, so neither DJ needs Tailscale or port forwarding.
9. **"→" shows as a box** in some of the app's text (egui's font lacks it).
