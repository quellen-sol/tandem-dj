//! Recording the set to a WAV file.
//!
//! A recording is the room's master mix as the broadcast lane hears it. The
//! recorder renders the room's timeline itself, on a thread of its own, a
//! broadcast delay behind the room clock: by then every DJ's moves for a
//! moment have arrived, so they're in the file exactly where they were made,
//! and the sound card's audio thread never waits for the disk. It takes the
//! master bus as the master meter reads it (after the faders, the crossfader
//! and the effects, before this booth's own master level), soft-clipped as
//! the outputs are, with no sync click and no headphone cue
//! ([`LaneKind::Record`]).
//!
//! It starts at the moment REC is pressed and ends at the moment stop is:
//! the file is finished a broadcast delay after that, once the room's moves
//! up to the stop are in. The file is 24-bit 48 kHz stereo WAV, written as
//! it goes. Its header is brought up to date every second, so after a crash
//! it plays to within a second of the end, and [`recover`] puts the header
//! right at the next start. A WAV file can't be over 4 GB (about 4 h 8 min
//! of this), so a longer recording goes on in "… part 2.wav", and so on.

use crate::render::{AudioSnapshot, Lane, LaneKind};
use crate::time::SharedClock;
use arc_swap::ArcSwap;
use parking_lot::Mutex;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const BYTES_PER_SAMPLE: u16 = 3;
const FRAME_BYTES: u64 = (CHANNELS * BYTES_PER_SAMPLE) as u64;
/// The RIFF header, a `WAVE_FORMAT_EXTENSIBLE` fmt chunk and the data
/// chunk's header.
pub const HEADER_LEN: u64 = 68;
/// The most audio one file holds: a WAV file's sizes are 32-bit.
pub const MAX_DATA_BYTES: u64 = (u32::MAX as u64 - (HEADER_LEN - 8)) / FRAME_BYTES * FRAME_BYTES;
/// How often the header is brought up to date, in frames: a second.
const SYNC_FRAMES: u64 = SAMPLE_RATE as u64;
/// Frames rendered at a time.
const CHUNK: usize = 4096;
/// The recorder doesn't fall further behind the room than this (the CPU
/// was busy, the disk stalled) or get this far ahead of it (the room clock
/// jumped back): it carries on from the room's now, leaving a gap. The
/// room's timeline only goes back a few seconds past the broadcast delay.
pub const MAX_BEHIND_US: i64 = 2_000_000;
/// How often the recording thread looks at the clock.
const TICK: Duration = Duration::from_millis(20);

/// `KSDATAFORMAT_SUBTYPE_PCM`, as it's laid out in the file.
const SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

/// The RIFF and data chunk sizes for `data` bytes of audio.
fn sizes(data: u64) -> (u32, u32) {
    let data = data.min(MAX_DATA_BYTES);
    ((data + HEADER_LEN - 8) as u32, data as u32)
}

/// A whole header for `data` bytes of 24-bit stereo at `sample_rate`. It's
/// `WAVE_FORMAT_EXTENSIBLE`, as Windows asks for over 16 bits.
fn header(sample_rate: u32, data: u64) -> [u8; HEADER_LEN as usize] {
    let (riff, data) = sizes(data);
    let mut h = Vec::with_capacity(HEADER_LEN as usize);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&riff.to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&40u32.to_le_bytes());
    h.extend_from_slice(&0xFFFEu16.to_le_bytes());
    h.extend_from_slice(&CHANNELS.to_le_bytes());
    h.extend_from_slice(&sample_rate.to_le_bytes());
    h.extend_from_slice(&(sample_rate * FRAME_BYTES as u32).to_le_bytes());
    h.extend_from_slice(&(FRAME_BYTES as u16).to_le_bytes());
    h.extend_from_slice(&(BYTES_PER_SAMPLE * 8).to_le_bytes());
    h.extend_from_slice(&22u16.to_le_bytes());
    h.extend_from_slice(&(BYTES_PER_SAMPLE * 8).to_le_bytes());
    h.extend_from_slice(&3u32.to_le_bytes()); // front left and right
    h.extend_from_slice(&SUBTYPE_PCM);
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    h.try_into().expect("68 bytes")
}

