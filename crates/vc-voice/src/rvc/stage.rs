//! Threads that hand work to each other in order. Jobs own their buffers and travel in both directions, so
//! nothing is copied or allocated for the hand-over.

use crate::{Result, VoiceError};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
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

enum Peek<J> {
    Job(J),
    Nothing,
    Closed,
}

impl<J> Pipe<J> {
    fn new() -> Arc<Self> {
        Arc::new(Self { queue: Mutex::new(Queue { jobs: VecDeque::with_capacity(16), closed: false }), changed: Condvar::new() })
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
    /// A job if one is there. Never waits: while another thread holds the lock, there is none.
    fn peek(&self) -> Peek<J> {
        match self.queue.try_lock().map(|mut q| (q.jobs.pop_front(), q.closed)) {
            Ok((Some(job), _)) => Peek::Job(job),
            Ok((None, true)) => Peek::Closed,
            _ => Peek::Nothing,
        }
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
pub struct Chain<J: Send + 'static> {
    first: Arc<Pipe<J>>,
    last: Arc<Pipe<J>>,
    threads: Vec<JoinHandle<()>>,
    /// Somebody waits for the results.
    urgent: Arc<AtomicBool>,
    /// Why a thread gave up.
    fault: Arc<OnceLock<VoiceError>>,
}

impl<J: Send + 'static> Chain<J> {
    /// The threads begin with the priority of any other work. After [`Chain::hurry`] each of them runs `on_thread`,
    /// once, before its next job.
    pub fn new(on_thread: fn(), stages: Vec<(&str, Work<J>)>) -> Result<Self> {
        let first = Pipe::new();
        let mut chain = Self { last: first.clone(), first, threads: Vec::new(), urgent: Arc::default(), fault: Arc::default() };
        for (name, mut work) in stages {
            let next = Pipe::new();
            let ends = Ends([std::mem::replace(&mut chain.last, next.clone()), next]);
            let (fault, urgent) = (chain.fault.clone(), chain.urgent.clone());
            let run = move || {
                let (Ends([jobs, done]), mut raised) = (&ends, false);
                while let Some(mut job) = jobs.take() {
                    if !raised && urgent.load(Relaxed) {
                        on_thread();
                        raised = true;
                    }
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

    pub fn hurry(&self) {
        self.urgent.store(true, Relaxed);
    }

    fn stopped(&self) -> VoiceError {
        self.fault.get().cloned().unwrap_or_else(|| VoiceError::Internal("a voice thread has stopped".into()))
    }
    pub fn start(&self, job: J) -> Result<()> {
        if self.first.put(job) { Ok(()) } else { Err(self.stopped()) }
    }
    /// The next finished job, if there is one now.
    pub fn poll(&self) -> Result<Option<J>> {
        match self.last.peek() {
            Peek::Job(job) => Ok(Some(job)),
            Peek::Nothing => Ok(None),
            Peek::Closed => Err(self.stopped()),
        }
    }
    /// The next finished job, in the order they were started. Waits for it.
    pub fn finish(&self) -> Result<J> {
        self.last.take().ok_or_else(|| self.stopped())
    }

    /// Stops the threads. False if one of them hangs in a driver: it is left behind after `patience`.
    pub fn end(&mut self, patience: Duration) -> bool {
        // Nobody wants the jobs that have not begun.
        self.first.lock().jobs.clear();
        self.first.close();
        let started = Instant::now();
        while !self.threads.iter().all(JoinHandle::is_finished) {
            if started.elapsed() > patience {
                self.threads.clear();
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        // A thread that panicked has said so already.
        self.threads.drain(..).for_each(|t| drop(t.join()));
        true
    }
}

impl<J: Send + 'static> Drop for Chain<J> {
    fn drop(&mut self) {
        // Networks must be gone before the process ends.
        self.end(Duration::from_secs(5));
    }
}
