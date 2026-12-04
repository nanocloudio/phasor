//! A fed clock, for tests of `phasor_time`'s `source: frame`.
//!
//! Sends each time in `times` (a comma list of microseconds) as one FMP
//! `clock.time` message on `clock_out`, `every` steps apart, the first at
//! once. After the last it sends nothing and keeps running: the feed has
//! stopped, and a wait on the fed clock past the last time never completes.

#![cfg_attr(not(feature = "host-test"), no_std)]

use abi::SyscallTable;
use fluxor_abi as abi;

use fluxor_rt::*;

#[macro_use]
#[path = "../../common/entry.rs"]
pub mod entry;
#[path = "../../common/wire.rs"]
pub mod wire;

const CLOCK_TIME: u32 = abi::wire::fnv1a32(b"clock.time");
const TIMES_BYTES: usize = 128;

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    nothing_in: i32,
    clock_out: i32,
    times: [u8; TIMES_BYTES],
    times_length: usize,
    /// Where the next time starts in `times`.
    cursor: usize,
    /// Steps between two times.
    every: u32,
    /// Steps until the next one.
    wait: u32,
}

fluxor_rt::define_params! {
    State;

    1, times, str, 0
        => |s, d, len| {
            let taken = if len > TIMES_BYTES { TIMES_BYTES } else { len };
            s.times_length = taken;
            if taken > 0 {
                // SAFETY: the params reader hands a pointer valid for `len`
                // bytes, and `taken` is no larger than it or the field.
                unsafe { core::ptr::copy_nonoverlapping(d, s.times.as_mut_ptr(), taken) };
            }
        };
    2, every, u32, 100
        => |s, d, len| { s.every = p_u32(d, len, 0, 100); };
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

/// The next time in the list, and where the one after it starts.
fn next_time(times: &[u8], from: usize) -> Option<(u64, usize)> {
    let rest = times.get(from..)?;
    let start = rest.iter().position(|b| b.is_ascii_digit())?;
    let mut value = 0u64;
    let mut at = start;
    while let Some(&b) = rest.get(at) {
        if !b.is_ascii_digit() {
            break;
        }
        value = value.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        at += 1;
    }
    Some((value, from + at))
}

entry! {
    State;
    primary { nothing_in, clock_out }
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
    // SAFETY: `state` is the block `module_new` laid out, and the loader
    // hands it to one step at a time.
    let state = unsafe { &mut *state.cast::<State>() };
    if state.syscalls.is_null() || state.clock_out < 0 {
        return StepReturn::error(-2);
    }
    // SAFETY: stored by `module_new`, live for the module's lifetime.
    let syscalls = unsafe { &*state.syscalls };
    announce_ready!(state);
    if state.wait > 0 {
        state.wait -= 1;
        return StepReturn::Continue;
    }
    let length = state.times_length.min(TIMES_BYTES);
    if let Some((time, after)) = next_time(&state.times[..length], state.cursor) {
        let payload = time.to_le_bytes();
        // SAFETY: `payload` is valid for its 8 bytes.
        let written = unsafe {
            msg_write(
                syscalls,
                state.clock_out,
                CLOCK_TIME,
                payload.as_ptr(),
                payload.len() as u16,
            )
        };
        // A full channel takes the same time again next step.
        if written >= 0 {
            state.cursor = after;
            state.wait = state.every;
        }
    }
    StepReturn::Continue
}

fluxor_rt::wasm_entry!();