/// A sample as 24-bit PCM: full scale is ±1, anything past it is clipped,
/// and a sample that isn't a number is silence.
fn pcm24(s: f32) -> i32 {
    let s = if s.is_finite() {
        s.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (s * 8_388_607.0).round() as i32
}

/// Writes 24-bit stereo WAV as it goes. The header says how long the file
/// is only after [`WavWriter::sync`] or [`WavWriter::finish`].
pub struct WavWriter<W: Write + Seek> {
    out: W,
    sample_rate: u32,
    /// Bytes of audio written.
    data: u64,
    bytes: Vec<u8>,
}

impl<W: Write + Seek> WavWriter<W> {
    pub fn new(mut out: W, sample_rate: u32) -> io::Result<Self> {
        out.write_all(&header(sample_rate, 0))?;
        Ok(Self {
            out,
            sample_rate,
            data: 0,
            bytes: Vec::new(),
        })
    }

    /// Frames written.
    pub fn frames(&self) -> u64 {
        self.data / FRAME_BYTES
    }

    /// Frames that still fit, keeping the audio to `max_data` bytes.
    pub fn room(&self, max_data: u64) -> u64 {
        max_data.min(MAX_DATA_BYTES).saturating_sub(self.data) / FRAME_BYTES
    }

    /// Write interleaved stereo samples.
    pub fn write(&mut self, samples: &[f32]) -> io::Result<()> {
        self.bytes.clear();
        for &s in samples {
            self.bytes.extend_from_slice(&pcm24(s).to_le_bytes()[..3]);
        }
        self.out.write_all(&self.bytes)?;
        self.data += self.bytes.len() as u64;
        Ok(())
    }

    /// Put the sizes in the header, so the file plays to here.
    pub fn sync(&mut self) -> io::Result<()> {
        let h = header(self.sample_rate, self.data);
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&h)?;
        self.out.seek(SeekFrom::Start(HEADER_LEN + self.data))?;
        self.out.flush()
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.sync()?;
        Ok(self.out)
    }
}

/// Make a recording's header say how much audio the file holds, as after a
/// crash, when it can be up to a second behind. True if it changed. A file
/// that isn't a recording of this kind is left alone (an error).
pub fn fix_header(path: &Path) -> io::Result<bool> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let mut h = [0u8; HEADER_LEN as usize];
    f.read_exact(&mut h)?;
    let rate = u32::from_le_bytes(h[24..28].try_into().expect("4 bytes"));
    let data = f.metadata()?.len().saturating_sub(HEADER_LEN) / FRAME_BYTES * FRAME_BYTES;
    let want = header(rate, data);
    let ours =
        h[..4] == want[..4] && h[8..HEADER_LEN as usize - 4] == want[8..HEADER_LEN as usize - 4];
    if !ours {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a Tandem recording",
        ));
    }
    if h == want {
        return Ok(false);
    }
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&want)?;
    f.flush()?;
    Ok(true)
}

/// At start-up: the recording that was going when Tandem last stopped
/// without finishing it (a crash), with its headers put right. `marker` is
/// the file a recording keeps while it runs, naming its files; it goes.
pub fn recover(marker: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(marker) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let path = PathBuf::from(line);
        match fix_header(&path) {
            Ok(fixed) => {
                log::info!(
                    "Recording {} was left unfinished{}",
                    path.display(),
                    if fixed { ": header repaired" } else { "" }
                );
                found.push(path);
            }
            Err(e) => log::warn!("Recording {} left unfinished: {e}", path.display()),
        }
    }
    let _ = std::fs::remove_file(marker);
    found
}

/// A date and time on this PC's clock, for a file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Stamp {
    /// From seconds since 1970 in UTC, for when the local time isn't known.
    pub fn from_unix(secs: i64) -> Self {
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        // Howard Hinnant's days-to-civil.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        Self {
            year,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: (rem / 60 % 60) as u8,
            second: (rem % 60) as u8,
        }
    }
}

