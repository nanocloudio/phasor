//! The clock, as a capability rather than an ambient power.
//!
//! An isolate has no clock. A deployment that wants a program to read the time
//! wires this adapter behind the router, and the program reaches it only
//! through the binding it was granted. What it answers is a sample taken at the
//! moment the call is served, in the unit its parameter names.
//!
//! Nothing here converts the sample into an ECMAScript value: what crosses the
//! boundary is a number, and what the language makes of it is the engine's.
//!
//! A deployment may also feed the time in rather than let the adapter read a
//! platform clock (`source: frame`): FMP `clock.time` messages on `time_in`,
//! each a u64 count of microseconds, as a document engine's ticker or an
//! offline renderer sends them. Then `now` answers the last time received, in
//! milliseconds (0 before the first), and a `sleep` completes when a received
//! time reaches its deadline and never from wall time. Every answer is a pure
//! function of the times received and the order of the calls, so a run fed
//! the same times answers the same way, and a recording of them replays it.
//!
//! The adapter also serves waiting. A `sleep` call is held rather than
//! answered, and answers when the delay it named has passed, which is what a
//! timer is: a program asks to be told later, and the deployment decides
//! whether it may. Nothing here runs program code, and a held call is one of
//! the isolate's own outstanding calls, so a program cannot wait for more
//! than the deployment admits.

#![cfg_attr(not(feature = "host-test"), no_std)]

use abi::SyscallTable;
use fluxor_abi as abi;

use fluxor_rt::*;

#[macro_use]
#[path = "../../common/entry.rs"]
pub mod entry;

#[path = "../../common/binding.rs"]
pub mod binding;
#[path = "../../common/digest.rs"]
pub mod digest;
#[path = "../../common/numeric.rs"]
pub mod numeric;
#[path = "../../common/softfloat.rs"]
pub mod softfloat;
#[path = "../../common/value.rs"]
pub mod value;
#[path = "../../common/wire.rs"]
pub mod wire;

use binding::{
    Answer, CallRecord, Cause, CompletionRecord, Disposition, CALL_FRAME, COMPLETION_FRAME,
};

/// Which observation a call is answered with.
const SOURCE_MONOTONIC_MS: u8 = 0;
const SOURCE_MONOTONIC_US: u8 = 1;
const SOURCE_UNIX_MS: u8 = 2;
/// The last time `time_in` carried, in milliseconds.
const SOURCE_FRAME: u8 = 3;

/// The FMP message a fed time arrives as: its payload a u64 LE count of
/// microseconds.
const CLOCK_TIME: u32 = abi::wire::fnv1a32(b"clock.time");

const STAGE: usize = 8;
/// Calls held waiting for their delay to pass.
const SLEEPERS: usize = 16;
/// The method a wait names. Every other call is answered with a sample
/// (`now`, method 0).
const METHOD_SLEEP: u32 = 1;
/// The longest delay this adapter will hold a call for, in milliseconds. A
/// program that asks for longer is answered at the ceiling rather than
/// refused: waiting is not an error, and an unbounded wait is not a wait.
const WAIT_CEILING: u64 = 60_000;

/// One call held until its delay has passed.
#[derive(Clone, Copy)]
struct Sleeper {
    request: u64,
    trace: u64,
    /// The reading of the clock waits are measured on, in microseconds,
    /// this call is answered at.
    due: u64,
    live: bool,
}

impl Sleeper {
    const EMPTY: Self = Self {
        request: 0,
        trace: 0,
        due: 0,
        live: false,
    };
}

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    request_in: i32,
    reply_out: i32,
    request: [u8; CALL_FRAME],
    filled: usize,
    /// The delay a `sleep` names, as the digits behind its frame.
    payload: [u8; 32],
    payload_filled: usize,
    frame_ready: bool,
    payload_length: usize,
    replies: [u8; COMPLETION_FRAME * STAGE],
    staged: usize,
    written: usize,
    answered: u64,
    source: u8,
    /// Calls this adapter will answer before it refuses. Zero admits every
    /// call; a deployment that wants a program to read the time a bounded
    /// number of times says so here.
    quota: u32,
    /// Calls waiting for their delay to pass.
    sleepers: [Sleeper; SLEEPERS],
    /// The fed time (`source: frame`): FMP `clock.time` on this input.
    time_in: i32,
    /// The last time received, in microseconds; 0 until the first arrives.
    fed_us: u64,
    hung_up: bool,
    phase: u8,
}

fluxor_rt::define_params! {
    State;

    1, source, u8, 0, enum { monotonic_ms=0, monotonic_us=1, unix_ms=2, frame=3 }
        => |s, d, len| { s.source = p_u8(d, len, 0, SOURCE_MONOTONIC_MS); };
    2, quota, u32, 0
        => |s, d, len| { s.quota = p_u32(d, len, 0, 0); };
}

/// Take the graph's parameters, or the defaults where it gave none.
///
/// # Safety
/// `params` must be valid for reads of `params_len` bytes, or null.
unsafe fn apply_params(state: &mut State, params: *const u8, params_len: usize) {
    if wire::params_are_tlv(params, params_len, TLV_MAGIC, TLV_VERSION) {
        parse_tlv(state, params, params_len);
    } else {
        set_defaults(state);
    }
}

