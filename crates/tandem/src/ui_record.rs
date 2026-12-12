//! The REC button in the top bar: recording the set to a WAV file. The
//! recording itself is `tandem_core::record`, on a thread of its own.

use crate::app::TandemApp;
use crate::ui_deck_check::show_file;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use tandem_core::record::{self, clock_text, RecordStatus, Recorder, Stamp};

const REC_RED: Color32 = Color32::from_rgb(210, 45, 45);

impl TandemApp {
    /// Where recordings go: the folder picked in Settings → Audio, or else
    /// the Music folder (Windows' own, wherever it has been moved to).
    pub(crate) fn record_dir(&self) -> PathBuf {
        self.settings
            .record_dir
            .clone()
            .or_else(|| self.paths.music_dir.clone())
            .unwrap_or_else(|| self.paths.data_dir.join("Recordings"))
    }

    /// REC: start recording the room from this moment.
    fn start_recording(&mut self) {
        let dir = self.record_dir();
        let (snap, clock, delay) = {
            let s = self.session.lock();
            (s.snapshot_handle(), s.clock(), s.bcast_delay_us)
        };
        let stem = record::file_stem(local_stamp());
        let marker = Some(self.paths.recording_marker.clone());
        match Recorder::start(&dir, &stem, snap, clock, delay, marker) {
            Ok(r) => self.recorder = Some(r),
            Err(e) => {
                log::error!("Couldn't start recording in {}: {e}", dir.display());
                self.toast(format!(
                    "Couldn't start recording in {}: {e}. Pick another folder in Settings → Audio.",
                    dir.display()
                ));
            }
        }
    }

    /// Each frame: once a recording's file is finished (stopped, or the
    /// disk failed it), say where it is.
    pub(crate) fn follow_recorder(&mut self) {
        if !self.recorder.as_ref().is_some_and(Recorder::is_done) {
            return;
        }
        if let Some(r) = self.recorder.take() {
            let st = r.finish();
            self.recording_done(st);
        }
    }

    /// Tandem is closing: finish the file before it goes.
    pub(crate) fn finish_recording_now(&mut self) {
        if let Some(r) = self.recorder.take() {
            let st = r.finish();
            if let Some(f) = st.file() {
                log::info!(
                    "Recording saved as Tandem closed: {} ({})",
                    f.display(),
                    clock_text(st.seconds())
                );
            }
        }
    }

    fn recording_done(&mut self, st: RecordStatus) {
        let len = clock_text(st.seconds());
        let parts = match st.files.len() {
            0 | 1 => String::new(),
            n => format!(" in {n} parts (WAV files stop at 4 GB)"),
        };
        let msg = match (st.file(), &st.error) {
            (Some(f), None) => format!("Recording saved{parts}: {} ({len})", f.display()),
            (Some(f), Some(e)) => format!(
                "Recording stopped: {e}. Saved up to then{parts}: {} ({len})",
                f.display()
            ),
            (None, Some(e)) => format!("Recording failed: {e}"),
            (None, None) => "Nothing was recorded: stopped straight away.".to_string(),
        };
        log::info!("{msg}");
        if st.skipped_us > 0 {
            log::warn!(
                "The recording skipped {:.1} s where it fell behind or the room clock jumped",
                st.skipped_us as f64 / 1e6
            );
        }
        if let Some(f) = st.file() {
            self.last_recording = Some(f.to_path_buf());
        }
        self.toast(msg);
    }

    /// The REC button, and beside it, once there's a recording, a button
    /// that shows it in Explorer. In a right-to-left layout.
    pub(crate) fn rec_button(&mut self, ui: &mut egui::Ui) {
        let dir = self.record_dir();
        match &mut self.recorder {
            None => {
                let r = ui
                    .add(egui::Button::new(RichText::new("● REC").color(REC_RED)))
                    .on_hover_text(format!(
                        "Record the set to a WAV file in {}. It starts now and is saved by itself when you stop.\n\nIt's the room's master mix, with every DJ's moves where they were made (as the broadcast feed has them), not your headphones, and not turned down by your own master level. Only this PC records. The folder is in Settings → Audio.",
                        dir.display()
                    ));
                if r.clicked() {
                    self.start_recording();
                }
            }
            Some(rec) if rec.stopping() => {
                ui.add_enabled(
                    false,
                    egui::Button::new(format!("Saving… {}", clock_text(rec.elapsed().as_secs_f64()))),
                )
                .on_disabled_hover_text(
                    "Finishing the file: the recording runs as far behind the room as the broadcast feed, so the last moves before you stopped are in it.",
                );
            }
            Some(rec) => {
                let st = rec.status();
                let text = format!("■ REC {}", clock_text(rec.elapsed().as_secs_f64()));
                let mut tip = match st.file() {
                    Some(f) => format!("Recording to {}.", f.display()),
                    None => "Recording.".to_string(),
                };
                tip.push_str(" Click to stop: the file is saved by itself.");
                if st.skipped_us > 0 {
                    tip.push_str(&format!(
                        "\n\n⚠ {:.1} s left out: the PC fell behind, or the room's clock jumped (joining a room).",
                        st.skipped_us as f64 / 1e6
                    ));
                }
                let r = ui
                    .add(
                        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
                            .fill(REC_RED),
                    )
                    .on_hover_text(tip);
                if r.clicked() {
                    rec.stop();
                }
            }
        }
        if self.recorder.is_none() {
            if let Some(f) = self.last_recording.clone() {
                if ui
                    .small_button("📁")
                    .on_hover_text(format!(
                        "Show the last recording in Explorer: {}",
                        f.display()
                    ))
                    .clicked()
                {
                    show_file(&f);
                }
            }
        }
    }

    /// Settings → Audio: where recordings go.
    pub(crate) fn record_settings(&mut self, ui: &mut egui::Ui) {
        let dir = self.record_dir();
        ui.horizontal(|ui| {
            ui.label("Recordings folder");
            if ui.small_button("Change…").clicked() {
                if let Some(d) = rfd::FileDialog::new()
                    .set_title("Save recordings in")
                    .set_directory(&dir)
                    .pick_folder()
                {
                    self.settings.record_dir = Some(d);
                    self.mark_dirty();
                }
            }
            if self.settings.record_dir.is_some()
                && self.paths.music_dir.is_some()
                && ui
                    .small_button("Music folder")
                    .on_hover_text("Save recordings in your Music folder again.")
                    .clicked()
            {
                self.settings.record_dir = None;
                self.mark_dirty();
            }
            if ui.small_button("Open").clicked() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer").arg(&dir).spawn();
            }
            ui.label(RichText::new(dir.display().to_string()).small().weak());
        });
        ui.label(
            RichText::new(
                "● REC in the top bar records the room's master mix to a WAV file here (24-bit, 48 kHz, stereo), named \"Tandem recording\" with the date and time. \
                 It starts when you press it and is saved when you press it again, with every DJ's moves where they were made (it runs as far behind the room as the broadcast feed). \
                 Your headphones and your own master level aren't in it.",
            )
            .small()
            .weak(),
        );
    }
}

/// Now on this PC's clock, for a file name.
#[cfg(windows)]
fn local_stamp() -> Stamp {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only fills in the struct it's given.
    let t = unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    Stamp {
        year: t.wYear as i32,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
    }
}

/// Elsewhere (a development build): UTC.
#[cfg(not(windows))]
fn local_stamp() -> Stamp {
    Stamp::from_unix(crate::ui_deck_check::now_secs() as i64)
}