/// "Tandem recording 2026-12-11 19-42-05": colons can't be in a Windows
/// file name.
pub fn file_stem(at: Stamp) -> String {
    format!(
        "Tandem recording {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    )
}

/// How long a recording is: "4:05", or "1:02:33" from an hour.
pub fn clock_text(secs: f64) -> String {
    let s = Duration::from_secs_f64(secs.max(0.0)).as_secs();
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A new file `<stem>.wav` in `dir`, or `<stem> (2).wav` and so on if
/// that's there already: never one that exists.
fn create_new(dir: &Path, stem: &str) -> io::Result<(PathBuf, File)> {
    for n in 1..1000 {
        let name = match n {
            1 => format!("{stem}.wav"),
            n => format!("{stem} ({n}).wav"),
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("too many files named \"{stem}\""),
    ))
}

/// Where a recording is and how far it has got.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecordStatus {
    /// Its files, the one being written last: more than one only past
    /// 4 GB.
    pub files: Vec<PathBuf>,
    /// Audio in the files.
    pub frames: u64,
    /// Audio left out because the recorder fell behind or the room clock
    /// jumped, in microseconds.
    pub skipped_us: i64,
    /// Why it stopped early (a full disk, say).
    pub error: Option<String>,
    /// The files are finished.
    pub finished: bool,
}

impl RecordStatus {
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / SAMPLE_RATE as f64
    }

    /// The file being written, or the last one.
    pub fn file(&self) -> Option<&Path> {
        self.files.last().map(PathBuf::as_path)
    }
}

/// A recording without its thread: told the room's time, it renders and
/// writes everything that's due. [`Recorder`] runs one; tests drive one
/// directly.
pub struct Job {
    lane: Lane,
    delay_us: i64,
    dir: PathBuf,
    stem: String,
    marker: Option<PathBuf>,
    max_data: u64,
    wav: Option<WavWriter<BufWriter<File>>>,
    /// The shared time of frame `base_frame`: where the recording started,
    /// or picked up again after a gap.
    base_t: i64,
    base_frame: u64,
    /// Frames rendered and written.
    done: u64,
    since_sync: u64,
    master: Vec<f32>,
    cue: Vec<f32>,
    pub status: RecordStatus,
}

