//! The queue of files to convert, one after the other.

use super::{App, takes::file_name};
use crate::{
    codec::{self, Format},
    jobs::Job,
    notice::Problem,
    render::{Order, Pool, render},
    state::{FileItem, Progress, Sound, Way},
};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Files {
    next: u32,
    job: Option<(u32, Way, Job)>,
    /// Shared with the takes and the copies of voices.
    pub engines: Pool,
    /// When each kind of engine was last in use, in the order of [`WAYS`].
    used: [f64; 2],
}

const WAYS: [Way; 2] = [Way::Natural, Way::AsLive];

/// Unused engines are freed after this many seconds.
const KEEP: f64 = 60.0;

impl Files {
    pub fn shut_down(&self) {
        self.job.iter().for_each(|j| j.2.cancel());
    }
}

impl App {
    pub(super) fn convert_files(&mut self, paths: Vec<PathBuf>, sound: Sound, format: Format) {
        let (first, way) = (self.files.next + 1, self.state.way);
        self.files.next += paths.len() as u32;
        self.state.files.edit(|l| {
            let new = paths.into_iter().zip(first..);
            l.extend(new.map(|(source, id)| FileItem { id, source, sound: sound.clone(), way, format, progress: Progress::Waiting, result: None }));
        });
    }

    fn edit_file(&mut self, id: u32, f: impl FnOnce(&mut FileItem)) {
        self.state.files.edit(|l| l.iter_mut().find(|i| i.id == id).map(f));
    }

    pub(super) fn cancel_file(&mut self, id: u32) {
        match &self.files.job {
            Some((running, _, job)) if *running == id => job.cancel(),
            _ => self.edit_file(id, |f| {
                if f.progress == Progress::Waiting {
                    f.progress = Progress::Failed("Cancelled.".into());
                }
            }),
        }
    }

    pub(super) fn retry_file(&mut self, id: u32) {
        self.edit_file(id, |f| {
            if matches!(f.progress, Progress::Failed(_)) {
                f.progress = Progress::Waiting;
            }
        });
    }

    pub(super) fn forget_file(&mut self, id: u32) {
        self.cancel_file(id);
        self.state.files.edit(|l| l.retain(|f| f.id != id));
    }

    pub(super) fn step_files(&mut self) {
        let at_work = [self.files.job.as_ref().map(|j| j.1), self.converting(), self.reads_first_line().then_some(Way::AsLive)];
        for (i, way) in WAYS.into_iter().enumerate() {
            if at_work.contains(&Some(way)) {
                self.files.used[i] = self.now;
            } else if self.now - self.files.used[i] > KEEP
                && let Some(engine) = self.files.engines.free(way)
            {
                // Giving the memory back can take a moment.
                let free = move |_: &Job| {
                    drop(engine);
                    Ok(())
                };
                self.spawn("free engine", free, |_, _| ());
            }
        }
        if let Some((id, _, job)) = &self.files.job {
            let (id, p) = (*id, Progress::Working(job.progress()));
            if self.state.files.iter().any(|f| f.id == id && f.progress != p) {
                self.edit_file(id, |f| f.progress = p);
            }
            return;
        }
        let Some(f) = self.state.files.iter().find(|f| f.progress == Progress::Waiting).cloned() else { return };
        let Some(voice) = self.voice(&f.sound.voice) else {
            return self.edit_file(f.id, |f| f.progress = Progress::Failed("This voice is no longer there.".into()));
        };
        let (studio, engines, cleanup, out, id) = (self.cfg.studio.clone(), self.files.engines.clone(), self.state.cleanup, self.export_folder(), f.id);
        let (name, way) = (file_name(&f.source), f.way);
        let work = move |job: &Job| {
            let audio = codec::read(&f.source, |p| job.go_on(0.05 * p))?;
            // The speaker may be anybody, so without enough speech there is no pitch to assume.
            let order = Order { voice, sound: f.sound, way: f.way, cleanup, user: None, first: false, hurry: false };
            let y = render(&*studio, &engines, &audio, &order, job)?;
            let (stem, name) = (f.source.file_stem().unwrap_or_default().to_string_lossy(), &order.voice.info.name);
            // Somebody who compares the two ways has to tell the files apart.
            let live = if f.way == Way::AsLive { ", as live" } else { "" };
            Ok(codec::export(&out, &format!("{stem} - {name}{live}"), &y, f.format, true)?)
        };
        let job = self.spawn("convert file", work, move |app, r| {
            app.files.job = None;
            match r {
                Ok(path) => app.edit_file(id, |f| (f.progress, f.result) = (Progress::Done, Some(path))),
                Err(e) => {
                    let why = e.to_string();
                    app.edit_file(id, |f| f.progress = Progress::Failed(why.clone()));
                    if e != crate::jobs::JobError::Cancelled {
                        app.raise(Problem::FileFailed { id, name, why });
                    }
                }
            }
        });
        self.edit_file(id, |f| f.progress = Progress::Working(0.0));
        self.files.job = Some((id, way, job));
    }
}
