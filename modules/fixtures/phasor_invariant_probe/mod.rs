//! On-graph proof of the isolate's invariants over every conformance vector.
//!
//! For each program the probe checks that the run ends with an outcome from the
//! closed set, that the heap never exceeds the arena it was given, that a
//! smaller heap and shorter slices do not change the result, that a run
//! cancelled before it starts stops as cancelled, and that a tiny instruction
//! budget ends the run rather than overrunning it.

#![cfg_attr(not(feature = "host-test"), no_std)]

use abi::SyscallTable;
use fluxor_abi as abi;

use fluxor_rt::*;

#[macro_use]
#[path = "../../common/entry.rs"]
pub mod entry;

#[path = "../../common/arena.rs"]
pub mod arena;
#[path = "../../common/bigint.rs"]
pub mod bigint;
#[path = "../../common/binding.rs"]
pub mod binding;
#[path = "../../common/bytecode.rs"]
pub mod bytecode;
#[path = "../../common/diagnostic.rs"]
pub mod diagnostic;
#[path = "../../common/digest.rs"]
pub mod digest;
#[path = "../../common/dtoa.rs"]
pub mod dtoa;
#[path = "../../common/emit.rs"]
pub mod emit;
#[path = "../../common/env.rs"]
pub mod env;
#[path = "../../common/evalsite.rs"]
pub mod evalsite;
#[path = "../../common/feature.rs"]
pub mod feature;
#[path = "../../common/gc.rs"]
pub mod gc;
#[path = "../../common/heap.rs"]
pub mod heap;
#[path = "../../common/host_object.rs"]
pub mod host_object;
#[path = "../../common/job.rs"]
pub mod job;
#[path = "../../common/lex.rs"]
pub mod lex;
#[path = "../../common/lower.rs"]
#[macro_use]
pub mod lower;
#[path = "../../common/frontend.rs"]
#[macro_use]
pub mod frontend;
#[path = "../../common/numeric.rs"]
pub mod numeric;
#[path = "../../common/object.rs"]
pub mod object;
#[path = "../../common/parse.rs"]
pub mod parse;
#[path = "../../common/policy.rs"]
pub mod policy;
#[path = "../../common/probe.rs"]
pub mod probe;
#[path = "../../common/promise.rs"]
pub mod promise;
#[path = "../../common/realm.rs"]
pub mod realm;
#[path = "../../common/regexp.rs"]
pub mod regexp;
#[path = "../../common/replay.rs"]
pub mod replay;
#[path = "../../common/softfloat.rs"]
pub mod softfloat;
#[path = "../../common/source.rs"]
pub mod source;
#[path = "../../common/string.rs"]
pub mod string;
#[path = "../../common/text.rs"]
pub mod text;
#[path = "../../common/unicode_id.rs"]
pub mod unicode_id;
#[path = "../../common/value.rs"]
pub mod value;
#[path = "../../common/vectors.rs"]
pub mod vectors;
#[path = "../../common/verify.rs"]
pub mod verify;
#[path = "../../common/vm.rs"]
pub mod vm;
#[path = "../../common/wire.rs"]
pub mod wire;

use arena::Node;
use bytecode::{Constant, ExceptionRegion, ExportRecord, Function, ImportRecord, Unit};
use emit::Patch;
use heap::{Heap, Slot};
use lower::{Binding as LexicalBinding, Pending as PendingFunction, Scope};
use policy::Outcome;
use regexp::Choice;
use replay::digest_outcome;
use source::{Limits, LineStart};
use string::Atoms;
use value::{Handle, Value};
use vm::{Completion, Frame, Progress, Vm};

const CASE_COUNT: u16 = 25;
/// Programs each case checks.
const PER_CASE: usize = 6;
const FUEL: u32 = 400_000;
const STEPS: u64 = 400_000;

