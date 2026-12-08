//! The submit path's zones in the profiler (builds that are its client,
//! `larp_tracy::ON`; nothing otherwise): the title's queue calls and
//! present, the frame event wait, the layer's places around a submission
//! ([`enter`]), the stages of a submission one after another inside it
//! ([`submission`], [`to`]), and the waits and host calls inside those
//! ([`within`], [`host`]).
//!
//! A place entered is a zone until its guard goes; a stage is a zone from
//! its [`to`] until the next one or the end of the place it is in. A place
//! entered inside a stage is a zone inside the stage's, its own stages end
//! with it, and the stage goes on after it: zones end in the order they
//! began.
//! A reader of the trace finds the frames by "the title's present".

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use larp_tracy::Zone;

/// A place or stage that has a zone.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    // `Host::submit`, stage by stage.
    /// Waiting for the submission lock.
    Lock,
    /// `plan_card_order`.
    Plan,
    /// `late_blocked` and the settle or wait it asks for.
    Blocked,
    /// The sweep, with the settle made for it.
    Sweep,
    /// `make_waiting`, `shadow::preparing`.
    Begin,
    /// The one write-watch asking, its rechecks and the settles they ask for.
    AskOnce,
    /// `run_deferred` of each list (with its planned fills' wait).
    Steps,
    /// `prelude` of each list.
    Preludes,
    /// `Batch::flush`.
    Flush,
    /// `ask_once_end`, `take_snapshots`, the settle for card results.
    Snapshots,
    PiecesSend,
    TextureSend,
    /// `small_send` (taken buffers' and buffer objects' bytes).
    SmallSend,
    /// `heapfeed::send` (the fed heap's copies).
    HeapSend,
    /// `sparse::send` (tile mappings of reserved buffers).
    SparseSend,
    CardBefore,
    /// The host's `ExecuteCommandLists` of the lists, its `Signal`, the
    /// card clock's signal.
    Execute,
    /// After the send: the ranges the flight declares, until the return.
    After,
    /// A submission that is waited for: from its execute to the return.
    Sync,
    // Outside `Host::submit`.
    /// The title's `ExecuteCommandLists`, outside what is below.
    Queue,
    /// `execute_late` around its submission: joining the line of flights.
    Join,
    /// `execute_late` after the join: the settle or wait it asks for
    /// (fewer than 256 lists in the air; bottom-of-pipe writes).
    Most,
    /// `land`: landed flights' lists reset and kept.
    Land,
    /// `queue::release_held`, outside the submissions it makes.
    Release,
    /// The title's present, outside the above.
    Present,
    /// The title's queue `Signal`.
    Signal,
    /// The title's queue `Wait`.
    Wait,
    /// The frame event wait (`frame::wait`, sleeping to the tick).
    FrameWait,
}

/// A wait or host call inside a place ([`within`]).
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Waiting for flights to land, or for the card.
    Landings,
    /// Waiting for the submission lock outside a submission.
    Lock,
    /// A host call of the layer's own: list resets and closes,
    /// `ExecuteCommandLists`, `UpdateTileMappings`, signals.
    Host,
}

thread_local! {
    /// The zone of the stage this thread is in.
    static STAGE: RefCell<Option<Zone>> = const { RefCell::new(None) };
    /// In any build: the stage of `Host::submit` this thread is in and
    /// when it began ([`STAGE_US`]); none outside a submission.
    static CLOCK: Cell<Option<(Place, std::time::Instant)>> = const { Cell::new(None) };
}

/// The places' count ([`Place`] as an index).
const PLACES: usize = Place::FrameWait as usize + 1;

/// Wall time of each stage of `Host::submit`, summed over the threads that
/// submit, in microseconds, since the last [`take`]; then submissions and
/// the title lists they ran. Kept in every build (a clock read at each of
/// the some twenty stage changes of a submission): the frame line's
/// "preparing" is their sum from the asking to the card's sends, and this
/// says which of them grows where the world is dense.
static STAGE_US: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What the sends ahead of a submission's lists did since the last
/// [`sends`], by [`Sends`] (counts and bytes; the frame's 5 s line).
static SENDS: [AtomicU64; Sends::N] = [const { AtomicU64::new(0) }; Sends::N];

