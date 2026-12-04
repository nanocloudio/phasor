//! An adapter's snapshot values, for tests of the isolate's `snapshot_in`.
//!
//! Sends one `binding::SnapshotFrame` for the member `name`
//! (`<interface>#<member>`) per value in `values` (a comma list of whole
//! numbers), `every` steps apart, the first at once. Each carries the value
//! as the member's number and `<record><value>` as its record. After the
//! last it sends nothing and keeps running.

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

use binding::{SnapshotFrame, SNAPSHOT_FRAME};

const TEXT_BYTES: usize = 96;
const RECORD_BYTES: usize = 64;

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    nothing_in: i32,
    snapshot_out: i32,
    name: [u8; TEXT_BYTES],
    name_length: usize,
    values: [u8; TEXT_BYTES],
    values_length: usize,
    record: [u8; RECORD_BYTES],
    record_length: usize,
    every: u32,
    wait: u32,
    cursor: usize,
    /// One frame and its record, staged until the port takes them whole.
    staged: [u8; SNAPSHOT_FRAME + RECORD_BYTES + 20],
    staged_length: usize,
    written: usize,
}

/// Copy a string parameter into `field`, cut at its size.
fn take(field: &mut [u8], length: &mut usize, d: *const u8, len: usize) {
    let taken = len.min(field.len());
    *length = taken;
    if taken > 0 {
        // SAFETY: the params reader hands a pointer valid for `len` bytes,
        // and `taken` is no larger than it or the field.
        unsafe { core::ptr::copy_nonoverlapping(d, field.as_mut_ptr(), taken) };
    }
}

fluxor_rt::define_params! {
    State;

    1, name, str, 0
        => |s, d, len| { take(&mut s.name, &mut s.name_length, d, len); };
    2, values, str, 0
        => |s, d, len| { take(&mut s.values, &mut s.values_length, d, len); };
    3, every, u32, 200
        => |s, d, len| { s.every = p_u32(d, len, 0, 200); };
    4, record, str, 0
        => |s, d, len| { take(&mut s.record, &mut s.record_length, d, len); };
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

/// The next whole number in the list, its digits, and where the one after
/// it starts.
fn next_value(values: &[u8], from: usize) -> Option<(u64, usize, usize)> {
    let rest = values.get(from..)?;
    let start = rest.iter().position(|b| b.is_ascii_digit())?;
    let mut at = start;
    let mut value = 0u64;
    while let Some(&b) = rest.get(at) {
        if !b.is_ascii_digit() {
            break;
        }
        value = value.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        at += 1;
    }
    Some((value, from + start, from + at))
}

/// The binding's name, as `capability::name_of` computes it: the interface,
/// the separator, the member.
fn binding_name(name: &[u8]) -> digest::Digest {
    let mut hasher = digest::Hasher::new();
    hasher.update(name);
    hasher.finish()
}

entry! {
    State;
    primary { nothing_in, snapshot_out }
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
    if state.syscalls.is_null() || state.snapshot_out < 0 {
        return StepReturn::error(-2);
    }
    // SAFETY: stored by `module_new`, live for the module's lifetime.
    let syscalls = unsafe { &*state.syscalls };
    announce_ready!(state);
    if state.written < state.staged_length {
        wire::push_staged(
            syscalls,
            state.snapshot_out,
            &state.staged,
            &mut state.staged_length,
            &mut state.written,
        );
        return StepReturn::Continue;
    }
    if state.wait > 0 {
        state.wait -= 1;
        return StepReturn::Continue;
    }
    let values_length = state.values_length.min(TEXT_BYTES);
    let Some((value, digits_at, after)) = next_value(&state.values[..values_length], state.cursor)
    else {
        return StepReturn::Continue;
    };
    // The record: the `record` text, then the value's digits.
    let mut record = [0u8; RECORD_BYTES + 20];
    let prefix = state.record_length.min(RECORD_BYTES);
    record[..prefix].copy_from_slice(&state.record[..prefix]);
    let digits = state.values.get(digits_at..after).unwrap_or(&[]);
    let length = prefix + digits.len();
    if let Some(place) = record.get_mut(prefix..length) {
        place.copy_from_slice(digits);
    }
    let name_length = state.name_length.min(TEXT_BYTES);
    let frame = SnapshotFrame {
        name: binding_name(&state.name[..name_length]),
        value: softfloat::from_u64(value),
        length: length as u16,
    }
    .encode();
    state.staged[..SNAPSHOT_FRAME].copy_from_slice(&frame);
    state.staged[SNAPSHOT_FRAME..SNAPSHOT_FRAME + length].copy_from_slice(&record[..length]);
    state.staged_length = SNAPSHOT_FRAME + length;
    state.written = 0;
    state.cursor = after;
    state.wait = state.every;
    wire::push_staged(
        syscalls,
        state.snapshot_out,
        &state.staged,
        &mut state.staged_length,
        &mut state.written,
    );
    StepReturn::Continue
}

fluxor_rt::wasm_entry!();
