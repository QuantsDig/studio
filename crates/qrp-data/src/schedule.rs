//! Priority scheduling of the compute work of one process (docs/spec/runtime.md §3).
//!
//! Every job asks a [`Scheduler`] for its turn with a [`Priority`] (`Live` before
//! `Interactive` before `Batch`; first come first served within one) and a [`Weight`]
//! (`Heavy` for a Preview, a sweep or a derived-store build; `Light` for a live judgement).
//! At most [`Scheduler::limit`] jobs run at once, at most [`HEAVY_RUNNING`] `Heavy` jobs run at
//! once, and at most [`HEAVY_STARTED`] `Heavy` jobs have started and not finished (the running
//! ones and one paused), so that the process stays within its memory bound.
//! A `Light` job does not wait behind a `Heavy` job that only those heavy limits hold (a chart's
//! read behind queued Previews): it starts when a room is free.
//!
//! Long work yields at safe points by calling [`checkpoint`]: between the sets of a sweep,
//! at every window and instrument of an evaluation, and at every day of a day loop. When a
//! job of a higher priority waits and would start if the caller paused, the caller pauses
//! there (its thread blocks, holding its state as it is) and goes on once the higher work
//! leaves room; nothing it computes changes, so its outputs are the same bit for bit. Where
//! no job is running on the thread (a test, the bench, the CLI), [`checkpoint`] does nothing.
//!
//! A job is cancelled with its [`Canceller`]: a job that has not started never starts, and
//! a running or paused job sees [`Ticket::is_cancelled`] at its next safe point (a paused one
//! first gets its turn back, so the limits hold).
//!
//! A running job may split its work over more threads with [`lanes`]: each extra lane is a
//! room of the parallel limit, taken only when it is free now (a job never waits for one),
//! with the job's priority and its place in the order, and with its own safe points. A lane
//! adds no `Heavy` job: it works on the job's own data (its memory is the job's).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The environment variable that sets the number of rooms of this host (a whole number of
/// at least 1), in place of the default of [`parallel_limit`].
pub const ROOMS_ENV: &str = "QRP_ROOMS";

/// How many `Heavy` jobs may run at once (2026-11-14, the user's decision: 3, in place of 1,
/// so that a long query does not make a Preview on the screen wait). The jobs share the rooms
/// of the parallel limit, so a heavy job is not faster for it, but the others start. Measured
/// on the Mac (7 rooms), N heavy QQL queries at once peak at 148 / 283 / 430 / 524 MB of
/// footprint for N = 1 to 4.
pub const HEAVY_RUNNING: usize = 3;

/// How many `Heavy` jobs may have started and not finished: the running ones and one paused
/// under them (a Preview that a higher priority pushed aside). A Preview's peak RSS is bounded
/// by its window budget (about 100 MB for a 20-set sweep of 5 years of 4,400 instruments, a
/// QQL query about 140 MB at 3 at once on the Mac).
pub const HEAVY_STARTED: usize = HEAVY_RUNNING + 1;

/// The parallel limit of this host (the rooms): `QRP_ROOMS` when it is set to a whole number
/// of at least 1, else the logical CPUs − 1 (at least 1), so that a host with more cores runs
/// more of a job's work at once. The core left over is for the threads outside the
/// scheduler's jobs (runtime.md §3).
pub fn parallel_limit() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    rooms(cpus, std::env::var(ROOMS_ENV).ok().as_deref())
}

/// [`parallel_limit`] of a host with `cpus` logical CPUs and the value of `QRP_ROOMS`.
fn rooms(cpus: usize, set: Option<&str>) -> usize {
    set.and_then(|text| text.trim().parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or_else(|| cpus.saturating_sub(1).max(1))
}

/// Which work goes first: lower is earlier.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Priority {
    /// Today's judgement.
    Live = 0,
    /// A Preview someone waits for on the screen (Strategy with `parameters`, Feature).
    Interactive = 1,
    /// A sweep (`parameter_sets`) and the derived store's daily build.
    Batch = 2,
}

impl Priority {
    pub fn code(self) -> &'static str {
        match self {
            Priority::Live => "live",
            Priority::Interactive => "interactive",
            Priority::Batch => "batch",
        }
    }
}

/// How much memory a job holds while it runs or is paused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    /// The state of one day (a live judgement from the derived store).
    Light,
    /// A Preview's window (see [`HEAVY_STARTED`]).
    Heavy,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Not started yet.
    Waiting,
    Running,
    /// Started, and waiting at a safe point for its turn back.
    Paused,
}

#[derive(Clone, Debug)]
struct Job {
    priority: Priority,
    heavy: bool,
    phase: Phase,
    cancelled: bool,
    /// The job's place among the jobs of its priority: its own id, or for an extra lane
    /// ([`lanes`]) the id of the job it works for, so that a paused lane resumes before any
    /// job that came after that one.
    order: u64,
}