/// A count of [`SENDS`].
#[derive(Clone, Copy)]
pub(crate) enum Sends {
    /// `small_send` calls that had something to send.
    SmallCalls,
    /// Its copies on the copy queue (taken buffers, buffer objects), bytes.
    SmallUp,
    SmallUpBytes,
    /// Its copies of readback objects on a graphics-queue list, bytes.
    SmallBack,
    SmallBackBytes,
    /// Lists it sent (copy queue and graphics queue).
    SmallLists,
    /// `heapfeed::send` calls that had copies queued.
    HeapCalls,
    /// Their copies (ranges the title announced), bytes, copy-queue lists.
    HeapCopies,
    /// The copy commands they were recorded as (merged, `LARP_HEAP_MERGE`).
    HeapCommands,
    HeapBytes,
    HeapLists,
    /// Sends that went as a compute scatter, its rows and dispatches.
    HeapScatters,
    HeapRows,
    HeapDispatches,
    /// `sparse::send` calls that sent something.
    SparseCalls,
    /// `UpdateTileMappings` calls, chunks mapped, chunks mapped to NULL.
    TileUpdates,
    Mapped,
    Unmapped,
}

impl Sends {
    const N: usize = Sends::Unmapped as usize + 1;
}

/// Adds `n` to the count `what`.
pub(crate) fn sent(what: Sends, n: u64) {
    SENDS[what as usize].fetch_add(n, Ordering::Relaxed);
}

/// The counts of [`SENDS`] since the last call, per frame over `frames`,
/// as a line's text.
pub(crate) fn sends(frames: f64) -> String {
    let frames = frames.max(1.0);
    let v: [f64; Sends::N] = std::array::from_fn(|i| SENDS[i].swap(0, Ordering::Relaxed) as f64 / frames);
    let mb = |x: f64| x / 1e6;
    use Sends as S;
    format!(
        "per frame: small_send {:.1} calls, {:.0} copies up ({:.2} MB), {:.0} readback copies ({:.2} MB), {:.1} lists; \
         heapfeed {:.1} calls, {:.0} copies ({:.2} MB, {:.0} B a copy) as {:.0} copy commands, {:.1} lists, {:.1} sends as a scatter ({:.0} rows, {:.1} dispatches); \
         sparse {:.2} calls, {:.2} UpdateTileMappings, {:.1} chunks mapped, {:.1} unmapped",
        v[S::SmallCalls as usize],
        v[S::SmallUp as usize],
        mb(v[S::SmallUpBytes as usize]),
        v[S::SmallBack as usize],
        mb(v[S::SmallBackBytes as usize]),
        v[S::SmallLists as usize],
        v[S::HeapCalls as usize],
        v[S::HeapCopies as usize],
        mb(v[S::HeapBytes as usize]),
        v[S::HeapBytes as usize] / v[S::HeapCopies as usize].max(1e-9),
        v[S::HeapCommands as usize],
        v[S::HeapLists as usize],
        v[S::HeapScatters as usize],
        v[S::HeapRows as usize],
        v[S::HeapDispatches as usize],
        v[S::SparseCalls as usize],
        v[S::TileUpdates as usize],
        v[S::Mapped as usize],
        v[S::Unmapped as usize],
    )
}

/// Parts of some stages, timed on their own ([`sub_since`]): microseconds
/// since the last [`subs`].
#[derive(Clone, Copy)]
pub(crate) enum Sub {
    /// `heapfeed::send`: waiting for the feed's lock; under it; the copies'
    /// list built; the copy path (copy queue); the queued copies dropped.
    HeapLock,
    HeapHeld,
    HeapBuild,
    HeapCopyPath,
    HeapDrop,
    /// `Host::heap_scatter`: the runs found; the rows built; a list had
    /// and the rows written into the table; the waits put on the graphics
    /// queue before it; the list recorded and sent.
    HeapRuns,
    HeapRows,
    HeapList,
    HeapWaits,
    HeapRecord,
    /// `Host::texture_send`: the mip handles; the events' drain (uploads);
    /// the due slots made; the lingering slots.
    TexMips,
    TexDrain,
    TexDue,
    TexLinger,
    /// `Host::mips_send`: the store's trim and the ops taken (locks); the
    /// list recorded and sent; the shown handles' slots made again.
    MipsTrim,
    MipsRecord,
    MipsRemake,
    /// `Host::mips_send`'s record split: waiting behind compute flights and
    /// getting a list; the ops recorded; the list closed and executed; the
    /// handles marked and everything dropped.
    MipsWait,
    MipsOps,
    MipsSubmit,
    MipsAfter,
}