/// The clock waits are measured on, in microseconds: the fed time under
/// `source: frame`, the monotonic clock otherwise. Microseconds rather than
/// milliseconds, so a wait is never answered up to a millisecond early: a
/// deadline in whole milliseconds counts from the start of the millisecond
/// the call arrived in.
fn wait_clock(state: &State, syscalls: &SyscallTable) -> u64 {
    if state.source == SOURCE_FRAME {
        return state.fed_us;
    }
    // SAFETY: one call through the loader's table, live for the module's
    // lifetime, with no arguments.
    unsafe { dev_micros(syscalls) }
}

/// Take every time `time_in` has carried since the last step; the last one
/// is the time now. A message of another type, or one too short to hold a
/// time, is not a time and is passed over.
fn take_times(state: &mut State, syscalls: &SyscallTable) {
    if state.source != SOURCE_FRAME || state.time_in < 0 {
        return;
    }
    let mut payload = [0u8; 8];
    loop {
        // SAFETY: `payload` is valid for its 8 bytes, and the read takes at
        // most that many; longer payloads are drained by `msg_read`.
        let (kind, length) =
            unsafe { msg_read(syscalls, state.time_in, payload.as_mut_ptr(), payload.len()) };
        if kind == 0 && length == 0 {
            return;
        }
        if kind == CLOCK_TIME && usize::from(length) >= payload.len() {
            state.fed_us = u64::from_le_bytes(payload);
        }
    }
}

/// Hold a call until its delay has passed, answering whether it was held.
///
/// The delay arrives as the payload's digits, which is how a number crosses
/// as text. A delay of nothing is a call answered at once, which is what
/// `setTimeout(fn, 0)` means.
fn hold(state: &mut State, record: &CallRecord, delay: u64, syscalls: &SyscallTable) -> bool {
    let Some(slot) = state.sleepers.iter().position(|held| !held.live) else {
        return false;
    };
    let now = wait_clock(state, syscalls);
    state.sleepers[slot] = Sleeper {
        request: record.request,
        trace: record.trace,
        due: now.saturating_add(delay.min(WAIT_CEILING).saturating_mul(1000)),
        live: true,
    };
    true
}

/// The delay a call names, read out of its argument frame.
///
/// A call's arguments cross length-prefixed — `count: u16 LE`, then each
/// field as `length: u32 LE` and its bytes — and a delay is the first field,
/// as the digits the number reads as. Reading the payload as bare digits
/// instead finds the frame's own count byte where a digit should be, takes
/// the delay for zero, and answers every wait at once: `sleep` returns
/// immediately and a program's timers all fire in the same instant.
fn delay_of(payload: &[u8]) -> u64 {
    let mut fields: [&[u8]; 1] = [&[]];
    if wire::fields(payload, &mut fields) == 0 {
        return 0;
    }
    digits(fields[0])
}

/// The number a run of ASCII digits reads as.
fn digits(bytes: &[u8]) -> u64 {
    let mut value = 0u64;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            break;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(u64::from(byte - b'0'));
    }
    value
}

/// The answer to one call: a sample, or a refusal when the quota is spent.
fn answer(state: &State, record: &CallRecord, syscalls: &SyscallTable) -> CompletionRecord {
    if state.quota != 0 && state.answered >= u64::from(state.quota) {
        return CompletionRecord {
            request: record.request,
            disposition: Disposition::Rejected,
            cause: Cause::Denied,
            trace: record.trace,
            answer: Answer::None,
        };
    }
    // SAFETY: each sample is one call through the loader's syscall table, live
    // for the module's lifetime.
    let sample = unsafe {
        match state.source {
            SOURCE_MONOTONIC_US => dev_micros(syscalls),
            SOURCE_UNIX_MS => dev_unix_millis(syscalls),
            SOURCE_FRAME => state.fed_us / 1000,
            _ => dev_millis(syscalls),
        }
    };
    CompletionRecord {
        request: record.request,
        disposition: Disposition::Fulfilled,
        cause: Cause::None,
        trace: record.trace,
        answer: Answer::Number(softfloat::from_u64(sample)),
    }
}

/// Arm what steps this adapter when no input does: the next pass when a
/// request waits on room this step freed or a held call is due, else a
/// window at the earliest held call's deadline. Under `source: frame` a held
/// call falls due only when a time arrives, and the arrival is what wakes
/// the adapter, so no window is armed for it. A reply the port refused waits
/// for the port to drain, which wakes the adapter by itself.
fn arm_wake(state: &State, syscalls: &SyscallTable) {
    let room = state.staged + COMPLETION_FRAME <= state.replies.len();
    if !room {
        return;
    }
    let now = wait_clock(state, syscalls);
    let mut earliest: Option<u64> = None;
    for sleeper in &state.sleepers {
        if sleeper.live {
            earliest = Some(earliest.map_or(sleeper.due, |due| due.min(sleeper.due)));
        }
    }
    let due_now = earliest.is_some_and(|due| now >= due);
    // SAFETY: each call goes through the loader's table, live for the
    // module's lifetime.
    unsafe {
        if due_now || wire::has_input(syscalls, state.request_in) {
            dev_wake_self(syscalls);
            return;
        }
        if state.source == SOURCE_FRAME {
            return;
        }
        if let Some(due) = earliest {
            let us = due
                .saturating_sub(now)
                .min(WAIT_CEILING.saturating_mul(1000));
            dev_wake_in(syscalls, u32::try_from(us).unwrap_or(u32::MAX));
        }
    }
}