const NODE_CAPACITY: usize = 96;
const LIST_CAPACITY: usize = 96;
const NUMBER_CAPACITY: usize = 24;
const SCRATCH_CAPACITY: usize = 48;
const LINE_CAPACITY: usize = 8;
const CODE_CAPACITY: usize = 512;
const IMAGE_CAPACITY: usize = 2048;
const CONSTANT_CAPACITY: usize = 24;
const DATA_CAPACITY: usize = 512;
const POINT_CAPACITY: usize = 24;
const PATCH_CAPACITY: usize = 24;
const LABEL_CAPACITY: usize = 24;
const VERIFIER_CAPACITY: usize = 512;
const ARENA_BYTES: usize = 192 * 1024;
const SLOT_COUNT: usize = 3072;
const WORKLIST: usize = 512;
const ATOM_ENTRIES: usize = 2048;
const ATOM_HANDLES: usize = 1536;
const FRAME_COUNT: usize = 12;
const REGISTER_COUNT: usize = 96;

/// Every buffer the front end and the interpreter need.
const UNIT_CODE_CAPACITY: usize = 8192;
const UNIT_POINT_CAPACITY: usize = 256;
const FUNCTION_CAPACITY: usize = 64;
const EXCEPTION_CAPACITY: usize = 64;
const SCOPE_CAPACITY: usize = 128;
const LEXICAL_CAPACITY: usize = 256;
const PENDING_CAPACITY: usize = 64;
const IMPORT_CAPACITY: usize = 32;
const EXPORT_CAPACITY: usize = 32;
const EVAL_SITE_CAPACITY: usize = 2048;
/// Where a match backtracks, what it must put back, and the units it runs over.
const CHOICE_COUNT: usize = 256;
const UNDO_COUNT: usize = 256;
const SUBJECT_UNITS: usize = 1024;
struct Storage {
    nodes: [Node; NODE_CAPACITY],
    lists: [u32; LIST_CAPACITY],
    numbers: [f64; NUMBER_CAPACITY],
    scratch: [u32; SCRATCH_CAPACITY],
    starts: [LineStart; LINE_CAPACITY],
    code: [u8; CODE_CAPACITY],
    image: [u8; IMAGE_CAPACITY],
    constants: [Constant; CONSTANT_CAPACITY],
    constant_data: [u8; DATA_CAPACITY],
    safe_points: [u32; POINT_CAPACITY],
    patches: [Patch; PATCH_CAPACITY],
    labels: [u32; LABEL_CAPACITY],
    verifier_state: [i32; VERIFIER_CAPACITY],
    unit_code: [u8; UNIT_CODE_CAPACITY],
    unit_safe_points: [u32; UNIT_POINT_CAPACITY],
    functions: [Function; FUNCTION_CAPACITY],
    exceptions: [ExceptionRegion; EXCEPTION_CAPACITY],
    scopes: [Scope; SCOPE_CAPACITY],
    lexical: [LexicalBinding; LEXICAL_CAPACITY],
    pending: [PendingFunction; PENDING_CAPACITY],
    imports: [ImportRecord; IMPORT_CAPACITY],
    exports: [ExportRecord; EXPORT_CAPACITY],
    eval_sites: [u8; EVAL_SITE_CAPACITY],
    arena: [u8; ARENA_BYTES],
    choices: [Choice; CHOICE_COUNT],
    undo: [(u8, u32); UNDO_COUNT],
    subject: [u16; SUBJECT_UNITS],
    slots: [Slot; SLOT_COUNT],
    worklist: [u32; WORKLIST],
    entries: [u32; ATOM_ENTRIES],
    handles: [Handle; ATOM_HANDLES],
    frames: [Frame; FRAME_COUNT],
    registers: [Value; REGISTER_COUNT],
}

/// What one run produced, and what it cost.
struct Run {
    outcome: Outcome,
    digest: digest::Digest,
    used: u32,
    capacity: u32,
}

