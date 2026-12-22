//! On-graph execution conformance against reference vectors.
//!
//! Each vector is an expression and the string another implementation of the
//! language produces for it. The module compiles and runs each one and compares
//! the result, so a disagreement with the language shows up here rather than in
//! a claim.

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
use regexp::Choice;
use source::{Limits, LineStart};
use string::Atoms;
use value::{Handle, Value};
use vm::{Completion, Frame, Vm};

const CASE_COUNT: u16 = vectors::COUNT as u16;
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
    entries: [u32; ATOM_ENTRIES],
    handles: [Handle; ATOM_HANDLES],
    frames: [Frame; FRAME_COUNT],
    registers: [Value; REGISTER_COUNT],
}

/// Compile and run `source`, then check the result's string form.
fn evaluates(storage: &mut Storage, source: &[u8], expected: &[u8]) -> bool {
    let length = {
        let mut front = frontend_storage!(storage);
        let goal = frontend::Goal::Script;
        match frontend::compile(source, goal, Limits::CEILING, FUEL, &mut front) {
            Ok(compiled) => compiled.length,
            Err(_) => return false,
        }
    };

    let Some(bytes) = storage.image.get(..length) else {
        return false;
    };
    let Ok(unit) = Unit::parse(bytes) else {
        return false;
    };

    let mut heap = Heap::new(&mut storage.arena, &mut storage.slots);
    let mut atoms = Atoms::new(&mut storage.entries, &mut storage.handles);
    let Ok(realm) = realm::create(&mut heap, &mut atoms) else {
        return false;
    };
    let mut machine = Vm::new(
        &unit,
        &mut heap,
        &mut atoms,
        &mut storage.frames,
        &mut storage.registers,
        realm,
        STEPS,
    );
    machine.attach_regexp(
        &mut storage.choices,
        &mut storage.undo,
        &mut storage.subject,
    );
    let value = match machine.run() {
        Completion::Value(value) => value,
        _ => return false,
    };
    let Ok(text) = machine.display(value) else {
        return false;
    };
    holds(machine.heap(), text, expected)
}

/// Whether a string cell holds exactly this ASCII text.
fn holds(heap: &Heap<'_>, handle: Handle, text: &[u8]) -> bool {
    let Ok(length) = string::length(heap, handle) else {
        return false;
    };
    if length as usize != text.len() {
        return false;
    }
    let mut index = 0u32;
    while (index as usize) < text.len() {
        match string::unit_at(heap, handle, index) {
            Ok(Some(unit)) if unit == u16::from(text[index as usize]) => {}
            _ => return false,
        }
        index += 1;
    }
    true
}

fn run_case(storage: &mut Storage, case: u16) -> bool {
    let Some((source, expected)) = vectors::vector(case as usize) else {
        return false;
    };
    evaluates(storage, source, expected)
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
        b"phasor-conformance-probe",
        CASE_COUNT,
        |case| run_case(&mut state.storage, case),
    )
}

fluxor_rt::wasm_entry!();