entry! {
    State;
    primary { request_in, reply_out }
    inputs { time_in = 1 }
    outputs {}
    params apply_params
}

#[cfg_attr(not(feature = "host-test"), unsafe(no_mangle))]
#[link_section = ".text.module_step"]
pub extern "C" fn module_step(state: *mut u8) -> StepReturn {
    if state.is_null() {
        return StepReturn::error(-1);
    }
    // SAFETY: `state` is the block `module_new` laid out, non-null as
    // checked above, and the loader hands it to one step at a time.
    let state = unsafe { &mut *state.cast::<State>() };
    if state.syscalls.is_null() || state.request_in < 0 || state.reply_out < 0 {
        return StepReturn::error(-2);
    }
    // SAFETY: the table pointer was stored by `module_new` and checked
    // non-null above; the loader keeps it live for the module's lifetime.
    let syscalls = unsafe { &*state.syscalls };
    announce_ready!(state, syscalls);
    if state.phase == 1 {
        return StepReturn::Done;
    }
    // The fed time first, so a call served in this step reads the latest.
    take_times(state, syscalls);
    // One request is taken only when there is room for its answer.
    if state.staged + COMPLETION_FRAME <= state.replies.len() {
        if !state.frame_ready
            && wire::take_frame(
                syscalls,
                state.request_in,
                &mut state.request,
                &mut state.filled,
            )
        {
            state.filled = 0;
            state.frame_ready = true;
            state.payload_filled = 0;
            state.payload_length = CallRecord::decode(&state.request)
                .map_or(0, |record| record.payload_length as usize)
                .min(state.payload.len());
        }
        if state.frame_ready
            && wire::take_payload(
                syscalls,
                state.request_in,
                &mut state.payload,
                &mut state.payload_filled,
                state.payload_length,
            )
        {
            state.frame_ready = false;
            if let Some(record) = CallRecord::decode(&state.request) {
                // A wait is held rather than answered; everything else is
                // answered from a sample taken now.
                let delay = delay_of(state.payload.get(..state.payload_length).unwrap_or(&[]));
                let held = record.binding == METHOD_SLEEP
                    && delay > 0
                    && hold(state, &record, delay, syscalls);
                if !held {
                    let reply = answer(state, &record, syscalls);
                    let at = state.staged;
                    let frame = reply.encode();
                    if let Some(slot) = state.replies.get_mut(at..at + COMPLETION_FRAME) {
                        slot.copy_from_slice(&frame);
                        state.staged = at + COMPLETION_FRAME;
                    }
                    state.answered = state.answered.saturating_add(1);
                }
            }
            state.payload_filled = 0;
            state.payload_length = 0;
        }
    }

    // A held call is answered when the delay it named has passed, on the
    // clock waits are measured on. Nothing here runs program code: the answer
    // settles a promise, and whatever waits on it runs as a job in the
    // isolate.
    let now = wait_clock(state, syscalls);
    let mut slot = 0usize;
    while slot < SLEEPERS {
        let sleeper = state.sleepers[slot];
        if sleeper.live
            && now >= sleeper.due
            && state.staged + COMPLETION_FRAME <= state.replies.len()
        {
            let frame = CompletionRecord {
                request: sleeper.request,
                disposition: Disposition::Fulfilled,
                cause: Cause::None,
                trace: sleeper.trace,
                answer: Answer::Number(softfloat::from_u64(now / 1000)),
            }
            .encode();
            let at = state.staged;
            if let Some(place) = state.replies.get_mut(at..at + COMPLETION_FRAME) {
                place.copy_from_slice(&frame);
                state.staged = at + COMPLETION_FRAME;
                state.sleepers[slot] = Sleeper::EMPTY;
                state.answered = state.answered.saturating_add(1);
            }
        }
        slot += 1;
    }

    if let Err(refused) = wire::push_staged(
        syscalls,
        state.reply_out,
        &state.replies,
        &mut state.staged,
        &mut state.written,
    ) {
        return refused.into();
    }

    if !state.hung_up
        && wire::hung_up(syscalls, state.request_in)
        && !state.sleepers.iter().any(|held| held.live)
    {
        state.hung_up = true;
    }
    if state.hung_up && state.staged == 0 && state.filled == 0 {
        state.phase = 1;
        return StepReturn::Done;
    }
    arm_wake(state, syscalls);
    StepReturn::Continue
}

fluxor_rt::wasm_entry!();