const SUBS: usize = Sub::MipsAfter as usize + 1;
static SUB_US: [AtomicU64; SUBS] = [const { AtomicU64::new(0) }; SUBS];

/// Adds the time since `since` to `what`; returns now.
pub(crate) fn sub_since(what: Sub, since: std::time::Instant) -> std::time::Instant {
    let now = std::time::Instant::now();
    SUB_US[what as usize].fetch_add(now.duration_since(since).as_micros() as u64, Ordering::Relaxed);
    now
}

/// The parts' times since the last call, ms per frame over `frames`, as a
/// line's text.
pub(crate) fn subs(frames: f64) -> String {
    const NAMES: [&str; SUBS] = [
        "lock", "held", "build", "copy_path", "drop", "scatter_runs", "scatter_rows", "scatter_list", "scatter_waits",
        "scatter_record", "mips", "drain", "due", "linger", "mips_trim", "mips_record", "mips_remake", "mips_wait", "mips_ops", "mips_submit",
        "mips_after",
    ];
    let frames = frames.max(1.0);
    let v: [f64; SUBS] = std::array::from_fn(|i| SUB_US[i].swap(0, Ordering::Relaxed) as f64 / 1e3 / frames);
    let part = |range: std::ops::Range<usize>| {
        range.map(|i| format!("{} {:.2}", NAMES[i], v[i])).collect::<Vec<_>>().join(" ")
    };
    format!("heapfeed_send: {}; texture_send: {}", part(0..10), part(10..SUBS))
}

/// The submitting thread's clock moves to `next` (none: the submission's
/// end), the stage it was in counted.
fn clock_to(next: Option<Place>) {
    let now = std::time::Instant::now();
    if let Some((place, since)) = CLOCK.with(|c| c.replace(next.map(|n| (n, now)))) {
        STAGE_US[place as usize].fetch_add(now.duration_since(since).as_micros() as u64, Ordering::Relaxed);
    }
}

/// A submission of `lists` title lists (counted for [`take`]).
pub(crate) fn counted(lists: usize) {
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    COUNTS[1].fetch_add(lists as u64, Ordering::Relaxed);
}

/// The stages' times since the last call, per frame over `frames`, as a
/// line's text (the heaviest first, those under 0.05 ms left out).
pub(crate) fn take(frames: f64) -> String {
    const NAMES: [(Place, &str); 19] = [
        (Place::Lock, "lock"),
        (Place::Plan, "plan"),
        (Place::Blocked, "blocked"),
        (Place::Sweep, "sweep"),
        (Place::Begin, "begin"),
        (Place::AskOnce, "ask_once"),
        (Place::Steps, "steps"),
        (Place::Preludes, "preludes"),
        (Place::Flush, "flush"),
        (Place::Snapshots, "snapshots"),
        (Place::PiecesSend, "pieces_send"),
        (Place::TextureSend, "texture_send"),
        (Place::SmallSend, "small_send"),
        (Place::HeapSend, "heapfeed_send"),
        (Place::SparseSend, "sparse_send"),
        (Place::CardBefore, "card_before"),
        (Place::Execute, "execute"),
        (Place::After, "after"),
        (Place::Sync, "sync"),
    ];
    let frames = frames.max(1.0);
    let mut stages: Vec<(f64, &str)> = NAMES
        .iter()
        .map(|&(p, name)| (STAGE_US[p as usize].swap(0, Ordering::Relaxed) as f64 / 1e3 / frames, name))
        .collect();
    stages.sort_by(|a, b| b.0.total_cmp(&a.0));
    let [subs, lists] = [0, 1].map(|i| COUNTS[i].swap(0, Ordering::Relaxed) as f64 / frames);
    let mut text = format!("{subs:.0} submissions, {lists:.0} title lists a frame; ms a frame by stage:");
    for (ms, name) in stages.iter().filter(|s| s.0 >= 0.05) {
        text.push_str(&format!(" {name} {ms:.1}"));
    }
    text
}

