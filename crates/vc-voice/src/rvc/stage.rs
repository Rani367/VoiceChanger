//! Threads that hand work to each other in order. Jobs own their buffers and travel in both directions, so
//! nothing is copied or allocated for the hand-over.

use crate::{Result, VoiceError};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    thread::JoinHandle,
};

/// A queue between two threads. (The channels of the standard library allocate when a receiver first waits.)
struct Pipe<J> {
    queue: Mutex<Queue<J>>,
    changed: Condvar,
}

struct Queue<J> {
    jobs: VecDeque<J>,
    closed: bool,
}

impl<J> Pipe<J> {
    fn new() -> Arc<Self> {
        // An engine has at most two jobs under way.
        Arc::new(Self { queue: Mutex::new(Queue { jobs: VecDeque::with_capacity(4), closed: false }), changed: Condvar::new() })
    }
    fn lock(&self) -> MutexGuard<'_, Queue<J>> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// False if the pipe is closed.
    fn put(&self, job: J) -> bool {
        let mut q = self.lock();
        if !q.closed {
            q.jobs.push_back(job);
            self.changed.notify_one();
        }
        !q.closed
    }
    /// Waits for a job. `None` once the pipe is closed and empty.
    fn take(&self) -> Option<J> {
        let q = self.changed.wait_while(self.lock(), |q| q.jobs.is_empty() && !q.closed);
        q.unwrap_or_else(|e| e.into_inner()).jobs.pop_front()
    }
    fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }
}

/// Closes the pipes on both sides of a thread however it ends, so that its neighbours end as well.
struct Ends<J>([Arc<Pipe<J>>; 2]);

impl<J> Drop for Ends<J> {
    fn drop(&mut self) {
        self.0.iter().for_each(|p| p.close());
    }
}

pub type Work<J> = Box<dyn FnMut(&mut J) -> Result<()> + Send>;

/// A chain of threads. Each works on one job after the other and passes it on.
pub struct Chain<J> {
    first: Arc<Pipe<J>>,
    last: Arc<Pipe<J>>,
    threads: Vec<JoinHandle<()>>,
    /// Why a thread gave up.
    fault: Arc<OnceLock<VoiceError>>,
}

impl<J: Send + 'static> Chain<J> {
    /// `on_thread` runs first on every thread.
    pub fn new(on_thread: fn(), stages: Vec<(&str, Work<J>)>) -> Result<Self> {
        let first = Pipe::new();
        let mut chain = Self { last: first.clone(), first, threads: Vec::new(), fault: Arc::default() };
        for (name, mut work) in stages {
            let next = Pipe::new();
            let ends = Ends([std::mem::replace(&mut chain.last, next.clone()), next]);
            let fault = chain.fault.clone();
            let run = move || {
                on_thread();
                let Ends([jobs, done]) = &ends;
                while let Some(mut job) = jobs.take() {
                    if let Err(e) = work(&mut job) {
                        let _ = fault.set(e);
                        return;
                    }
                    if !done.put(job) {
                        return;
                    }
                }
            };
            let thread = std::thread::Builder::new().name(name.into()).spawn(run);
            chain.threads.push(thread.map_err(|e| VoiceError::Internal(format!("no thread for {name}: {e}")))?);
        }
        Ok(chain)
    }

    fn stopped(&self) -> VoiceError {
        self.fault.get().cloned().unwrap_or_else(|| VoiceError::Internal("a voice thread has stopped".into()))
    }
    pub fn start(&self, job: J) -> Result<()> {
        if self.first.put(job) { Ok(()) } else { Err(self.stopped()) }
    }
    /// The next finished job, in the order they were started. Waits for it.
    pub fn finish(&self) -> Result<J> {
        self.last.take().ok_or_else(|| self.stopped())
    }
}

impl<J> Drop for Chain<J> {
    fn drop(&mut self) {
        // Nobody wants the jobs that have not begun.
        self.first.lock().jobs.clear();
        self.first.close();
        // Networks must be gone before the process ends. A thread that panicked has said so already.
        self.threads.drain(..).for_each(|t| drop(t.join()));
    }
}