/// The jobs by arrival (their id), which also orders jobs of one priority.
#[derive(Clone, Default)]
struct State {
    jobs: BTreeMap<u64, Job>,
    next: u64,
    /// Jobs started over the scheduler's life, for the tests.
    started: u64,
}

/// No higher priority waits.
const NONE_WAITING: u8 = u8::MAX;

/// See the module.
pub struct Scheduler {
    limit: usize,
    state: Mutex<State>,
    changed: Condvar,
    /// The best priority among the jobs that wait to start or to resume ([`NONE_WAITING`]
    /// when none), so that a safe point with nothing to yield to takes no lock.
    best_waiting: AtomicU8,
}

/// How many jobs are in each phase.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Snapshot {
    pub running: usize,
    pub waiting: usize,
    pub paused: usize,
    /// Jobs started over the scheduler's life.
    pub started: u64,
}

/// A job's [`Ticket::wait`] or [`Ticket::run`] ended without running it: it was cancelled
/// before it started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the job was cancelled before it started")
    }
}

impl std::error::Error for Cancelled {}

impl Scheduler {
    /// A scheduler running at most `limit` jobs at once (at least 1).
    pub fn new(limit: usize) -> Arc<Scheduler> {
        Arc::new(Scheduler {
            limit: limit.max(1),
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            best_waiting: AtomicU8::new(NONE_WAITING),
        })
    }