fn of(place: Place) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match place {
        Place::Lock => at!("submit: the submission lock"),
        Place::Plan => at!("submit: plan_card_order"),
        Place::Blocked => at!("submit: late_blocked"),
        Place::Sweep => at!("submit: sweep"),
        Place::Begin => at!("submit: make_waiting"),
        Place::AskOnce => at!("submit: the write-watch asking"),
        Place::Steps => at!("submit: steps (copies, refreshes, fills)"),
        Place::Preludes => at!("submit: preludes"),
        Place::Flush => at!("submit: flushes"),
        Place::Snapshots => at!("submit: snapshots"),
        Place::PiecesSend => at!("submit: pieces_send"),
        Place::TextureSend => at!("submit: texture_send"),
        Place::SmallSend => at!("submit: small_send"),
        Place::HeapSend => at!("submit: heapfeed send"),
        Place::SparseSend => at!("submit: sparse send"),
        Place::CardBefore => at!("submit: card_before"),
        Place::Execute => at!("submit: execute and signal"),
        Place::After => at!("submit: after the send"),
        Place::Sync => at!("submit: waited-for submission"),
        Place::Queue => at!("the title's ExecuteCommandLists"),
        Place::Join => at!("execute_late: join the line"),
        Place::Most => at!("execute_late: the wait under 256 lists"),
        Place::Land => at!("land: lists reset"),
        Place::Release => at!("release_held"),
        Place::Present => at!("the title's present"),
        Place::Signal => at!("the title's queue Signal"),
        Place::Wait => at!("the title's queue Wait"),
        Place::FrameWait => at!("frame event wait"),
    })
}

/// A place's zone and the stage it interrupts, until the guard goes.
#[must_use]
pub(crate) struct Opened {
    zone: Option<Zone>,
    outer: Option<Zone>,
    /// A submission's ([`submission`]): its end stops [`CLOCK`].
    clock: bool,
}

/// In `place` until the guard goes.
pub(crate) fn enter(place: Place) -> Opened {
    if !larp_tracy::ON {
        return Opened { zone: None, outer: None, clock: false };
    }
    let zone = of(place);
    let outer = STAGE.with(|s| s.take());
    Opened { zone: Some(zone), outer, clock: false }
}

/// `Host::submit` until the guard goes: its first stage is the lock.
pub(crate) fn submission() -> Opened {
    clock_to(Some(Place::Lock));
    if !larp_tracy::ON {
        return Opened { zone: None, outer: None, clock: true };
    }
    let zone = larp_tracy::zone!("submission");
    let outer = STAGE.with(|s| s.replace(Some(of(Place::Lock))));
    Opened { zone: Some(zone), outer, clock: true }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if self.clock {
            clock_to(None);
        }
        if !larp_tracy::ON {
            return;
        }
        // Its last stage, then itself, then the stage it interrupted
        // goes on: zones end in the order they began.
        drop(STAGE.with(|s| s.take()));
        drop(self.zone.take());
        let outer = self.outer.take();
        STAGE.with(|s| *s.borrow_mut() = outer);
    }
}

/// The next stage of a submission (or the next part of a place).
pub(crate) fn to(place: Place) {
    // Inside a submission only (`execute_late` moves to `Most` outside one).
    if CLOCK.with(|c| c.get().is_some()) {
        clock_to(Some(place));
    }
    if !larp_tracy::ON {
        return;
    }
    drop(STAGE.with(|s| s.take()));
    let next = of(place);
    STAGE.with(|s| *s.borrow_mut() = Some(next));
}

/// A wait or host call, a zone until it goes.
pub(crate) fn within(kind: Kind) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match kind {
        Kind::Landings => at!("wait: landings or the card"),
        Kind::Lock => at!("wait: the submission lock"),
        Kind::Host => at!("host call"),
    })
}

/// `f`, a host call of the layer's own ([`Kind::Host`]).
pub(crate) fn host<R>(f: impl FnOnce() -> R) -> R {
    let _host = within(Kind::Host);
    f()
}