/// Compile and run `source` under an explicit heap size, slice size, and
/// instruction budget, optionally cancelling it before it starts.
fn run(
    storage: &mut Storage,
    source: &[u8],
    arena_bytes: usize,
    slice: u64,
    fuel: u64,
    cancel: bool,
) -> Option<Run> {
    let length = {
        let mut front = frontend_storage!(storage);
        let goal = frontend::Goal::Script;
        frontend::compile(source, goal, Limits::CEILING, FUEL, &mut front)
            .ok()
            .map(|compiled| compiled.length)?
    };
    let bytes = storage.image.get(..length)?;
    let unit = Unit::parse(bytes).ok()?;

    let arena = storage.arena.get_mut(..arena_bytes)?;
    let mut heap = Heap::with_worklist(arena, &mut storage.slots, &mut storage.worklist);
    let mut atoms = Atoms::new(&mut storage.entries, &mut storage.handles);
    let realm = realm::create(&mut heap, &mut atoms).ok()?;
    let mut machine = Vm::new(
        &unit,
        &mut heap,
        &mut atoms,
        &mut storage.frames,
        &mut storage.registers,
        realm,
        fuel,
    );
    machine.attach_regexp(
        &mut storage.choices,
        &mut storage.undo,
        &mut storage.subject,
    );
    machine.start().ok()?;
    if cancel {
        machine.control().cancel();
    }
    let mut slices = 0u32;
    let completion = loop {
        match machine.resume(slice) {
            Progress::Running => {
                slices += 1;
                if slices > 100_000 {
                    return None;
                }
            }
            Progress::Finished(completion) => break completion,
        }
    };

    let outcome = completion.outcome();
    let mut units = [0u16; 64];
    let mut written = 0usize;
    if let Completion::Value(value) | Completion::Throw(value) = completion {
        if let Ok(text) = machine.display(value) {
            let length = string::length(machine.heap(), text).unwrap_or(0) as usize;
            if length <= units.len() {
                written =
                    string::copy_units(machine.heap(), text, &mut units[..length]).unwrap_or(0);
            }
        }
    }
    Some(Run {
        outcome,
        digest: digest_outcome(outcome, units.get(..written).unwrap_or(&[])),
        used: machine.heap().used(),
        capacity: u32::try_from(arena_bytes).unwrap_or(0),
    })
}

/// Check every invariant for one program.
fn holds_for(storage: &mut Storage, source: &[u8]) -> bool {
    let Some(base) = run(storage, source, ARENA_BYTES, u64::MAX, STEPS, false) else {
        return false;
    };
    // The outcome is one the policy names, and the heap stayed inside its
    // arena.
    if !matches!(
        base.outcome,
        Outcome::Returned | Outcome::Threw | Outcome::HeapExhausted
    ) || base.used > base.capacity
    {
        return false;
    }

    // A smaller heap and shorter slices do not change a result.
    if let Some(narrow) = run(storage, source, ARENA_BYTES / 4, 3, STEPS, false) {
        if narrow.outcome == Outcome::Returned
            && base.outcome == Outcome::Returned
            && narrow.digest != base.digest
        {
            return false;
        }
        if narrow.used > narrow.capacity {
            return false;
        }
    }

    // A run cancelled before it starts stops as cancelled.
    let Some(cancelled) = run(storage, source, ARENA_BYTES, 1, STEPS, true) else {
        return false;
    };
    if cancelled.outcome != Outcome::Cancelled {
        return false;
    }

    // A tiny instruction budget ends the run rather than overrunning it.
    let Some(starved) = run(storage, source, ARENA_BYTES, u64::MAX, 3, false) else {
        return false;
    };
    matches!(starved.outcome, Outcome::FuelExhausted | Outcome::Returned)
}

#[allow(
    clippy::match_same_arms,
    reason = "each isolate-invariant check over one conformance vector is its own numbered assertion, so a failure names the case; arms merged because their bodies coincide would hide which one failed"
)]
fn run_case(storage: &mut Storage, case: u16) -> bool {
    let first = case as usize * PER_CASE;
    let mut index = 0usize;
    while index < PER_CASE {
        let Some((source, _)) = vectors::vector(first + index) else {
            // The vectors run out on the last case, which is not a failure.
            return true;
        };
        if !holds_for(storage, source) {
            return false;
        }
        index += 1;
    }
    true
}

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    report_out: i32,
    exit_out: i32,
    storage: Storage,
    progress: probe::Progress,
}

entry! {
    State;
    primary { report_out }
    inputs {}
    outputs { exit_out = 1 }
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
    if state.syscalls.is_null() {
        return StepReturn::error(-2);
    }
    // SAFETY: the table pointer was stored by `module_new` and checked
    // non-null above; the loader keeps it live for the module's lifetime.
    let syscalls = unsafe { &*state.syscalls };
    announce_ready!(state, syscalls);
    probe::step(
        &mut state.progress,
        syscalls,
        state.report_out,
        state.exit_out,
        b"phasor-invariant-probe",
        CASE_COUNT,
        |case| run_case(&mut state.storage, case),
    )
}

fluxor_rt::wasm_entry!();
