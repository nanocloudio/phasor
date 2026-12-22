//! On-graph conformance probe for slices, cancellation, and deadlines.
//!
//! The task under test is an endless loop with a safe point on its backward
//! edge, which is the case a resource policy has to be able to stop.

#![cfg_attr(not(feature = "host-test"), no_std)]

use abi::SyscallTable;
use fluxor_abi as abi;

use fluxor_rt::*;

#[macro_use]
#[path = "../../common/entry.rs"]
pub mod entry;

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
#[path = "../../common/numeric.rs"]
pub mod numeric;
#[path = "../../common/object.rs"]
pub mod object;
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
#[path = "../../common/string.rs"]
pub mod string;
#[path = "../../common/text.rs"]
pub mod text;
#[path = "../../common/unicode_id.rs"]
pub mod unicode_id;
#[path = "../../common/value.rs"]
pub mod value;
#[path = "../../common/verify.rs"]
pub mod verify;
#[path = "../../common/vm.rs"]
pub mod vm;
#[path = "../../common/wire.rs"]
pub mod wire;

use bytecode::{Function, Opcode};
use emit::{CodeBuilder, Patch, UnitWriter};
use heap::{Heap, Slot};
use regexp::Choice;
use string::Atoms;
use value::{Handle, Value};
use vm::{Completion, Frame, Progress, Termination, Vm};

const CASE_COUNT: u16 = 10;
const ARENA_BYTES: usize = 192 * 1024;
const SLOT_COUNT: usize = 3072;
const WORKLIST: usize = 512;
const IMAGE_CAPACITY: usize = 1024;
const CODE_CAPACITY: usize = 64;
const FRAME_COUNT: usize = 8;
const REGISTER_COUNT: usize = 32;
const STATE_CAPACITY: usize = 256;

/// Where a match backtracks, what it must put back, and the units it runs over.
const CHOICE_COUNT: usize = 256;
const UNDO_COUNT: usize = 256;
const SUBJECT_UNITS: usize = 1024;
struct Storage {
    arena: [u8; ARENA_BYTES],
    choices: [Choice; CHOICE_COUNT],
    undo: [(u8, u32); UNDO_COUNT],
    subject: [u16; SUBJECT_UNITS],
    slots: [Slot; SLOT_COUNT],
    worklist: [u32; WORKLIST],
    code: [u8; CODE_CAPACITY],
    image: [u8; IMAGE_CAPACITY],
    safe_points: [u32; 8],
    patches: [Patch; 8],
    labels: [u32; 8],
    verifier_state: [i32; STATE_CAPACITY],
    entries: [u32; 512],
    handles: [Handle; 384],
    frames: [Frame; FRAME_COUNT],
    registers: [Value; REGISTER_COUNT],
}

/// Assemble a unit whose entry loops for ever with a safe point on the
/// backward edge.
fn build_loop(storage: &mut Storage) -> Option<(usize, u32)> {
    let (length, points) = {
        let mut builder = CodeBuilder::new(
            &mut storage.code,
            &mut storage.safe_points,
            &mut storage.patches,
            &mut storage.labels,
        );
        let top = builder.label();
        builder.bind(top);
        builder.safe_point();
        builder.emit(Opcode::LdaZero, &[]);
        builder.jump(Opcode::Jump, top);
        let points = builder.safe_points().len();
        (builder.finish().ok()?, points)
    };
    let function = Function {
        code_offset: 0,
        code_length: length,
        register_count: 1,
        argument_count: 0,
        frame_extent: 1,
        exception_offset: 0,
        exception_count: 0,
        safe_point_offset: 0,
        safe_point_count: u32::try_from(points).unwrap_or(0),
        context_depth: 0,
        context_slots: 0,
        flags: 0,
    };
    let mut code = [0u8; CODE_CAPACITY];
    code.get_mut(..length as usize)?
        .copy_from_slice(storage.code.get(..length as usize)?);
    let mut points_copy = [0u32; 8];
    points_copy
        .get_mut(..points)?
        .copy_from_slice(storage.safe_points.get(..points)?);
    let written = UnitWriter::new(&mut storage.image)
        .write(
            &[function],
            &[],
            &[],
            code.get(..length as usize)?,
            &[],
            points_copy.get(..points)?,
            0,
        )
        .ok()?;
    Some((written, length))
}