impl Job {
    /// A recording into `dir` (made if it isn't there) of the room from
    /// shared time `start` (when REC was pressed), `delay_us` behind the
    /// room. Its file is made at once. `marker`, if given, names the files
    /// while it runs (see [`recover`]).
    pub fn new(
        dir: &Path,
        stem: &str,
        start: i64,
        delay_us: i64,
        marker: Option<PathBuf>,
    ) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let mut job = Self {
            lane: Lane::new(SAMPLE_RATE as f64, 0, LaneKind::Record),
            delay_us,
            dir: dir.to_path_buf(),
            stem: stem.to_string(),
            marker,
            max_data: MAX_DATA_BYTES,
            wav: None,
            base_t: start,
            base_frame: 0,
            done: 0,
            since_sync: 0,
            master: vec![0.0; CHUNK * 2],
            cue: vec![0.0; CHUNK * 2],
            status: RecordStatus::default(),
        };
        job.open_part()?;
        Ok(job)
    }

    /// Keep each file to `bytes` of audio (tests).
    pub fn max_data(mut self, bytes: u64) -> Self {
        self.max_data = bytes.clamp(FRAME_BYTES, MAX_DATA_BYTES);
        self
    }

    /// Start the next file: "<stem>.wav", then "<stem> part 2.wav" …
    fn open_part(&mut self) -> io::Result<()> {
        if let Some(w) = self.wav.take() {
            w.finish()?;
        }
        let part = self.status.files.len() + 1;
        let stem = match part {
            1 => self.stem.clone(),
            n => format!("{} part {n}", self.stem),
        };
        let (path, file) = create_new(&self.dir, &stem)?;
        log::info!("Recording to {}", path.display());
        self.wav = Some(WavWriter::new(
            BufWriter::with_capacity(1 << 18, file),
            SAMPLE_RATE,
        )?);
        self.status.files.push(path);
        self.since_sync = 0;
        if let Some(m) = &self.marker {
            let list: Vec<String> = self
                .status
                .files
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            std::fs::write(m, list.join("\n") + "\n")?;
        }
        Ok(())
    }

    /// The shared time of frame `k`.
    fn time_of(&self, k: u64) -> i64 {
        self.base_t + ((k - self.base_frame) as f64 * 1e6 / SAMPLE_RATE as f64).round() as i64
    }

    /// Render and write everything that's due at shared time `now`: the
    /// room up to `now` less the delay, and no further than `stop` once
    /// stop has been pressed. True when the recording has reached `stop`.
    pub fn pump(&mut self, snap: &AudioSnapshot, now: i64, stop: Option<i64>) -> io::Result<bool> {
        let heard = now - self.delay_us;
        let next = self.time_of(self.done);
        if (heard - next).abs() > MAX_BEHIND_US {
            if stop.is_some() {
                // The stop is in the old time, if the clock jumped.
                return Ok(true);
            }
            log::warn!(
                "Recording: {:.1} s {} the room, carrying on from now",
                (heard - next).abs() as f64 / 1e6,
                if heard > next { "behind" } else { "ahead of" }
            );
            self.status.skipped_us += (heard - next).max(0);
            self.base_t = heard;
            self.base_frame = self.done;
        }
        let until = stop.map_or(heard, |s| s.min(heard));
        let ahead = (until - self.base_t) as f64 * SAMPLE_RATE as f64 / 1e6;
        let due = self.base_frame + ahead.ceil().max(0.0) as u64;
        let stopped = stop.is_some_and(|s| s <= heard);
        // Whole chunks, on a grid from where the recording started, so the
        // audio doesn't depend on when the thread woke up. The last one, at
        // the stop, may be short.
        while self.done < due && (self.done + CHUNK as u64 <= due || stopped) {
            let n = (due - self.done).min(CHUNK as u64) as usize;
            let t = self.time_of(self.done);
            self.lane
                .render(snap, t, &mut self.master[..n * 2], &mut self.cue[..n * 2]);
            self.write(n)?;
            self.done += n as u64;
        }
        Ok(stopped)
    }

    /// Write the first `n` frames rendered, going on in the next file
    /// where this one is full.
    fn write(&mut self, n: usize) -> io::Result<()> {
        let mut from = 0;
        while from < n {
            let room = self.wav.as_ref().map_or(0, |w| w.room(self.max_data)) as usize;
            if room == 0 {
                self.open_part()?;
                continue;
            }
            let k = (n - from).min(room);
            let wav = self.wav.as_mut().expect("a file is open");
            wav.write(&self.master[from * 2..(from + k) * 2])?;
            from += k;
            self.status.frames += k as u64;
            self.since_sync += k as u64;
            if self.since_sync >= SYNC_FRAMES {
                wav.sync()?;
                self.since_sync = 0;
            }
        }
        Ok(())
    }

    /// Finish the files. A recording with no audio at all leaves none.
    pub fn finish(mut self) -> RecordStatus {
        if let Some(w) = self.wav.take() {
            if let Err(e) = w.finish().and_then(|mut f| f.flush()) {
                self.status.error.get_or_insert(e.to_string());
            }
        }
        if self.status.frames == 0 {
            for f in self.status.files.drain(..) {
                let _ = std::fs::remove_file(f);
            }
        }
        if let Some(m) = &self.marker {
            let _ = std::fs::remove_file(m);
        }
        self.status.finished = true;
        self.status
    }
}

/// Not stopping yet.
const RUNNING: i64 = i64::MAX;

struct Shared {
    /// The shared time stop was pressed, or [`RUNNING`].
    stop: AtomicI64,
    status: Mutex<RecordStatus>,
}

/// A recording running on its own thread. Dropping it stops it and waits
/// for the file to be finished (when Tandem closes).
pub struct Recorder {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    clock: Arc<SharedClock>,
    started: Instant,
    stopped: Option<Instant>,
}