    /// A scheduler with this host's [`parallel_limit`].
    pub fn for_host() -> Arc<Scheduler> {
        Scheduler::new(parallel_limit())
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues a job. It starts with [`Ticket::wait`] or [`Ticket::run`]; dropping the ticket
    /// withdraws or finishes it.
    pub fn submit(self: &Arc<Self>, priority: Priority, weight: Weight) -> Ticket {
        let mut state = self.lock();
        let id = state.next;
        state.next += 1;
        state.jobs.insert(
            id,
            Job {
                priority,
                heavy: weight == Weight::Heavy,
                phase: Phase::Waiting,
                cancelled: false,
                order: id,
            },
        );
        self.admit(&mut state);
        let held = (state.jobs[&id].phase == Phase::Waiting).then(|| {
            let running = |f: fn(&(&u64, &Job)) -> bool| {
                state
                    .jobs
                    .iter()
                    .filter(|(_, j)| j.phase == Phase::Running)
                    .filter(f)
                    .count()
            };
            Held {
                heavy: running(|(_, j)| j.heavy),
                lanes: running(|(id, j)| j.order != **id),
                light: running(|(id, j)| !j.heavy && j.order == **id),
                ahead: state
                    .jobs
                    .iter()
                    .filter(|(other, j)| **other != id && j.phase != Phase::Running)
                    .count(),
            }
        });
        drop(state);
        Ticket {
            handle: Handle {
                scheduler: Arc::clone(self),
                id,
                order: id,
                priority,
                cancelled: Arc::new(AtomicBool::new(false)),
                paused_nanos: Arc::new(AtomicU64::new(0)),
                pauses: Arc::new(AtomicU64::new(0)),
            },
            submitted: Instant::now(),
            queued: None,
            held,
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = self.lock();
        let count = |phase| state.jobs.values().filter(|j| j.phase == phase).count();
        Snapshot {
            running: count(Phase::Running),
            waiting: state
                .jobs
                .values()
                .filter(|j| j.phase == Phase::Waiting && !j.cancelled)
                .count(),
            paused: count(Phase::Paused),
            started: state.started,
        }
    }

    /// The jobs that start or resume now, in order: the waiting and paused jobs by priority
    /// and arrival, as long as there is a room. No job takes a room before a job of a higher
    /// priority, or an earlier one of its own, that could take it. A `Heavy` job that the
    /// heavy limits hold (not the rooms) could not: the `Light` jobs behind it start in the
    /// rooms that are free (they hold no window, so the memory bound is the same), and the
    /// `Heavy` jobs behind it wait as before.
    fn plan(&self, state: &State) -> Vec<u64> {
        let running = |heavy_only: bool| {
            state
                .jobs
                .values()
                .filter(|j| j.phase == Phase::Running && (j.heavy || !heavy_only))
                .count()
        };
        let (mut running_all, mut running_heavy) = (running(false), running(true));
        let mut started_heavy = state
            .jobs
            .values()
            .filter(|j| j.heavy && j.phase != Phase::Waiting)
            .count();
        let mut candidates: Vec<(Priority, u64, u64)> = state
            .jobs
            .iter()
            .filter(|(_, j)| match j.phase {
                Phase::Waiting => !j.cancelled,
                Phase::Paused => true,
                Phase::Running => false,
            })
            .map(|(id, j)| (j.priority, j.order, *id))
            .collect();
        candidates.sort_unstable();
        let mut out = Vec::new();
        // A `Heavy` job did not fit for the heavy limits: no later `Heavy` job passes it.
        let mut heavy_held = false;
        for (_, _, id) in candidates {
            if running_all >= self.limit {
                break;
            }
            let job = &state.jobs[&id];
            if job.heavy {
                let fits = !heavy_held
                    && running_heavy < HEAVY_RUNNING
                    && (job.phase == Phase::Paused || started_heavy < HEAVY_STARTED);
                if !fits {
                    heavy_held = true;
                    continue;
                }
            }
            out.push(id);
            running_all += 1;
            if job.heavy {
                running_heavy += 1;
                if job.phase == Phase::Waiting {
                    started_heavy += 1;
                }
            }
        }
        out
    }

    /// Starts or resumes what [`Scheduler::plan`] says, and wakes the waiters.
    fn admit(&self, state: &mut State) {
        for id in self.plan(state) {
            let job = state.jobs.get_mut(&id).expect("planned");
            if job.phase == Phase::Waiting {
                state.started += 1;
            }
            job.phase = Phase::Running;
        }
        let best = state
            .jobs
            .values()
            .filter(|j| match j.phase {
                Phase::Waiting => !j.cancelled,
                Phase::Paused => true,
                Phase::Running => false,
            })
            .map(|j| j.priority as u8)
            .min()
            .unwrap_or(NONE_WAITING);
        self.best_waiting.store(best, Ordering::Release);
        self.changed.notify_all();
    }

    /// Whether running job `id` should pause: a job of a higher priority waits and would
    /// start or resume if `id` paused.
    fn preempted(&self, state: &State, id: u64) -> bool {
        let Some(me) = state.jobs.get(&id) else {
            return false;
        };
        if me.phase != Phase::Running {
            return false;
        }
        let mut paused = state.clone();
        paused.jobs.get_mut(&id).expect("present").phase = Phase::Paused;
        self.plan(&paused)
            .iter()
            .any(|other| paused.jobs[other].priority < me.priority)
    }
}

/// What a running job's safe points need: shared with the thread's [`checkpoint`] hook.
#[derive(Clone)]
struct Handle {
    scheduler: Arc<Scheduler>,
    id: u64,
    /// The id of the job this one works for ([`Job::order`]).
    order: u64,
    priority: Priority,
    cancelled: Arc<AtomicBool>,
    paused_nanos: Arc<AtomicU64>,
    /// How many times the job and its lanes paused at safe points.
    pauses: Arc<AtomicU64>,
}

impl Handle {
    /// Pauses while a higher priority needs the room (see the module).
    fn yield_point(&self) {
        let scheduler = &*self.scheduler;
        if scheduler.best_waiting.load(Ordering::Acquire) >= self.priority as u8 {
            return;
        }
        let mut state = scheduler.lock();
        if !scheduler.preempted(&state, self.id) {
            return;
        }
        let started = Instant::now();
        state.jobs.get_mut(&self.id).expect("present").phase = Phase::Paused;
        scheduler.admit(&mut state);
        while state.jobs[&self.id].phase != Phase::Running {
            state = scheduler
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
        self.paused_nanos
            .fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.pauses.fetch_add(1, Ordering::Relaxed);
    }
}

/// One job of a [`Scheduler`]. Dropping it ends the job (or withdraws it when it has not
/// started) and lets the next one in.
pub struct Ticket {
    handle: Handle,
    submitted: Instant,
    /// How long it waited to start, once it started.
    queued: Option<Duration>,
    held: Option<Held>,
}

/// What a job that did not start at once found when it was queued: the running `Heavy` jobs,
/// extra lanes and `Light` jobs (together the rooms in use), and the other jobs that waited
/// or were paused. For the logs: it says what a wait was for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Held {
    pub heavy: usize,
    pub lanes: usize,
    pub light: usize,
    pub ahead: usize,
}

/// Cancels a job from another thread (see the module).
#[derive(Clone)]
pub struct Canceller {
    scheduler: Arc<Scheduler>,
    id: u64,
    cancelled: Arc<AtomicBool>,
}

impl Canceller {
    pub fn cancel(&self) {
        let mut state = self.scheduler.lock();
        self.cancelled.store(true, Ordering::Release);
        if let Some(job) = state.jobs.get_mut(&self.id) {
            job.cancelled = true;
        }
        self.scheduler.admit(&mut state);
    }
}

impl Ticket {
    pub fn priority(&self) -> Priority {
        self.handle.priority
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            scheduler: Arc::clone(&self.handle.scheduler),
            id: self.handle.id,
            cancelled: Arc::clone(&self.handle.cancelled),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.handle.cancelled.load(Ordering::Acquire)
    }

    /// Blocks until the job starts. `Err` when it was cancelled first.
    pub fn wait(&mut self) -> Result<(), Cancelled> {
        if self.queued.is_some() {
            return Ok(());
        }
        let scheduler = &*self.handle.scheduler;
        let mut state = scheduler.lock();
        loop {
            let job = &state.jobs[&self.handle.id];
            if job.phase == Phase::Running {
                break;
            }
            if job.cancelled && job.phase == Phase::Waiting {
                return Err(Cancelled);
            }
            state = scheduler
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
        self.queued = Some(self.submitted.elapsed());
        Ok(())
    }

    /// Waits for the job's turn, then runs `f` on this thread with this job's safe points
    /// ([`checkpoint`]) and ends the job. `Err` when it was cancelled before it started.
    pub fn run<R>(mut self, f: impl FnOnce(&Ticket) -> R) -> Result<R, Cancelled> {
        self.wait()?;
        let _hook = Hook::install(self.handle.clone());
        Ok(f(&self))
    }

    /// A safe point of this job (as [`checkpoint`]): pauses while a higher priority needs
    /// the room. `Break` when the job is cancelled.
    pub fn checkpoint(&self) -> ControlFlow<()> {
        self.handle.yield_point();
        if self.is_cancelled() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    /// How long the job waited to start (until now while it waits).
    pub fn queued(&self) -> Duration {
        self.queued.unwrap_or_else(|| self.submitted.elapsed())
    }

    /// What it found when it was queued, when it did not start at once.
    pub fn held(&self) -> Option<Held> {
        self.held
    }

    /// How long it was paused at safe points.
    pub fn paused(&self) -> Duration {
        Duration::from_nanos(self.handle.paused_nanos.load(Ordering::Relaxed))
    }

    /// How many times it and its lanes paused at safe points.
    pub fn pauses(&self) -> u64 {
        self.handle.pauses.load(Ordering::Relaxed)
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let scheduler = &*self.handle.scheduler;
        let mut state = scheduler.lock();
        state.jobs.remove(&self.handle.id);
        scheduler.admit(&mut state);
    }
}

thread_local! {
    /// The job running on this thread ([`Ticket::run`], [`Lane::run`]), for its safe points
    /// and its extra lanes.
    static HOOK: RefCell<Option<Rc<Handle>>> = const { RefCell::new(None) };
}

/// Installs a thread's job for its scope and restores the one before.
struct Hook(Option<Rc<Handle>>);

impl Hook {
    fn install(handle: Handle) -> Hook {
        Hook(HOOK.with(|h| h.borrow_mut().replace(Rc::new(handle))))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let previous = self.0.take();
        HOOK.with(|h| *h.borrow_mut() = previous);
    }
}

/// A safe point of long work: when the job running on this thread ([`Ticket::run`]) should
/// make room for a higher priority, it pauses here until its turn comes back. Does nothing
/// elsewhere. Cheap when nothing of a higher priority waits (one atomic load).
pub fn checkpoint() {
    let hook = HOOK.with(|h| h.borrow().clone());
    if let Some(hook) = hook {
        hook.yield_point();
    }
}

/// An extra lane of the job running on the thread that asked for it ([`lanes`]): one room
/// of the parallel limit, running from the start. [`Lane::run`] runs work on another thread
/// with the lane's safe points; dropping the lane gives the room back.
pub struct Lane {
    handle: Handle,
}

impl Lane {
    /// Runs `f` on this thread as the lane: [`checkpoint`] in `f` pauses the lane while a
    /// higher priority needs its room, and [`lanes`] in `f` asks for more lanes of the same
    /// job. Threads may run on one lane one after the other: a lane is one room, so the caller
    /// lets only one of them work at a time.
    pub fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        let _hook = Hook::install(self.handle.clone());
        f()
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        let scheduler = &*self.handle.scheduler;
        let mut state = scheduler.lock();
        state.jobs.remove(&self.handle.id);
        scheduler.admit(&mut state);
    }
}

/// Up to `want` extra lanes for the job running on this thread, each taken only when its
/// room is free now: a lane starts at once, after every job that waits before it (a higher
/// priority, or an earlier job of the same one), within the parallel limit. None outside a
/// job (a test, the bench, the CLI), so work there stays on its one thread.
pub fn lanes(want: usize) -> Vec<Lane> {
    let Some(parent) = HOOK.with(|h| h.borrow().clone()) else {
        return Vec::new();
    };
    let scheduler = &parent.scheduler;
    let mut state = scheduler.lock();
    let mut out = Vec::new();
    while out.len() < want {
        let id = state.next;
        state.next += 1;
        state.jobs.insert(
            id,
            Job {
                priority: parent.priority,
                heavy: false,
                phase: Phase::Waiting,
                cancelled: false,
                order: parent.order,
            },
        );
        if !scheduler.plan(&state).contains(&id) {
            state.jobs.remove(&id);
            break;
        }
        state.jobs.get_mut(&id).expect("inserted").phase = Phase::Running;
        state.started += 1;
        out.push(Lane {
            handle: Handle {
                scheduler: Arc::clone(scheduler),
                id,
                order: parent.order,
                priority: parent.priority,
                cancelled: Arc::clone(&parent.cancelled),
                paused_nanos: Arc::clone(&parent.paused_nanos),
                pauses: Arc::clone(&parent.pauses),
            },
        });
    }
    scheduler.admit(&mut state);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn wait_until(scheduler: &Scheduler, done: impl Fn(Snapshot) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(scheduler.snapshot()) {
            assert!(Instant::now() < deadline, "{:?}", scheduler.snapshot());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// With the room taken, waiting jobs start by priority, then by arrival.
    #[test]
    fn starts_by_priority_then_arrival() {
        let scheduler = Scheduler::new(1);
        let mut first = scheduler.submit(Priority::Batch, Weight::Heavy);
        first.wait().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut threads = Vec::new();
        for (name, priority, weight) in [
            ("batch", Priority::Batch, Weight::Heavy),
            ("interactive", Priority::Interactive, Weight::Heavy),
            ("live-1", Priority::Live, Weight::Light),
            ("live-2", Priority::Live, Weight::Light),
        ] {
            let ticket = scheduler.submit(priority, weight);
            let tx = tx.clone();
            threads.push(std::thread::spawn(move || {
                ticket.run(|_| tx.send(name).unwrap()).unwrap();
            }));
        }
        wait_until(&scheduler, |s| s.waiting == 4);
        drop(first);
        for thread in threads {
            thread.join().unwrap();
        }
        let order: Vec<&str> = rx.try_iter().collect();
        assert_eq!(order, ["live-1", "live-2", "interactive", "batch"]);
    }

    /// A live job queued behind a running job takes its room at the next safe point; the
    /// paused job goes on after it, and a later job of the paused job's priority waits for
    /// the paused one.
    #[test]
    fn a_higher_priority_takes_the_room_at_a_safe_point() {
        let scheduler = Scheduler::new(1);
        let (tx, rx) = mpsc::channel::<String>();
        let batch = scheduler.submit(Priority::Batch, Weight::Heavy);
        let (at_point, go) = (mpsc::channel::<()>(), mpsc::channel::<()>());
        let long = {
            let tx = tx.clone();
            std::thread::spawn(move || {
                batch
                    .run(|_| {
                        tx.send("batch 1".into()).unwrap();
                        at_point.0.send(()).unwrap();
                        go.1.recv().unwrap();
                        checkpoint();
                        tx.send("batch 2".into()).unwrap();
                    })
                    .unwrap();
            })
        };
        at_point.1.recv().unwrap();
        let later_batch = scheduler.submit(Priority::Batch, Weight::Heavy);
        let live = scheduler.submit(Priority::Live, Weight::Light);
        let threads = [("later batch", later_batch), ("live", live)].map(|(name, ticket)| {
            let tx = tx.clone();
            std::thread::spawn(move || ticket.run(|_| tx.send(name.into()).unwrap()).unwrap())
        });
        wait_until(&scheduler, |s| s.waiting == 2 && s.running == 1);
        go.0.send(()).unwrap();
        long.join().unwrap();
        for thread in threads {
            thread.join().unwrap();
        }
        let order: Vec<String> = rx.try_iter().collect();
        assert_eq!(order, ["batch 1", "live", "batch 2", "later batch"]);
    }

    /// No job pauses when the waiting one would not start anyway, or is not of a higher
    /// priority.
    #[test]
    fn pauses_only_for_a_higher_priority_that_would_start() {
        let scheduler = Scheduler::new(2);
        let mut batch = scheduler.submit(Priority::Batch, Weight::Heavy);
        batch.wait().unwrap();
        // A light live job fits beside it: it starts without a pause.
        let mut live = scheduler.submit(Priority::Live, Weight::Light);
        live.wait().unwrap();
        assert!(!scheduler.preempted(&scheduler.lock(), batch.handle.id));
        // Another batch job of the same priority does not preempt.
        let other = scheduler.submit(Priority::Batch, Weight::Heavy);
        assert!(!scheduler.preempted(&scheduler.lock(), batch.handle.id));
        // A heavy interactive job does: the batch job's room (the rooms are two) is what it needs.
        let interactive = scheduler.submit(Priority::Interactive, Weight::Heavy);
        assert!(scheduler.preempted(&scheduler.lock(), batch.handle.id));
        drop((other, interactive, live));
    }

    /// At most `limit` jobs run at once, at most [`HEAVY_RUNNING`] heavy ones, and at most
    /// [`HEAVY_STARTED`] heavy ones have started.
    #[test]
    fn keeps_the_parallel_and_heavy_limits() {
        let scheduler = Scheduler::new(3);
        let mut lives: Vec<Ticket> = (0..5)
            .map(|_| scheduler.submit(Priority::Live, Weight::Light))
            .collect();
        assert_eq!(
            scheduler.snapshot(),
            Snapshot {
                running: 3,
                waiting: 2,
                paused: 0,
                started: 3
            }
        );
        let heavy = scheduler.submit(Priority::Batch, Weight::Heavy);
        assert_eq!(scheduler.snapshot().waiting, 3);
        // The live jobs that wait go first, then the batch job.
        drop(lives.remove(0));
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (3, 2)
        );
        drop(lives.remove(0));
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (3, 1)
        );
        drop(lives.remove(0));
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (3, 0)
        );
        lives.clear();
        drop(heavy);
        assert_eq!(scheduler.snapshot().running, 0);
        // Heavy jobs run together up to the limit (with rooms for them), not beyond.
        let scheduler = Scheduler::new(HEAVY_RUNNING + 2);
        let mut heavy: Vec<Ticket> = (0..HEAVY_RUNNING + 1)
            .map(|_| scheduler.submit(Priority::Batch, Weight::Heavy))
            .collect();
        assert_eq!(scheduler.snapshot().running, HEAVY_RUNNING);
        assert_eq!(scheduler.snapshot().waiting, 1);
        drop(heavy.remove(0));
        assert_eq!(scheduler.snapshot().running, HEAVY_RUNNING);
        assert_eq!(scheduler.snapshot().waiting, 0);
        heavy.clear();
        assert_eq!(scheduler.snapshot().running, 0);

        // Many threads at once: the counts never pass the limits.
        let scheduler = Scheduler::new(3);
        let peak = Arc::new(Mutex::new((0usize, 0usize, 0usize, 0usize)));
        let threads: Vec<_> = (0..24)
            .map(|k| {
                let (priority, weight) = match k % 3 {
                    0 => (Priority::Live, Weight::Light),
                    1 => (Priority::Interactive, Weight::Heavy),
                    _ => (Priority::Batch, Weight::Heavy),
                };
                let ticket = scheduler.submit(priority, weight);
                let peak = Arc::clone(&peak);
                let scheduler = Arc::clone(&scheduler);
                std::thread::spawn(move || {
                    ticket
                        .run(|_| {
                            for _ in 0..20 {
                                {
                                    let state = scheduler.lock();
                                    let running: Vec<&Job> = state
                                        .jobs
                                        .values()
                                        .filter(|j| j.phase == Phase::Running)
                                        .collect();
                                    let heavy_started = state
                                        .jobs
                                        .values()
                                        .filter(|j| j.heavy && j.phase != Phase::Waiting)
                                        .count();
                                    let mut peak = peak.lock().unwrap();
                                    peak.0 = peak.0.max(running.len());
                                    peak.1 = peak.1.max(running.iter().filter(|j| j.heavy).count());
                                    peak.2 = peak.2.max(heavy_started);
                                    peak.3 += 1;
                                }
                                checkpoint();
                                std::thread::sleep(Duration::from_micros(200));
                            }
                        })
                        .unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let peak = *peak.lock().unwrap();
        assert!(peak.0 <= 3, "running {peak:?}");
        assert!(peak.1 <= HEAVY_RUNNING, "heavy running {peak:?}");
        assert!(peak.2 <= HEAVY_STARTED, "heavy started {peak:?}");
        assert_eq!(peak.3, 24 * 20);
        assert_eq!(scheduler.snapshot().started, 24);
    }

    /// A light job passes the heavy jobs that the heavy limits hold, in the rooms that are
    /// free; a heavy job passes none of them, and nothing passes for a full house.
    #[test]
    fn a_light_job_does_not_wait_behind_a_heavy_job_the_heavy_limits_hold() {
        let scheduler = Scheduler::new(HEAVY_RUNNING + 2);
        let mut heavy: Vec<Ticket> = (0..HEAVY_RUNNING + 2)
            .map(|_| scheduler.submit(Priority::Interactive, Weight::Heavy))
            .collect();
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (HEAVY_RUNNING, 2)
        );
        // Behind two waiting heavy jobs of its own priority, and of a higher one.
        let light = scheduler.submit(Priority::Interactive, Weight::Light);
        let batch = scheduler.submit(Priority::Batch, Weight::Light);
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (HEAVY_RUNNING + 2, 2)
        );
        // The house is full: the next light job waits, and the room a light job leaves is its.
        let third = scheduler.submit(Priority::Interactive, Weight::Light);
        assert_eq!((light.held(), batch.held()), (None, None));
        assert_eq!(
            third.held(),
            Some(Held {
                heavy: HEAVY_RUNNING,
                lanes: 0,
                light: 2,
                ahead: 2
            })
        );
        assert_eq!(scheduler.snapshot().waiting, 3);
        drop(batch);
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (HEAVY_RUNNING + 2, 2)
        );
        // A heavy job ends: the first waiting heavy job takes its place, not the second one
        // before it, and the heavy limit holds.
        drop(heavy.remove(0));
        let state = scheduler.lock();
        let phases: Vec<Phase> = state
            .jobs
            .values()
            .filter(|j| j.heavy)
            .map(|j| j.phase)
            .collect();
        drop(state);
        let mut expected = vec![Phase::Running; HEAVY_RUNNING];
        expected.push(Phase::Waiting);
        assert_eq!(phases, expected);
        drop((light, third));
        heavy.clear();
        assert_eq!(scheduler.snapshot().running, 0);

        // A paused heavy job that the limit holds does not let a later heavy job by.
        let scheduler = Scheduler::new(HEAVY_RUNNING + 1);
        let batch = scheduler.submit(Priority::Batch, Weight::Heavy);
        let live: Vec<Ticket> = (0..HEAVY_RUNNING)
            .map(|_| scheduler.submit(Priority::Live, Weight::Heavy))
            .collect();
        assert_eq!(scheduler.snapshot().running, HEAVY_RUNNING);
        let read = scheduler.submit(Priority::Batch, Weight::Light);
        assert_eq!(
            (scheduler.snapshot().running, scheduler.snapshot().waiting),
            (HEAVY_RUNNING + 1, 1)
        );
        drop((batch, live, read));
    }

    /// A job cancelled before it starts never runs and leaves the room to the next one; a
    /// paused job that is cancelled sees it at its safe point once it resumes.
    #[test]
    fn cancellation() {
        let scheduler = Scheduler::new(1);
        let mut running = scheduler.submit(Priority::Batch, Weight::Heavy);
        running.wait().unwrap();
        let queued = scheduler.submit(Priority::Interactive, Weight::Heavy);
        let cancel = queued.canceller();
        let waiter = std::thread::spawn(move || queued.run(|_| unreachable!("cancelled")));
        wait_until(&scheduler, |s| s.waiting == 1);
        cancel.cancel();
        assert_eq!(waiter.join().unwrap().err(), Some(Cancelled));
        assert_eq!(scheduler.snapshot().waiting, 0);
        // The running job is not preempted by the cancelled one.
        assert!(running.checkpoint().is_continue());
        drop(running);

        // A paused job, cancelled while a live job holds the room.
        let batch = scheduler.submit(Priority::Batch, Weight::Heavy);
        let cancel = batch.canceller();
        let (at_point, go) = (mpsc::channel::<()>(), mpsc::channel::<()>());
        let long = std::thread::spawn(move || {
            batch
                .run(|ticket| {
                    at_point.0.send(()).unwrap();
                    go.1.recv().unwrap();
                    ticket.checkpoint()
                })
                .unwrap()
        });
        at_point.1.recv().unwrap();
        let mut live = scheduler.submit(Priority::Live, Weight::Light);
        go.0.send(()).unwrap();
        wait_until(&scheduler, |s| s.paused == 1);
        live.wait().unwrap();
        cancel.cancel();
        // Still paused: the live job holds the only room.
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(scheduler.snapshot().paused, 1);
        drop(live);
        assert!(long.join().unwrap().is_break());
        assert_eq!(
            scheduler.snapshot(),
            Snapshot {
                started: 3,
                ..Snapshot::default()
            }
        );
    }

    #[test]
    fn checkpoint_outside_a_job_does_nothing() {
        checkpoint();
        let scheduler = Scheduler::new(1);
        let ticket = scheduler.submit(Priority::Batch, Weight::Heavy);
        let (paused, pauses, out) = ticket
            .run(|ticket| {
                checkpoint();
                (ticket.paused(), ticket.pauses(), 7)
            })
            .unwrap();
        assert_eq!((paused, pauses, out), (Duration::ZERO, 0, 7));
        checkpoint();
    }

    /// Extra lanes take only the free rooms, never pass a job that waits before them, pause
    /// for a higher priority like any job, and resume before a later job of their priority.
    #[test]
    fn lanes_take_free_rooms_in_order() {
        assert!(lanes(3).is_empty(), "no lanes outside a job");
        let scheduler = Scheduler::new(3);
        let sweep = scheduler.submit(Priority::Batch, Weight::Heavy);
        let (lane_count, paused) = sweep
            .run(|_| {
                let got = lanes(5);
                assert_eq!(got.len(), 2, "the job's room and two free ones");
                assert_eq!(scheduler.snapshot().running, 3);
                assert!(lanes(1).is_empty(), "no room left");
                // A live job waits for a room; the lanes keep theirs until a safe point.
                let live = scheduler.submit(Priority::Live, Weight::Light);
                assert_eq!(scheduler.snapshot().waiting, 1);
                // A later heavy batch job waits behind the sweep.
                let later = scheduler.submit(Priority::Batch, Weight::Heavy);
                let (at_point, go) = (mpsc::channel::<()>(), mpsc::channel::<()>());
                let mut got = got.into_iter();
                let lane = got.next().unwrap();
                drop(got);
                // One lane gave its room back: the live job took it.
                wait_until(&scheduler, |s| s.running == 3 && s.waiting == 1);
                let live = std::thread::spawn(move || {
                    let mut live = live;
                    live.wait().unwrap();
                    at_point.0.send(()).unwrap();
                    go.1.recv().unwrap();
                    drop(live);
                });
                at_point.1.recv().unwrap();
                // While the live job runs, a lane that reaches a safe point goes on: nothing
                // of a higher priority waits.
                let worker = std::thread::spawn(move || {
                    lane.run(|| {
                        checkpoint();
                    })
                });
                worker.join().unwrap();
                go.0.send(()).unwrap();
                live.join().unwrap();
                // The later heavy job takes the room the live job left: heavy jobs run
                // together up to the limit (it ran behind the sweep when only one could).
                wait_until(&scheduler, |s| s.waiting == 0);
                drop(later);
                (lanes(2).len(), scheduler.snapshot().paused)
            })
            .unwrap();
        assert_eq!((lane_count, paused), (2, 0));
        // The sweep, 2 + 2 lanes, the live job and the later heavy job.
        assert_eq!(
            scheduler.snapshot(),
            Snapshot {
                started: 7,
                ..Snapshot::default()
            }
        );

        // A lane pauses at a safe point for a live job that needs its room, and resumes
        // before a later batch job.
        let scheduler = Scheduler::new(2);
        let sweep = scheduler.submit(Priority::Batch, Weight::Heavy);
        let (order, pauses) = sweep
            .run(|job| {
                let lane = lanes(1).pop().expect("a free room");
                let later = scheduler.submit(Priority::Batch, Weight::Light);
                let live = scheduler.submit(Priority::Live, Weight::Light);
                let (tx, rx) = mpsc::channel::<&str>();
                let live_tx = tx.clone();
                let live = std::thread::spawn(move || {
                    live.run(|_| live_tx.send("live").unwrap()).unwrap();
                });
                let later_tx = tx.clone();
                let later = std::thread::spawn(move || {
                    later.run(|_| later_tx.send("later").unwrap()).unwrap();
                });
                wait_until(&scheduler, |s| s.waiting == 2);
                let worker = std::thread::spawn(move || {
                    lane.run(|| {
                        checkpoint();
                        tx.send("lane").unwrap();
                    })
                });
                worker.join().unwrap();
                live.join().unwrap();
                // The lane is gone; the later job waits for the sweep's room only when it
                // does not fit beside it.
                later.join().unwrap();
                (rx.try_iter().collect::<Vec<_>>(), job.pauses())
            })
            .unwrap();
        assert_eq!(order, ["live", "lane", "later"]);
        // The lane's pause counts for its job.
        assert_eq!(pauses, 1);
    }

    /// The rooms follow the CPUs (one is left over), `QRP_ROOMS` replaces them when it is a
    /// whole number of at least 1, and anything else is ignored.
    #[test]
    fn the_rooms_follow_the_cpus_unless_set() {
        assert_eq!(rooms(1, None), 1);
        assert_eq!(rooms(2, None), 1);
        assert_eq!(rooms(4, None), 3);
        assert_eq!(rooms(8, None), 7);
        assert_eq!(rooms(64, None), 63);
        assert_eq!(rooms(8, Some("12")), 12);
        assert_eq!(rooms(8, Some(" 2 ")), 2);
        for bad in ["", "0", "-1", "many", "2.5"] {
            assert_eq!(rooms(8, Some(bad)), 7, "{bad:?}");
        }
        assert!(parallel_limit() >= 1);
    }

    /// The Service's scheduler has the host's rooms, and a job takes all but its own for the
    /// lanes of its evaluation: with `QRP_ROOMS` unset, the logical CPUs − 1 (at least 1).
    /// (the speed rises with the machine only if the rooms do.)
    #[test]
    fn the_hosts_scheduler_has_the_cpus_minus_one_rooms() {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        let scheduler = Scheduler::for_host();
        assert_eq!(scheduler.limit(), parallel_limit());
        if std::env::var(ROOMS_ENV).is_err() {
            assert_eq!(scheduler.limit(), cpus.saturating_sub(1).max(1));
        }
        let job = scheduler.submit(Priority::Interactive, Weight::Heavy);
        let free = job.run(|_| lanes(scheduler.limit() + 4).len()).unwrap();
        assert_eq!(
            free,
            scheduler.limit() - 1,
            "all the rooms but the job's own"
        );
    }
}