/// How the loop ended, given a control setup, a slice size, and a slice count.
fn drive(
    storage: &mut Storage,
    fuel: u64,
    slice: u64,
    slices: u32,
    setup: impl Fn(&mut Vm<'_, '_, '_, '_>),
) -> Option<Completion> {
    let (length, _) = build_loop(storage)?;
    let bytes = storage.image.get(..length)?;
    let unit = verify::admit(bytes, &mut storage.verifier_state).ok()?;

    let mut heap = Heap::with_worklist(
        &mut storage.arena,
        &mut storage.slots,
        &mut storage.worklist,
    );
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
    setup(&mut machine);
    let mut index = 0u32;
    while index < slices {
        match machine.resume(slice) {
            Progress::Running => {}
            Progress::Finished(completion) => return Some(completion),
        }
        index += 1;
    }
    None
}

#[allow(
    clippy::match_same_arms,
    reason = "each slice, cancellation and deadline case is its own numbered assertion, so a failure names the case; arms merged because their bodies coincide would hide which one failed"
)]
fn run_case(storage: &mut Storage, case: u16) -> bool {
    match case {
        // A task that does not finish keeps its state across slices.
        0 => drive(storage, u64::MAX, 100, 20, |_| {}).is_none(),

        // Cancellation stops it at the next safe point.
        1 => matches!(
            drive(storage, u64::MAX, 100, 20, |machine| machine
                .control()
                .cancel()),
            Some(Completion::Terminated(Termination::Cancelled))
        ),

        // A deadline that has passed stops it as well.
        2 => matches!(
            drive(storage, u64::MAX, 100, 20, |machine| {
                machine.control().set_deadline(100);
                machine.control().observe(101);
            }),
            Some(Completion::Terminated(Termination::DeadlineReached))
        ),

        // A deadline in the future does not.
        3 => drive(storage, u64::MAX, 100, 20, |machine| {
            machine.control().set_deadline(1_000_000);
            machine.control().observe(1);
        })
        .is_none(),

        // No deadline at all means no deadline can pass, whatever the clock
        // says.
        4 => drive(storage, u64::MAX, 100, 20, |machine| {
            machine.control().observe(u64::MAX);
        })
        .is_none(),

        // The instruction budget is separate from the slice: it ends the task.
        5 => matches!(
            drive(storage, 500, 50, 100, |_| {}),
            Some(Completion::Terminated(Termination::FuelExhausted))
        ),

        // A one-instruction slice still makes progress.
        6 => drive(storage, u64::MAX, 1, 50, |_| {}).is_none(),

        // Cancellation wins over a deadline that has not passed.
        7 => matches!(
            drive(storage, u64::MAX, 100, 20, |machine| {
                machine.control().cancel();
                machine.control().set_deadline(1_000_000);
                machine.control().observe(1);
            }),
            Some(Completion::Terminated(Termination::Cancelled))
        ),

        // The control block reports what it was told.
        8 => {
            let mut control = vm::Control::default();
            let before = control.cancelled();
            control.cancel();
            !before && control.cancelled() && !control.expired()
        }
        9 => {
            let mut control = vm::Control::default();
            control.set_deadline(10);
            control.observe(9);
            let early = control.expired();
            control.observe(10);
            !early && control.expired()
        }
        _ => true,
    }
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
        b"phasor-control-probe",
        CASE_COUNT,
        |case| run_case(&mut state.storage, case),
    )
}

fluxor_rt::wasm_entry!();