impl Recorder {
    /// Start recording the room from this moment into a new file in `dir`
    /// (made if it isn't there), `delay_us` behind the room: the broadcast
    /// delay. `marker`: see [`recover`].
    pub fn start(
        dir: &Path,
        stem: &str,
        snapshot: Arc<ArcSwap<AudioSnapshot>>,
        clock: Arc<SharedClock>,
        delay_us: i64,
        marker: Option<PathBuf>,
    ) -> io::Result<Self> {
        let started = Instant::now();
        let start = clock.now();
        let mut job = Job::new(dir, stem, start, delay_us, marker)?;
        let shared = Arc::new(Shared {
            stop: AtomicI64::new(RUNNING),
            status: Mutex::new(job.status.clone()),
        });
        let (sh, ck) = (shared.clone(), clock.clone());
        let thread = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let error = loop {
                    let stop = Some(sh.stop.load(Ordering::Acquire)).filter(|&s| s != RUNNING);
                    let r = job.pump(&snapshot.load(), ck.now(), stop);
                    {
                        let mut st = sh.status.lock();
                        st.files.clone_from(&job.status.files);
                        st.frames = job.status.frames;
                        st.skipped_us = job.status.skipped_us;
                    }
                    match r {
                        Ok(false) => std::thread::sleep(TICK),
                        Ok(true) => break None,
                        Err(e) => break Some(e.to_string()),
                    }
                };
                if let Some(e) = &error {
                    log::error!("Recording stopped: {e}");
                }
                let mut status = job.finish();
                if error.is_some() {
                    status.error = error;
                }
                *sh.status.lock() = status;
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
            clock,
            started,
            stopped: None,
        })
    }

    /// Stop at this moment. The file is finished a broadcast delay later,
    /// once the room's moves up to now are in it.
    pub fn stop(&mut self) {
        let now = self.clock.now();
        let _ =
            self.shared
                .stop
                .compare_exchange(RUNNING, now, Ordering::AcqRel, Ordering::Acquire);
        self.stopped.get_or_insert_with(Instant::now);
    }

    pub fn stopping(&self) -> bool {
        self.stopped.is_some()
    }

    /// How long since REC was pressed, or from REC to stop.
    pub fn elapsed(&self) -> Duration {
        self.stopped
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started)
    }

    pub fn status(&self) -> RecordStatus {
        self.shared.status.lock().clone()
    }

    /// The thread is over: the files are finished, or it failed.
    pub fn is_done(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Stop now if it hasn't been, and wait for the files to be finished.
    pub fn finish(mut self) -> RecordStatus {
        self.stop();
        self.join()
    }

    fn join(&mut self) -> RecordStatus {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let mut status = self.status();
        if !status.finished {
            // The thread died: the headers say as much as they can.
            for f in &status.files {
                let _ = fix_header(f);
            }
            status
                .error
                .get_or_insert_with(|| "the recorder stopped unexpectedly".into());
            status.finished = true;
        }
        status
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop();
            self.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{test_signal, TrackAudio};
    use crate::model::TrackId;
    use crate::model::{Action, Event, Timeline};
    use crate::render::LocalParams;

    fn temp_dir(what: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tandem-rec-{what}-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Deck A playing a test tone from time 0 with its fader up, and deck B
    /// cued in the headphones with its fader down.
    fn snap(local: LocalParams) -> AudioSnapshot {
        let a = Arc::new(TrackAudio::new(
            TrackId([1; 32]),
            44_100,
            test_signal(44_100, 20.0, 440.0),
        ));
        let b = Arc::new(TrackAudio::new(
            TrackId([2; 32]),
            44_100,
            test_signal(44_100, 20.0, 330.0),
        ));
        let mut tl = Timeline::new(0);
        let mut seq = 0;
        let mut at = |time: i64, action: Action| {
            seq += 1;
            tl.insert(Event {
                time,
                origin: 1,
                seq,
                action,
            });
        };
        for (deck, t) in [(0u8, &a), (1, &b)] {
            at(
                0,
                Action::Load {
                    deck,
                    track: t.id,
                    duration: t.duration(),
                    cue: 0.0,
                    grid: None,
                    key: -1,
                    hot_cues: None,
                },
            );
            at(0, Action::Play { deck });
        }
        at(0, Action::Volume { deck: 1, v: 0.0 });
        AudioSnapshot {
            timeline: tl,
            tracks: vec![a, b],
            local,
        }
    }

    /// The samples of one of our files, as written, and its sample rate.
    fn read(path: &Path) -> (u32, Vec<f32>) {
        let b = std::fs::read(path).unwrap();
        let rate = u32::from_le_bytes(b[24..28].try_into().unwrap());
        let data = u32::from_le_bytes(b[64..68].try_into().unwrap()) as usize;
        assert_eq!(b.len(), HEADER_LEN as usize + data, "{}", path.display());
        let samples = b[HEADER_LEN as usize..]
            .chunks_exact(3)
            .map(|s| (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_607.0)
            .collect();
        (rate, samples)
    }

    /// The room from `from` to `to`, as the recorder renders it in one go.
    fn reference(snap: &AudioSnapshot, from: i64, frames: usize) -> Vec<f32> {
        let mut lane = Lane::new(SAMPLE_RATE as f64, 0, LaneKind::Record);
        let (mut m, mut c) = (vec![0.0; frames * 2], vec![0.0; frames * 2]);
        // In the recorder's chunks, so the time of each chunk rounds alike.
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(CHUNK);
            let t = from + (done as f64 * 1e6 / SAMPLE_RATE as f64).round() as i64;
            lane.render(
                snap,
                t,
                &mut m[done * 2..(done + n) * 2],
                &mut c[done * 2..(done + n) * 2],
            );
            done += n;
        }
        m.iter().map(|&s| pcm24(s) as f32 / 8_388_607.0).collect()
    }

    /// Run a job from `start` to `stop` the way the thread does, looking at
    /// the clock every 20 ms.
    fn record(job: &mut Job, snap: &AudioSnapshot, start: i64, stop: i64, delay: i64) {
        let mut now = start;
        while !job.pump(snap, now, (now >= stop).then_some(stop)).unwrap() {
            now += 20_000;
            assert!(now < stop + delay + 1_000_000, "never finished");
        }
    }

    #[test]
    fn the_header_is_24_bit_stereo_wave_extensible() {
        let h = header(48_000, 600);
        assert_eq!(&h[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 600 + 60);
        assert_eq!(&h[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([h[20], h[21]]), 0xFFFE);
        assert_eq!(u16::from_le_bytes([h[22], h[23]]), 2);
        assert_eq!(
            u32::from_le_bytes(h[28..32].try_into().unwrap()),
            48_000 * 6
        );
        assert_eq!(u16::from_le_bytes([h[32], h[33]]), 6);
        assert_eq!(u16::from_le_bytes([h[34], h[35]]), 24);
        assert_eq!(&h[60..64], b"data");
        assert_eq!(u32::from_le_bytes(h[64..68].try_into().unwrap()), 600);
        assert_eq!(MAX_DATA_BYTES % 6, 0);
        assert!(MAX_DATA_BYTES + 60 <= u32::MAX as u64);
    }

    #[test]
    fn samples_are_clipped_at_full_scale() {
        assert_eq!(pcm24(0.0), 0);
        assert_eq!(pcm24(1.0), 8_388_607);
        assert_eq!(pcm24(-1.0), -8_388_607);
        assert_eq!(pcm24(1.7), 8_388_607);
        assert_eq!(pcm24(-3.0), -8_388_607);
        assert_eq!(pcm24(f32::NAN), 0);
        assert_eq!(pcm24(f32::INFINITY), 0);
        assert_eq!(pcm24(0.5), 4_194_304);
    }

    #[test]
    fn file_names_carry_the_date_and_time() {
        let at = Stamp::from_unix(1_797_018_125);
        assert_eq!(
            at,
            Stamp {
                year: 2026,
                month: 12,
                day: 11,
                hour: 19,
                minute: 42,
                second: 5
            }
        );
        assert_eq!(file_stem(at), "Tandem recording 2026-12-11 19-42-05");
        assert_eq!(
            file_stem(Stamp::from_unix(951_782_400)),
            "Tandem recording 2000-02-29 00-00-00"
        );
        assert_eq!(
            file_stem(Stamp::from_unix(946_684_799)),
            "Tandem recording 1999-12-31 23-59-59"
        );
        assert_eq!(
            file_stem(Stamp::from_unix(4_107_585_600)),
            "Tandem recording 2100-03-01 12-00-00"
        );
        assert_eq!(
            file_stem(Stamp::from_unix(0)),
            "Tandem recording 1970-01-01 00-00-00"
        );
    }

    #[test]
    fn its_length_reads_like_a_clock() {
        assert_eq!(clock_text(0.0), "0:00");
        assert_eq!(clock_text(65.9), "1:05");
        assert_eq!(clock_text(3_753.0), "1:02:33");
        assert_eq!(clock_text(-1.0), "0:00");
        assert_eq!(clock_text(f64::NAN), "0:00");
    }

    /// From the press to the stop, a delay behind the room: the master bus,
    /// sample for sample, whatever this booth's levels, click and cue.
    #[test]
    fn a_recording_is_the_master_bus_from_rec_to_stop() {
        let dir = temp_dir("master");
        let (start, stop, delay) = (1_000_000, 3_000_000, 500_000);
        let plain = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", start, delay, None).unwrap();
        // Nothing is due until the room is a delay past the press.
        assert!(!job.pump(&plain, start + delay / 2, None).unwrap());
        assert_eq!(job.status.frames, 0);
        // This booth's own settings don't reach the file.
        let local = LocalParams {
            pfl: [false, true, false, false],
            cue_mix: 0.0,
            hp_level: 1.0,
            master_level: 0.1,
            bcast_level: 0.2,
            click: true,
        };
        record(&mut job, &snap(local), start, stop, delay);
        let st = job.finish();
        assert_eq!(
            st.frames,
            2 * SAMPLE_RATE as u64,
            "exactly from REC to stop"
        );
        assert_eq!(st.files, vec![dir.join("set.wav")]);
        let (rate, got) = read(&st.files[0]);
        assert_eq!(rate, SAMPLE_RATE);
        let want = reference(&plain, start, st.frames as usize);
        assert_eq!(got.len(), want.len());
        let diff = got
            .iter()
            .zip(&want)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(diff < 1e-6, "max diff {diff}");
        assert!(got.iter().any(|s| s.abs() > 0.05), "silence");
        // It's deck A (440 Hz), not the cued deck B: compare with deck A
        // alone.
        let mut alone = plain;
        alone.tracks.truncate(1);
        assert_eq!(reference(&alone, start, got.len() / 2), got);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file a standard decoder reads back (the one Tandem decodes
    /// tracks with) is the recording.
    #[test]
    fn a_decoder_reads_the_file() {
        let dir = temp_dir("decode");
        let s = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", 0, 0, None).unwrap();
        record(&mut job, &s, 0, 1_500_000, 0);
        let st = job.finish();
        let decoded = crate::audio::decode_file(&st.files[0], TrackId([9; 32])).unwrap();
        assert_eq!(decoded.sample_rate, SAMPLE_RATE);
        assert_eq!(decoded.frames.len() as u64, st.frames);
        let (_, ours) = read(&st.files[0]);
        for (f, o) in decoded.frames.iter().zip(ours.chunks_exact(2)) {
            for ch in 0..2 {
                let d = f[ch] as f32 / 32767.0;
                assert!((d - o[ch]).abs() < 1.5 / 32767.0, "{d} vs {}", o[ch]);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recording_never_overwrites_a_file() {
        let dir = temp_dir("names");
        std::fs::write(dir.join("set.wav"), b"keep me").unwrap();
        std::fs::write(dir.join("set (2).wav"), b"and me").unwrap();
        let s = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", 0, 0, None).unwrap();
        record(&mut job, &s, 0, 100_000, 0);
        let st = job.finish();
        assert_eq!(st.files, vec![dir.join("set (3).wav")]);
        assert_eq!(std::fs::read(dir.join("set.wav")).unwrap(), b"keep me");
        assert_eq!(std::fs::read(dir.join("set (2).wav")).unwrap(), b"and me");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Past a file's limit the recording goes on in the next part, with
    /// nothing lost or doubled at the joins.
    #[test]
    fn a_long_recording_goes_on_in_parts() {
        let dir = temp_dir("parts");
        let s = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", 0, 0, None)
            .unwrap()
            .max_data(10_000 * FRAME_BYTES);
        record(&mut job, &s, 0, 500_000, 0);
        let st = job.finish();
        assert_eq!(st.frames, 24_000);
        assert_eq!(
            st.files,
            vec![
                dir.join("set.wav"),
                dir.join("set part 2.wav"),
                dir.join("set part 3.wav")
            ]
        );
        let mut all = Vec::new();
        for (f, frames) in st.files.iter().zip([10_000, 10_000, 4_000]) {
            let (_, samples) = read(f);
            assert_eq!(samples.len(), frames * 2, "{}", f.display());
            all.extend(samples);
        }
        assert_eq!(all, reference(&s, 0, 24_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stop pressed straight away: no empty file is left behind.
    #[test]
    fn a_recording_with_nothing_in_it_leaves_no_file() {
        let dir = temp_dir("empty");
        let s = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", 1_000_000, 500_000, None).unwrap();
        assert!(job.pump(&s, 1_600_000, Some(1_000_000)).unwrap());
        let st = job.finish();
        assert_eq!(st.frames, 0);
        assert!(st.files.is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The header keeps up as it goes, and after a crash the next start
    /// puts the rest right.
    #[test]
    fn a_crash_loses_at_most_a_second() {
        let dir = temp_dir("crash");
        let marker = dir.join("recording.txt");
        let s = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", 0, 0, Some(marker.clone())).unwrap();
        record(&mut job, &s, 0, 2_500_000, 0);
        let path = job.status.files[0].clone();
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap().trim(),
            path.display().to_string()
        );
        // The process dies here: what's buffered reaches the disk, but the
        // header was last written at two seconds.
        let mut wav = job.wav.take().unwrap();
        wav.out.flush().unwrap();
        drop((job, wav));
        let b = std::fs::read(&path).unwrap();
        let said = u32::from_le_bytes(b[64..68].try_into().unwrap()) as u64 / FRAME_BYTES;
        assert!(
            said > 0 && 120_000 - said <= SYNC_FRAMES + CHUNK as u64,
            "the header says {said} frames"
        );
        assert_eq!(b.len() as u64, HEADER_LEN + 120_000 * FRAME_BYTES);

        assert_eq!(recover(&marker), vec![path.clone()]);
        assert!(!marker.exists());
        let (_, samples) = read(&path);
        assert_eq!(samples.len(), 120_000 * 2);
        assert_eq!(samples, reference(&s, 0, 120_000));
        // Nothing to do the second time, and other files are left alone.
        assert!(!fix_header(&path).unwrap());
        std::fs::write(dir.join("other.wav"), [0u8; 100]).unwrap();
        assert!(fix_header(&dir.join("other.wav")).is_err());
        assert_eq!(std::fs::read(dir.join("other.wav")).unwrap(), [0u8; 100]);
        assert!(recover(&marker).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Far behind the room (or the room clock jumped), the recording picks
    /// up from now instead of rendering a past the room has forgotten.
    #[test]
    fn falling_far_behind_skips_to_now() {
        let dir = temp_dir("behind");
        let s = snap(LocalParams::default());
        let mut job = Job::new(&dir, "set", 0, 0, None).unwrap();
        let whole = |frames: u64| frames / CHUNK as u64 * CHUNK as u64;
        assert!(!job.pump(&s, 1_000_000, None).unwrap());
        let first = job.status.frames;
        assert_eq!(first, whole(48_000));
        // Five seconds later: it skips them rather than render a past the
        // room has let go of.
        assert!(!job.pump(&s, 6_000_000, None).unwrap());
        assert_eq!(job.status.frames, first);
        let skipped = job.status.skipped_us;
        assert!((5_000_000..5_100_000).contains(&skipped), "{skipped}");
        assert!(!job.pump(&s, 6_500_000, None).unwrap());
        let second = job.status.frames;
        assert_eq!(second, first + whole(24_000));
        // Joining a room: its clock is hours away. It carries on from there.
        assert!(!job.pump(&s, -3_600_000_000, None).unwrap());
        assert!(!job.pump(&s, -3_599_900_000, None).unwrap());
        assert_eq!(job.status.frames, second + whole(4_800));
        assert_eq!(job.status.skipped_us, skipped);
        let st = job.finish();
        let (_, samples) = read(&st.files[0]);
        assert_eq!(samples.len() as u64, st.frames * 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real thing: a thread, the clock, and the file finished on stop.
    #[test]
    fn the_recorder_records_until_stop() {
        let dir = temp_dir("thread").join("Music");
        let snap = Arc::new(ArcSwap::from_pointee(snap(LocalParams::default())));
        let clock = Arc::new(SharedClock::new());
        let marker = dir.with_file_name("recording.txt");
        let rec = Recorder::start(&dir, "set", snap, clock, 100_000, Some(marker.clone())).unwrap();
        assert!(marker.exists());
        std::thread::sleep(Duration::from_millis(400));
        assert!(!rec.is_done());
        let st = rec.finish();
        assert!(st.finished && st.error.is_none(), "{st:?}");
        // About 0.4 s: the thread stops on the moment stop was pressed.
        assert!((0.35..1.0).contains(&st.seconds()), "{} s", st.seconds());
        let (_, samples) = read(st.file().unwrap());
        assert_eq!(samples.len() as u64, st.frames * 2);
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
