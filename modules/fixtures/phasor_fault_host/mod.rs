//! A provider that answers a router's calls the way a graph asks it to.
//!
//! It exists so a deployment can be tested against the answers a real provider
//! may give: a value, a refusal, a failure it is worth retrying, or nothing at
//! all. It reads nothing about the caller beyond the frame it was handed.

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

/// Answers this adapter can give.
const MODE_ANSWER: u8 = 0;
const MODE_DENY: u8 = 1;
const MODE_UNAVAILABLE: u8 = 2;
const MODE_SILENT: u8 = 3;

const STAGE: usize = 8;

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    request_in: i32,
    reply_out: i32,
    request: [u8; CALL_FRAME],
    filled: usize,
    /// Bytes of the last call's payload still on the port. They follow its
    /// frame and are passed over: this adapter answers by mode, not by what
    /// a call carried, but a frame read from the middle of a payload is not
    /// a frame.
    payload_left: usize,
    replies: [u8; COMPLETION_FRAME * STAGE],
    staged: usize,
    written: usize,
    answered: u64,
    mode: u8,
    value: u32,
    /// Requests to answer normally before the mode takes effect, so a graph can
    /// ask for a good answer and then a bad one.
    grace: u32,
    hung_up: bool,
    phase: u8,
}

fluxor_rt::define_params! {
    State;

    1, mode, u8, 0, enum { answer=0, deny=1, unavailable=2, silent=3 }
        => |s, d, len| { s.mode = p_u8(d, len, 0, 0); };
    2, value, u32, 41
        => |s, d, len| { s.value = p_u32(d, len, 0, 41); };
    3, grace, u32, 0
        => |s, d, len| { s.grace = p_u32(d, len, 0, 0); };
}

/// The answer this adapter gives to one call.
fn answer(state: &State, record: &CallRecord) -> Option<CompletionRecord> {
    let mode = if state.answered < u64::from(state.grace) {
        MODE_ANSWER
    } else {
        state.mode
    };
    let (disposition, cause, answer) = match mode {
        MODE_DENY => (Disposition::Rejected, Cause::Denied, Answer::None),
        MODE_UNAVAILABLE => (Disposition::Rejected, Cause::Unavailable, Answer::None),
        MODE_SILENT => return None,
        _ => (
            Disposition::Fulfilled,
            Cause::None,
            Answer::Number(f64::from(state.value)),
        ),
    };
    Some(CompletionRecord {
        request: record.request,
        disposition,
        cause,
        trace: record.trace,
        answer,
    })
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

entry! {
    State;
    primary { request_in, reply_out }
    inputs {}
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

    // The payload behind the last frame goes before the next frame is read.
    if state.payload_left > 0 {
        let mut scratch = [0u8; 64];
        let want = state.payload_left.min(scratch.len());
        // SAFETY: one read into `scratch`, valid for `want` bytes.
        let got = unsafe { (syscalls.channel_read)(state.request_in, scratch.as_mut_ptr(), want) };
        if got > 0 {
            state.payload_left -= (got as usize).min(state.payload_left);
        }
    }
    // One request is taken only when there is room for its answer.
    if state.payload_left == 0
        && state.staged + COMPLETION_FRAME <= state.replies.len()
        && wire::take_frame(
            syscalls,
            state.request_in,
            &mut state.request,
            &mut state.filled,
        )
    {
        state.filled = 0;
        if let Some(record) = CallRecord::decode(&state.request) {
            state.payload_left = record.payload_length as usize;
            if let Some(reply) = answer(state, &record) {
                let at = state.staged;
                let frame = reply.encode();
                if let Some(slot) = state.replies.get_mut(at..at + COMPLETION_FRAME) {
                    slot.copy_from_slice(&frame);
                    state.staged = at + COMPLETION_FRAME;
                }
            }
            state.answered = state.answered.saturating_add(1);
        }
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

    if !state.hung_up && wire::hung_up(syscalls, state.request_in) {
        state.hung_up = true;
    }
    if state.hung_up && state.staged == 0 && state.filled == 0 && state.payload_left == 0 {
        state.phase = 1;
        return StepReturn::Done;
    }
    // A request left unread for want of room this step freed has nothing
    // else to wake the adapter; a reply the port refused waits for it to
    // drain, which does.
    if state.staged + COMPLETION_FRAME <= state.replies.len()
        && wire::has_input(syscalls, state.request_in)
    {
        // SAFETY: the table is the one the loader handed this module.
        unsafe { dev_wake_self(syscalls) };
    }
    StepReturn::Continue
}

fluxor_rt::wasm_entry!();
