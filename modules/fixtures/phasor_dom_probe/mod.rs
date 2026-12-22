//! Experiment B: a toy document reached through host objects.
//!
//! The question is whether DOM-style host objects fit the engine's step
//! model: one object per node for as long as that object lives, the
//! collector following the document's own edges, the embedder told which
//! nodes died, and layout forced synchronously inside a native. The document
//! is a toy — each element one 16 px line, eight pixels of width a byte of
//! text — and the program is compiled here, then run on the same bring-up the
//! isolate uses, rebuilt every module step, with collections opened by the
//! fixture and spread over several steps.
//!
//! The report is the program's printed lines interleaved with the
//! fixture's own (`collection`, `click`, `stale`, `live`), which the lane
//! compares exactly, and then `measure` lines, which it does not.

#![cfg_attr(not(feature = "host-test"), no_std)]

use core::ffi::c_void;

use abi::SyscallTable;
use fluxor_abi as abi;

use fluxor_rt::*;

#[macro_use]
#[path = "../../common/entry.rs"]
pub mod entry;

#[path = "../../common/agent.rs"]
#[macro_use]
pub mod agent;
#[path = "../../common/arena.rs"]
pub mod arena;
#[path = "../../common/bigint.rs"]
pub mod bigint;
#[path = "../../common/binding.rs"]
pub mod binding;
#[path = "../../common/bytecode.rs"]
pub mod bytecode;
#[path = "../../common/capability.rs"]
pub mod capability;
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
#[path = "../../common/register.rs"]
pub mod register;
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
#[path = "../../common/verify.rs"]
pub mod verify;
#[path = "../../common/vm.rs"]
pub mod vm;
#[path = "../../common/wire.rs"]
pub mod wire;

use arena::Node;
use binding::{Binding, CallRecord, Pending};
use bytecode::{Constant, ExceptionRegion, ExportRecord, Function, ImportRecord, Unit};
use emit::Patch;
use heap::Slot;
use host_object::{Registry, MAX_CLASSES};
use job::Job;
use lower::{Binding as LexicalBinding, Pending as PendingFunction, Scope};
use realm::{native::HOST_BASE, Entry, Realm};
use regexp::Choice;
use source::{Limits, LineStart};
use value::{Handle, Value};
use vm::{Completion, Frame, HostAttach, Progress, Saves, Vm};

/// The program. Nodes it builds inside functions are reachable afterwards
/// only through the document, so whatever survives a collection survived
/// by the document's edges.
const SOURCE: &[u8] = br#"
function rect(node) {
  const r = node.getBoundingClientRect();
  return r.x + "," + r.y + "," + r.width + "," + r.height;
}
const body = document.body;
let keep = null;
function build() {
  const a = document.createElement("p");
  a.textContent = "hello";
  body.appendChild(a);
  const b = document.createElement("p");
  b.textContent = "hi";
  body.appendChild(b);
  keep = b;
  print("b " + rect(b));
  print("b again " + rect(b));
  const c = document.createElement("span");
  c.textContent = "inner text";
  a.appendChild(c);
  print("b moved " + rect(b));
  print("a " + rect(a));
  print("body " + rect(body));
  print("identity " + (body.firstChild === a) + " " + (c.parentNode === a) + " " + (document.body === body) + " " + (body.lastChild === b));
  c.mark = "kept";
  a.addEventListener("click", function (event) {
    print("click " + event.type + " " + (event.target === document.body.firstChild) + " " + event.target.firstChild.mark);
  });
}
build();
print("layouts " + document.layouts);
let held = (function () {
  const d = document.createElement("div");
  const i = document.createElement("i");
  d.appendChild(i);
  i.mark = "held";
  print("detached " + rect(d));
  return d;
})();
(function () {
  document.createElement("lost1");
  const x = document.createElement("lost2");
  x.appendChild(document.createElement("lost3"));
})();
const view = new Uint8Array(4);
print("viewport " + viewport(view) + " " + view[0] + "x" + view[1] + " " + viewport());
function phase2() {
  const a = document.body.firstChild;
  print("phase2 " + a.tagName + " " + a.firstChild.mark + " " + held.firstChild.mark + " " + (document.body.lastChild === keep));
  held = null;
}
function phase3() {
  print("phase3 " + document.body.firstChild.firstChild.mark + " " + rect(keep));
}
function measure(n) {
  const box = document.createElement("div");
  body.appendChild(box);
  for (let i = 0; i < n; i++) {
    const e = document.createElement("e");
    e.textContent = "item";
    box.appendChild(e);
  }
  for (let k = 0; k < 64; k++) {
    box.textContent = k % 2 ? "a" : "bb";
    box.getBoundingClientRect();
  }
}
let moving = null;
// Its own function: a node a closure's environment holds is reachable, as
// the language says, so the removed one is made where no closure is.
function removeOne(t) {
  const gone = document.createElement("gone");
  body.appendChild(gone);
  print("removed " + (body.removeChild(gone) === gone) + " " + (gone.parentNode === null) + " " + (body.lastChild === t));
}
function phase4() {
  const t = document.createElement("t");
  body.appendChild(t);
  const first = function () { print("listener first"); };
  const third = function () { print("listener third"); };
  t.addEventListener("click", first);
  t.addEventListener("click", function () { print("listener second"); });
  t.addEventListener("click", first);
  t.addEventListener("click", third);
  t.removeEventListener("click", third);
  t.addEventListener("click", function () { throw new Error("boom"); });
  t.addEventListener("click", function () { print("listener after boom"); });
  t.click();
  removeOne(t);
  globalThis.weak = new WeakRef(document.createElement("weak"));
  globalThis.weakMap = new WeakMap();
  weakMap.set(document.createElement("wkey"), 1);
  const m = document.createElement("m");
  const inner = document.createElement("mi");
  inner.mark = "moved";
  m.appendChild(inner);
  t.appendChild(m);
  moving = m;
}
function move() {
  const target = document.body.firstChild;
  target.insertBefore(moving, target.firstChild);
  print("move " + (moving.parentNode === target) + " " + (target.firstChild === moving) + " " + (document.body.lastChild.firstChild === null));
  moving = null;
}
function phase6() {
  const m = document.body.firstChild.firstChild;
  print("phase6 " + m.tagName + " " + m.firstChild.mark + " " + (weak.deref() !== undefined) + " " + weak.deref().tagName);
}
function spin(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { s = s + i; }
  return s;
}
0;
"#;

const FUEL: u32 = 4_000_000;

// The front end, sized for the program above.
const NODE_CAPACITY: usize = 2048;
const LIST_CAPACITY: usize = 2048;
const NUMBER_CAPACITY: usize = 64;
const SCRATCH_CAPACITY: usize = 512;
const LINE_CAPACITY: usize = 128;
const CODE_CAPACITY: usize = 4096;
const IMAGE_CAPACITY: usize = 16 * 1024;
const CONSTANT_CAPACITY: usize = 256;
const DATA_CAPACITY: usize = 4096;
const POINT_CAPACITY: usize = 256;
const PATCH_CAPACITY: usize = 256;
const LABEL_CAPACITY: usize = 256;
const VERIFIER_CAPACITY: usize = 4096;
const UNIT_CODE_CAPACITY: usize = 16 * 1024;
const UNIT_POINT_CAPACITY: usize = 512;
const FUNCTION_CAPACITY: usize = 64;
const EXCEPTION_CAPACITY: usize = 64;
const SCOPE_CAPACITY: usize = 256;
const LEXICAL_CAPACITY: usize = 512;
const PENDING_CAPACITY: usize = 64;
const IMPORT_CAPACITY: usize = 32;
const EXPORT_CAPACITY: usize = 32;
const EVAL_SITE_CAPACITY: usize = 4096;

// The machine: the isolate's application profile, but for the arena, which
// is large enough that no collection happens except the ones opened here.
const ARENA_BYTES: usize = 512 * 1024;
const SLOT_COUNT: usize = 8192;
const WORKLIST: usize = 2048;
const ATOM_ENTRIES: usize = 2048;
const ATOM_HANDLES: usize = 1536;
const FRAME_COUNT: usize = 64;
const REGISTER_COUNT: usize = 1024;
const ROOT_COUNT: usize = 8192;
const JOB_COUNT: usize = 16;
const BINDING_COUNT: usize = 1;
const PENDING_COUNT: usize = 1;
const OUTBOX_COUNT: usize = 1;
const CHOICE_COUNT: usize = 256;
const UNDO_COUNT: usize = 256;
const SUBJECT_UNITS: usize = 1024;
/// The isolate's application slice, so a body that forces layout is sliced
/// as the isolate would slice it.
const SLICE: u64 = 4096;
const JOB_SLICE: u32 = 16;
/// Cells or bytes per collection slice, and one slice per step: every
/// collection here spans many module steps.
const COLLECTION_SLICE: u32 = 512;
const COLLECTION_BUDGET: u32 = 1;

/// Entries in the registry, and nodes in the document: one each.
const HOST_CAPACITY: usize = 256;
const TEXT_BYTES: usize = 24;
const TAG_BYTES: usize = 8;
const NONE: u16 = u16::MAX;
/// Bytes of a snapshot region: the length, then the record.
const RECORD_STRIDE: usize = binding::SNAPSHOT_RECORD_HEADER + 16;
/// Fuel a forced layout is charged per node it visits.
const LAYOUT_CHARGE: u64 = 1;

const CLASS_ELEMENT: u8 = 0;
const CLASS_DOCUMENT: u8 = 1;

mod id {
    pub const CREATE_ELEMENT: u32 = 0;
    pub const BODY: u32 = 1;
    pub const APPEND_CHILD: u32 = 2;
    pub const TEXT_GET: u32 = 3;
    pub const TEXT_SET: u32 = 4;
    pub const RECT: u32 = 5;
    pub const LISTEN: u32 = 6;
    pub const FIRST_CHILD: u32 = 7;
    pub const LAST_CHILD: u32 = 8;
    pub const PARENT: u32 = 9;
    pub const TAG: u32 = 10;
    pub const LAYOUTS: u32 = 11;
    // 12 is unassigned.
    pub const UNLISTEN: u32 = 13;
    pub const REMOVE_CHILD: u32 = 14;
    pub const INSERT_BEFORE: u32 = 15;
    pub const CLICK: u32 = 16;
}

/// One node of the toy document. Its token in the registry is its index.
#[derive(Clone, Copy)]
struct DomNode {
    handle: u64,
    parent: u16,
    first: u16,
    last: u16,
    next: u16,
    text: [u8; TEXT_BYTES],
    text_length: u8,
    tag: [u8; TAG_BYTES],
    tag_length: u8,
    used: bool,
    listener: bool,
    /// The layout this rectangle belongs to; another means detached.
    epoch: u32,
    rect: [u32; 4],
}

impl DomNode {
    const EMPTY: Self = Self {
        handle: 0,
        parent: NONE,
        first: NONE,
        last: NONE,
        next: NONE,
        text: [0; TEXT_BYTES],
        text_length: 0,
        tag: [0; TAG_BYTES],
        tag_length: 0,
        used: false,
        listener: false,
        epoch: 0,
        rect: [0; 4],
    };
}

/// What forced layouts cost, between two reads of it.
#[derive(Clone, Copy, Default)]
struct Cost {
    layouts: u32,
    visits: u64,
    micros: u64,
    worst_visits: u32,
    worst_micros: u64,
}

/// The embedder's state: the context the natives and the trace are handed.
struct Document {
    syscalls: *const SyscallTable,
    nodes: [DomNode; HOST_CAPACITY],
    dirty: bool,
    epoch: u32,
    /// Forced layouts, over the run.
    layouts: u32,
    cost: Cost,
}

const DOCUMENT: usize = 0;
const BODY: usize = 1;

impl Document {
    fn allocate(&mut self, tag: &[u8]) -> Option<usize> {
        let index = self.nodes.iter().position(|node| !node.used)?;
        let node = self.nodes.get_mut(index)?;
        *node = DomNode::EMPTY;
        node.used = true;
        let length = tag.len().min(TAG_BYTES);
        node.tag
            .get_mut(..length)?
            .copy_from_slice(tag.get(..length)?);
        node.tag_length = u8::try_from(length).ok()?;
        Some(index)
    }

    fn node(&self, index: usize) -> Option<&DomNode> {
        self.nodes.get(index).filter(|node| node.used)
    }

    /// Whether `ancestor` is `node` or above it.
    fn contains(&self, ancestor: usize, node: usize) -> bool {
        let mut at = node;
        let mut guard = 0usize;
        while guard <= HOST_CAPACITY {
            if at == ancestor {
                return true;
            }
            match self.nodes.get(at) {
                Some(found) if found.parent != NONE => at = usize::from(found.parent),
                _ => return false,
            }
            guard += 1;
        }
        false
    }

    /// Take `child` out of its parent's children: an edge change, made
    /// only while no collection is open (no native runs during one).
    fn detach(&mut self, child: usize) -> bool {
        let Some(parent) = self.nodes.get(child).map(|node| node.parent) else {
            return false;
        };
        if parent == NONE {
            return true;
        }
        let (Ok(child16), parent) = (u16::try_from(child), usize::from(parent)) else {
            return false;
        };
        let next = self.nodes.get(child).map_or(NONE, |node| node.next);
        let mut previous = NONE;
        let mut at = self.nodes.get(parent).map_or(NONE, |node| node.first);
        while at != NONE && at != child16 {
            previous = at;
            at = self
                .nodes
                .get(usize::from(at))
                .map_or(NONE, |node| node.next);
        }
        if at == NONE {
            return false;
        }
        if previous == NONE {
            if let Some(node) = self.nodes.get_mut(parent) {
                node.first = next;
            }
        } else if let Some(node) = self.nodes.get_mut(usize::from(previous)) {
            node.next = next;
        }
        if let Some(node) = self.nodes.get_mut(parent) {
            if node.last == child16 {
                node.last = previous;
            }
        }
        if let Some(node) = self.nodes.get_mut(child) {
            node.parent = NONE;
            node.next = NONE;
        }
        self.dirty = true;
        true
    }

    /// Put `child` under `parent` before `reference`, or last when there is
    /// none. An attached `child` is moved: taken from where it was first.
    fn insert_before(&mut self, parent: usize, child: usize, reference: Option<usize>) -> bool {
        if child == DOCUMENT || child == BODY || self.contains(child, parent) {
            return false;
        }
        let Some(reference) = reference else {
            return self.append(parent, child);
        };
        if reference == child {
            return true;
        }
        if self
            .nodes
            .get(reference)
            .is_none_or(|node| usize::from(node.parent) != parent)
        {
            return false;
        }
        if !self.detach(child) {
            return false;
        }
        let (Ok(child16), Ok(parent16), Ok(reference16)) = (
            u16::try_from(child),
            u16::try_from(parent),
            u16::try_from(reference),
        ) else {
            return false;
        };
        let mut previous = NONE;
        let mut at = self.nodes.get(parent).map_or(NONE, |node| node.first);
        while at != NONE && at != reference16 {
            previous = at;
            at = self
                .nodes
                .get(usize::from(at))
                .map_or(NONE, |node| node.next);
        }
        if previous == NONE {
            if let Some(node) = self.nodes.get_mut(parent) {
                node.first = child16;
            }
        } else if let Some(node) = self.nodes.get_mut(usize::from(previous)) {
            node.next = child16;
        }
        if let Some(node) = self.nodes.get_mut(child) {
            node.parent = parent16;
            node.next = reference16;
        }
        self.dirty = true;
        true
    }

    fn append(&mut self, parent: usize, child: usize) -> bool {
        if child == DOCUMENT || child == BODY || self.contains(child, parent) {
            return false;
        }
        // An attached node is moved: taken from where it was first.
        if !self.detach(child) {
            return false;
        }
        let last = match self.nodes.get(parent) {
            Some(node) => node.last,
            None => return false,
        };
        let (Ok(child16), Ok(parent16)) = (u16::try_from(child), u16::try_from(parent)) else {
            return false;
        };
        if last == NONE {
            if let Some(node) = self.nodes.get_mut(parent) {
                node.first = child16;
            }
        } else if let Some(node) = self.nodes.get_mut(usize::from(last)) {
            node.next = child16;
        }
        if let Some(node) = self.nodes.get_mut(parent) {
            node.last = child16;
        }
        if let Some(node) = self.nodes.get_mut(child) {
            node.parent = parent16;
        }
        self.dirty = true;
        true
    }

    /// Lay out the tree under the document: every attached element one 16 px
    /// line in document order, a block as tall as its lines and as wide as
    /// its widest line. Answers the nodes visited. No recursion and no stack:
    /// the parent links are the way back up.
    fn layout(&mut self) -> u32 {
        self.epoch = self.epoch.wrapping_add(1);
        let epoch = self.epoch;
        let mut visits = 0u32;
        let mut line = 0u32;
        let mut at = match self.nodes.get(DOCUMENT) {
            Some(node) => node.first,
            None => NONE,
        };
        let mut start = [0u32; HOST_CAPACITY];
        while at != NONE {
            let index = usize::from(at);
            let Some(node) = self.nodes.get_mut(index) else {
                break;
            };
            visits += 1;
            node.epoch = epoch;
            node.rect = [0, line * 16, u32::from(node.text_length) * 8, 0];
            if let Some(slot) = start.get_mut(index) {
                *slot = line;
            }
            line += 1;
            if node.first != NONE {
                at = node.first;
                continue;
            }
            // Finish this node and every ancestor it is the last child of.
            let mut done = index;
            loop {
                let (parent, next, width) = match self.nodes.get_mut(done) {
                    Some(node) => {
                        let began = start.get(done).copied().unwrap_or(0);
                        node.rect[3] = (line - began) * 16;
                        (node.parent, node.next, node.rect[2])
                    }
                    None => (NONE, NONE, 0),
                };
                if parent != NONE && usize::from(parent) != DOCUMENT {
                    if let Some(node) = self.nodes.get_mut(usize::from(parent)) {
                        node.rect[2] = node.rect[2].max(width);
                    }
                }
                if next != NONE {
                    at = next;
                    break;
                }
                if parent == NONE || usize::from(parent) == DOCUMENT {
                    at = NONE;
                    break;
                }
                done = usize::from(parent);
            }
        }
        self.dirty = false;
        visits
    }

    /// The `n`th edge of a node, as the registry's handle: its parent first,
    /// then its children in order.
    fn edge(&self, index: usize, n: u32) -> Option<u64> {
        let node = self.node(index)?;
        let mut n = n;
        if node.parent != NONE {
            if n == 0 {
                return Some(self.node(usize::from(node.parent))?.handle);
            }
            n -= 1;
        }
        let mut child = node.first;
        while child != NONE {
            let found = self.node(usize::from(child))?;
            if n == 0 {
                return Some(found.handle);
            }
            n -= 1;
            child = found.next;
        }
        None
    }
}

/// The registry's edges for one node.
fn document_trace(context: *mut c_void, token: u64, from: u32, out: &mut [u64]) -> usize {
    // SAFETY: the context is the fixture's `Document`, handed in by the step
    // that attached it; the trace runs inside that step, reads only, and no
    // other reference to the document is in use while the collector runs.
    let document = unsafe { &*context.cast::<Document>() };
    let Ok(index) = usize::try_from(token) else {
        return 0;
    };
    let mut written = 0usize;
    for slot in out.iter_mut() {
        let Some(handle) = document.edge(index, from + u32::try_from(written).unwrap_or(0)) else {
            break;
        };
        *slot = handle;
        written += 1;
    }
    written
}

/// The node a value stands for: its index in the document.
fn node_of(machine: &Vm<'_, '_, '_, '_>, value: Value) -> Option<usize> {
    let (_, token) = machine.host_token(value)?;
    usize::try_from(token).ok()
}

fn object_of(
    machine: &mut Vm<'_, '_, '_, '_>,
    document: &Document,
    index: u16,
) -> Result<Value, Completion> {
    if index == NONE {
        return Ok(Value::NULL);
    }
    match document.node(usize::from(index)) {
        Some(node) => machine.host_object(node.handle),
        None => Ok(Value::NULL),
    }
}

/// Deliver a click to `object`: each of its click listeners, in the order
/// they were added, as a job of its own, so one that throws ends only
/// itself. The list is read before any runs.
fn dispatch_click(machine: &mut Vm<'_, '_, '_, '_>, object: Value) -> Result<usize, Completion> {
    let mut listeners = [Value::UNDEFINED; 16];
    let count = machine.list_matching(object, b"click", &mut listeners)?;
    for listener in listeners.iter().take(count) {
        let event = machine.new_object()?;
        let kind = machine.new_text(b"click")?;
        machine.put(event, b"type", kind)?;
        machine.put(event, b"target", object)?;
        machine.enqueue_call(*listener, event)?;
    }
    Ok(count)
}

/// A listener threw: say so, in order with what the program printed, as a
/// console does, and go on.
fn document_report(_context: *mut c_void, machine: &mut Vm<'_, '_, '_, '_>, thrown: Value) {
    let message = machine.read(thrown, b"message").unwrap_or(Value::UNDEFINED);
    let mut text = [0u8; 64];
    let length = machine.text_bytes(message, &mut text).unwrap_or(0);
    machine.print_bytes(b"reported ");
    machine.print_bytes(text.get(..length).unwrap_or(&[]));
    machine.print_bytes(b"\n");
}

/// Every native the document's prototypes carry.
fn document_call(
    context: *mut c_void,
    machine: &mut Vm<'_, '_, '_, '_>,
    native: u32,
    this: Value,
    arguments: &[Value],
) -> Result<Value, Completion> {
    // SAFETY: as for `document_trace`; a native runs inside the step that
    // attached the document, and the machine holds no reference into it.
    let document = unsafe { &mut *context.cast::<Document>() };
    let first = arguments.first().copied().unwrap_or(Value::UNDEFINED);
    let Some(index) = node_of(machine, this) else {
        return Err(machine.type_error());
    };
    match native {
        id::CREATE_ELEMENT => {
            let mut tag = [0u8; TAG_BYTES];
            let length = machine.text_bytes(first, &mut tag)?;
            let Some(created) = document.allocate(tag.get(..length).unwrap_or(&[])) else {
                return Err(machine.type_error());
            };
            let opened = machine
                .host_registry()
                .map(|registry| registry.open(CLASS_ELEMENT, created as u64));
            let Some(Ok(handle)) = opened else {
                if let Some(node) = document.nodes.get_mut(created) {
                    node.used = false;
                }
                return Err(machine.type_error());
            };
            if let Some(node) = document.nodes.get_mut(created) {
                node.handle = handle;
            }
            machine.host_object(handle)
        }
        id::BODY => object_of(machine, document, BODY as u16),
        id::APPEND_CHILD => {
            let Some(child) = node_of(machine, first) else {
                return Err(machine.type_error());
            };
            if !document.append(index, child) {
                return Err(machine.type_error());
            }
            Ok(first)
        }
        id::TEXT_GET => {
            let node = document.node(index).copied().unwrap_or(DomNode::EMPTY);
            machine.new_text(
                node.text
                    .get(..usize::from(node.text_length))
                    .unwrap_or(&[]),
            )
        }
        id::TEXT_SET => {
            let mut text = [0u8; TEXT_BYTES];
            let length = machine.text_bytes(first, &mut text)?;
            if let Some(node) = document.nodes.get_mut(index) {
                node.text = text;
                node.text_length = u8::try_from(length).unwrap_or(0);
            }
            document.dirty = true;
            Ok(Value::UNDEFINED)
        }
        id::RECT => {
            // Forced layout: the tree is laid out here, inside the call, if
            // anything changed since the last time.
            if document.dirty {
                // SAFETY: the table outlives the module.
                let began = unsafe { dev_micros(&*document.syscalls) };
                let visits = document.layout();
                // SAFETY: as above.
                let micros = unsafe { dev_micros(&*document.syscalls) }.saturating_sub(began);
                document.layouts += 1;
                let cost = &mut document.cost;
                cost.layouts += 1;
                cost.visits += u64::from(visits);
                cost.micros += micros;
                cost.worst_visits = cost.worst_visits.max(visits);
                cost.worst_micros = cost.worst_micros.max(micros);
                machine.charge(u64::from(visits) * LAYOUT_CHARGE);
            }
            let node = document.node(index).copied().unwrap_or(DomNode::EMPTY);
            let rect = if node.epoch == document.epoch {
                node.rect
            } else {
                [0; 4]
            };
            let object = machine.new_object()?;
            machine.put(object, b"x", Value::number(f64::from(rect[0])))?;
            machine.put(object, b"y", Value::number(f64::from(rect[1])))?;
            machine.put(object, b"width", Value::number(f64::from(rect[2])))?;
            machine.put(object, b"height", Value::number(f64::from(rect[3])))?;
            Ok(object)
        }
        id::LISTEN | id::UNLISTEN => {
            let mut kind = [0u8; 16];
            let length = machine.text_bytes(first, &mut kind)?;
            let listener = arguments.get(1).copied().unwrap_or(Value::UNDEFINED);
            if !machine.callable(listener) {
                return Err(machine.type_error());
            }
            let kind = kind.get(..length).unwrap_or(&[]);
            // The listeners live on the node's object, in the order they
            // were added, so they live exactly as long as the node is
            // reachable.
            if native == id::LISTEN {
                machine.list_append(this, kind, listener)?;
                if let Some(node) = document.nodes.get_mut(index) {
                    node.listener = true;
                }
            } else {
                machine.list_remove(this, kind, listener)?;
            }
            Ok(Value::UNDEFINED)
        }
        id::CLICK => {
            dispatch_click(machine, this)?;
            Ok(Value::UNDEFINED)
        }
        id::REMOVE_CHILD => {
            let Some(child) = node_of(machine, first) else {
                return Err(machine.type_error());
            };
            if document
                .node(child)
                .is_none_or(|node| usize::from(node.parent) != index)
                || !document.detach(child)
            {
                return Err(machine.type_error());
            }
            Ok(first)
        }
        id::INSERT_BEFORE => {
            let Some(child) = node_of(machine, first) else {
                return Err(machine.type_error());
            };
            let second = arguments.get(1).copied().unwrap_or(Value::NULL);
            let reference = if second.is_null() || second.is_undefined() {
                None
            } else {
                match node_of(machine, second) {
                    Some(found) => Some(found),
                    None => return Err(machine.type_error()),
                }
            };
            if !document.insert_before(index, child, reference) {
                return Err(machine.type_error());
            }
            Ok(first)
        }
        id::FIRST_CHILD => {
            let child = document.node(index).map_or(NONE, |node| node.first);
            object_of(machine, document, child)
        }
        id::LAST_CHILD => {
            let child = document.node(index).map_or(NONE, |node| node.last);
            object_of(machine, document, child)
        }
        id::PARENT => {
            let parent = document.node(index).map_or(NONE, |node| node.parent);
            object_of(machine, document, parent)
        }
        id::TAG => {
            let node = document.node(index).copied().unwrap_or(DomNode::EMPTY);
            machine.new_text(node.tag.get(..usize::from(node.tag_length)).unwrap_or(&[]))
        }
        id::LAYOUTS => Ok(Value::number(f64::from(document.layouts))),
        _ => Err(machine.type_error()),
    }
}

/// What the fixture does next, in order.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Stage {
    Body,
    Collect(u8),
    /// A global function of the program, by `function_name`, with one
    /// numeric argument.
    Call(u8, u32),
    Click,
    /// Open a collection and, in the same step, queue a program function:
    /// the call waits for the collection to close, because no code runs
    /// while one is open. How an edge change made "during" a collection is
    /// made after it.
    CollectThenCall(u8, u8),
    Measure(u32),
    Spin(u32),
    Done,
}

/// The run, as stages. Read by index from a function, not a table: a
/// borrowed table of rows holding byte strings would need relocations.
fn stage(at: u8) -> Stage {
    match at {
        0 => Stage::Body,
        1 => Stage::Collect(1),
        2 => Stage::Call(0, 0),
        3 => Stage::Collect(2),
        4 => Stage::Click,
        5 => Stage::Call(1, 0),
        6 => Stage::Collect(3),
        7 => Stage::Call(4, 0),
        8 => Stage::Collect(4),
        9 => Stage::CollectThenCall(5, 5),
        10 => Stage::Collect(6),
        11 => Stage::Call(6, 0),
        12 => Stage::Measure(16),
        13 => Stage::Measure(48),
        14 => Stage::Measure(176),
        15 => Stage::Spin(200_000),
        _ => Stage::Done,
    }
}

/// A program function's name, held inline: a table of byte strings would
/// need relocations a module image does not get.
const fn function_name(which: u8) -> ([u8; 7], usize) {
    match which {
        0 => (*b"phase2\0", 6),
        1 => (*b"phase3\0", 6),
        2 => (*b"measure", 7),
        4 => (*b"phase4\0", 6),
        5 => (*b"move\0\0\0", 4),
        6 => (*b"phase6\0", 6),
        _ => (*b"spin\0\0\0", 4),
    }
}

/// Every buffer the front end borrows.
struct Front {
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
}

/// Every buffer the machine borrows.
struct Machine {
    arena: [u8; ARENA_BYTES],
    slots: [Slot; SLOT_COUNT],
    worklist: [u32; WORKLIST],
    entries: [u32; ATOM_ENTRIES],
    handles: [Handle; ATOM_HANDLES],
    frames: [Frame; FRAME_COUNT],
    registers: [Value; REGISTER_COUNT],
    roots: [Handle; ROOT_COUNT],
    jobs: [Job; JOB_COUNT],
    choices: [Choice; CHOICE_COUNT],
    undo: [(u8, u32); UNDO_COUNT],
    subject: [u16; SUBJECT_UNITS],
    descriptors: [Binding; BINDING_COUNT],
    pending: [Pending; PENDING_COUNT],
    outbox: [CallRecord; OUTBOX_COUNT],
    records: [u8; RECORD_STRIDE * BINDING_COUNT],
}

/// Where the run is, apart from the buffers.
struct Flow {
    stage: u8,
    /// Whether the stage's action has been taken and it is waiting on it.
    begun: bool,
    collection_steps: u32,
    stale_checked: u32,
    stale_refused: u32,
    failed: bool,
    /// Fuel and time across a stage that measures them.
    fuel_before: u64,
    micros_before: u64,
    /// The longest any one step took, and the stage it was in.
    worst_step: u64,
}

const TRANSCRIPT_BYTES: usize = 8 * 1024;
const PRINT_BYTES: usize = 2048;

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    report_out: i32,
    exit_out: i32,
    phase: u8,
    image_length: usize,
    started: bool,
    realm: Option<Realm>,
    saves: Saves,
    host_slots: [host_object::Slot; HOST_CAPACITY],
    prototypes: [Value; MAX_CLASSES],
    document: Document,
    flow: Flow,
    printed: [u8; PRINT_BYTES],
    printed_length: usize,
    transcript: [u8; TRANSCRIPT_BYTES],
    transcript_length: usize,
    written: usize,
    front: Front,
    machine: Machine,
}

fn say(state_transcript: &mut [u8; TRANSCRIPT_BYTES], length: &mut usize, parts: &[&[u8]]) {
    for part in parts {
        let end = (*length + part.len()).min(TRANSCRIPT_BYTES);
        let take = end - *length;
        if let (Some(target), Some(source)) =
            (state_transcript.get_mut(*length..end), part.get(..take))
        {
            target.copy_from_slice(source);
        }
        *length = end;
    }
}

/// A number in decimal, into `out`; answers its length.
fn number(value: u64, out: &mut [u8; 20]) -> usize {
    let mut digits = [0u8; 20];
    let mut count = 0usize;
    let mut rest = value;
    loop {
        if let Some(slot) = digits.get_mut(count) {
            *slot = b'0' + (rest % 10) as u8;
        }
        count += 1;
        rest /= 10;
        if rest == 0 || count == digits.len() {
            break;
        }
    }
    for (at, slot) in out.iter_mut().take(count).enumerate() {
        *slot = digits.get(count - 1 - at).copied().unwrap_or(b'0');
    }
    count
}

entry! {
    State;
    primary { report_out }
    inputs {}
    outputs { exit_out = 1 }
}

/// Compile the program into the image buffer.
fn compile(state: &mut State) -> bool {
    let mut front = frontend_storage!(state.front);
    match frontend::compile(
        SOURCE,
        frontend::Goal::Script,
        Limits::CEILING,
        FUEL,
        &mut front,
    ) {
        Ok(compiled) => {
            state.image_length = compiled.length;
            true
        }
        Err(_) => false,
    }
}

/// Lay out the document's two fixed nodes and their registry entries.
fn set_up(machine: &mut Vm<'_, '_, '_, '_>, document: &mut Document) -> Result<(), Completion> {
    let element = [
        Entry::Method(b"appendChild", HOST_BASE + id::APPEND_CHILD),
        Entry::Accessor(
            b"textContent",
            HOST_BASE + id::TEXT_GET,
            HOST_BASE + id::TEXT_SET,
        ),
        Entry::Method(b"getBoundingClientRect", HOST_BASE + id::RECT),
        Entry::Method(b"addEventListener", HOST_BASE + id::LISTEN),
        Entry::Method(b"removeEventListener", HOST_BASE + id::UNLISTEN),
        Entry::Method(b"removeChild", HOST_BASE + id::REMOVE_CHILD),
        Entry::Method(b"insertBefore", HOST_BASE + id::INSERT_BEFORE),
        Entry::Method(b"click", HOST_BASE + id::CLICK),
        Entry::Getter(b"firstChild", HOST_BASE + id::FIRST_CHILD),
        Entry::Getter(b"lastChild", HOST_BASE + id::LAST_CHILD),
        Entry::Getter(b"parentNode", HOST_BASE + id::PARENT),
        Entry::Getter(b"tagName", HOST_BASE + id::TAG),
    ];
    machine.host_class(CLASS_ELEMENT, &element)?;
    let documents = [
        Entry::Method(b"createElement", HOST_BASE + id::CREATE_ELEMENT),
        Entry::Getter(b"body", HOST_BASE + id::BODY),
        Entry::Getter(b"layouts", HOST_BASE + id::LAYOUTS),
    ];
    machine.host_class(CLASS_DOCUMENT, &documents)?;

    for node in document.nodes.iter_mut() {
        *node = DomNode::EMPTY;
    }
    let root = document.allocate(b"#doc");
    let body = document.allocate(b"body");
    let (Some(DOCUMENT), Some(BODY)) = (root, body) else {
        return Err(Completion::MALFORMED);
    };
    let Some(registry) = machine.host_registry() else {
        return Err(Completion::MALFORMED);
    };
    let (Ok(root), Ok(body)) = (
        registry.open(CLASS_DOCUMENT, DOCUMENT as u64),
        registry.open(CLASS_ELEMENT, BODY as u64),
    ) else {
        return Err(Completion::MALFORMED);
    };
    // The document is the embedder's root; the body lives by its edge.
    if registry.hold(root, true).is_err() {
        return Err(Completion::MALFORMED);
    }
    if let Some(node) = document.nodes.get_mut(DOCUMENT) {
        node.handle = root;
    }
    if let Some(node) = document.nodes.get_mut(BODY) {
        node.handle = body;
    }
    if let Some(node) = document.nodes.get_mut(DOCUMENT) {
        node.first = BODY as u16;
        node.last = BODY as u16;
    }
    if let Some(node) = document.nodes.get_mut(BODY) {
        node.parent = DOCUMENT as u16;
    }
    document.dirty = true;
    let object = machine.host_object(root)?;
    let global = machine.global();
    machine.put(global, b"document", object)?;
    machine.install_print()?;
    // The snapshot form: a record the host commits and the program copies
    // out. The viewport is 80 by 60, as two bytes.
    machine.define_binding(b"viewport", 0)?;
    machine
        .commit_snapshot_record(0, &[80, 60])
        .map_err(|_| Completion::MALFORMED)?;
    Ok(())
}

/// The registry over the fixture's storage: fresh on the first bring-up,
/// adopted on every one after.
fn registry<'a>(
    slots: &'a mut [host_object::Slot; HOST_CAPACITY],
    prototypes: &'a mut [Value; MAX_CLASSES],
    fresh: bool,
) -> Registry<'a> {
    if fresh {
        Registry::new(slots, prototypes)
    } else {
        Registry::adopt(slots, prototypes)
    }
}

/// Write one line of what the fixture saw into the transcript.
macro_rules! line {
    ($flow:expr, $($part:expr),* $(,)?) => {
        say($flow.0, $flow.1, &[$($part),*, b"\n"])
    };
}

/// One module step of the run: bring the machine up over the state, do the
/// stage's work, save.
#[allow(
    unexpected_cfgs,
    reason = "agent_storage! names the omit_regexp variant flag, which this module does not declare"
)]
fn advance(state: &mut State) -> bool {
    let Some(bytes) = state.front.image.get(..state.image_length) else {
        return false;
    };
    // SAFETY: the image is not written after compilation, so the unit may
    // read it while the rest of the state moves.
    let bytes: &[u8] = unsafe { core::slice::from_raw_parts(bytes.as_ptr(), bytes.len()) };
    let Ok(unit) = Unit::parse(bytes) else {
        return false;
    };
    let units = [unit];
    let fresh = !state.started;
    let registry = registry(&mut state.host_slots, &mut state.prototypes, fresh);
    let document: *mut Document = &mut state.document;
    let policy = policy::Policy {
        fuel: 1 << 40,
        collection_slice: COLLECTION_SLICE,
        ..policy::Policy::CEILING
    };
    let metering = agent::Metering {
        policy: &policy,
        collection_headroom: 4096,
        trace: 0,
        host_stack: 0,
        collection_budget: COLLECTION_BUDGET,
    };
    let viewport = [Binding {
        name: digest::digest(b"viewport"),
        in_flight_max: 0,
        in_flight: 0,
        class: binding::Class::Snapshot,
        snapshot: 4800.0,
        scope: 0,
    }];
    let attach = agent::Attachments {
        admitted: if fresh { &viewport } else { &[] },
        print: Some((&mut state.printed, &mut state.printed_length)),
        host: Some(HostAttach {
            registry,
            context: document.cast::<c_void>(),
            call: document_call,
            trace: Some(document_trace),
            report: Some(document_report),
        }),
        ..agent::Attachments::NONE
    };
    let mut storage = agent_storage!(state.machine);
    storage.records = Some((&mut state.machine.records, RECORD_STRIDE));
    let flow = &mut state.flow;
    let transcript = (&mut state.transcript, &mut state.transcript_length);
    let syscalls = state.syscalls;
    let step = |machine: &mut Vm<'_, '_, '_, '_>| {
        // SAFETY: the table outlives the module.
        let began = unsafe { dev_micros(&*syscalls) };
        let mut transcript = transcript;
        if fresh {
            // SAFETY: the document is the fixture's own; nothing else holds
            // it while this step runs but the natives, which are not running.
            if set_up(machine, unsafe { &mut *document }).is_err() || machine.start().is_err() {
                flow.failed = true;
            }
        }
        drive(machine, flow, &mut transcript, document, syscalls);
        // What the program printed goes to the transcript in the order it
        // happened, between the fixture's own lines.
        let printed = machine.printed();
        // SAFETY: the bytes are the print sink's, which outlives this step,
        // and nothing writes it until `take_printed` below, after the last
        // read of this slice.
        let printed = unsafe { core::slice::from_raw_parts(printed.as_ptr(), printed.len()) };
        say(transcript.0, transcript.1, &[printed]);
        machine.take_printed();
        // SAFETY: as above.
        let spent = unsafe { dev_micros(&*syscalls) }.saturating_sub(began);
        flow.worst_step = flow.worst_step.max(spent);
    };
    let outcome = if fresh {
        agent::fresh(&units, storage, attach, metering, step)
            .map(|((), realm, saves)| (realm, saves))
    } else {
        let Some(realm) = state.realm else {
            return false;
        };
        let saves = state.saves;
        agent::adopt(&units, storage, attach, metering, realm, &saves, step)
            .map(|((), saves)| (realm, saves))
    };
    match outcome {
        Ok((realm, saves)) => {
            state.realm = Some(realm);
            state.saves = saves;
            state.started = true;
            true
        }
        Err(_) => false,
    }
}

type Transcript<'t> = (&'t mut [u8; TRANSCRIPT_BYTES], &'t mut usize);

/// The stage's work for this step.
///
/// The document is passed as the pointer the natives are handed too, and
/// borrowed here only between calls into the machine that could run one.
fn drive(
    machine: &mut Vm<'_, '_, '_, '_>,
    flow: &mut Flow,
    transcript: &mut Transcript<'_>,
    document: *mut Document,
    syscalls: *const SyscallTable,
) {
    if flow.failed {
        return;
    }
    // A collection that is open runs on, and nothing else happens: no
    // program code and no change to the document while it is open.
    if machine.collecting() {
        flow.collection_steps += 1;
        if machine.collection_step().is_some() {
            flow.failed = true;
        }
        if !machine.collecting() {
            // SAFETY: no native runs during a collection.
            report_deaths(machine, flow, transcript, unsafe { &mut *document });
        }
        return;
    }
    let mut out = [0u8; 20];
    match stage(flow.stage) {
        Stage::Body => match machine.resume(SLICE) {
            Progress::Running => {}
            Progress::Finished(Completion::Value(_)) => flow.next(),
            Progress::Finished(Completion::Throw(thrown)) => {
                line!(transcript, b"body threw");
                render(machine, transcript, thrown);
                flow.failed = true;
            }
            Progress::Finished(Completion::Terminated(_)) => {
                line!(transcript, b"body stopped");
                flow.failed = true;
            }
        },
        Stage::Collect(which) => {
            if !flow.begun {
                flow.begun = true;
                flow.collection_steps = 0;
                let digits = number(u64::from(which), &mut out);
                line!(transcript, b"collection ", out.get(..digits).unwrap_or(&[]));
                if !machine.start_collection() {
                    flow.failed = true;
                }
                return;
            }
            let steps = flow.collection_steps;
            let mut count = [0u8; 20];
            let length = number(u64::from(steps), &mut count);
            say(
                transcript.0,
                transcript.1,
                &[
                    b"measure collection-steps ",
                    count.get(..length).unwrap_or(&[]),
                    b"\n",
                ],
            );
            if steps < 2 {
                line!(transcript, b"collection did not span steps");
                flow.failed = true;
            }
            flow.next();
        }
        Stage::Call(which, argument) => run_call(machine, flow, transcript, which, argument),
        Stage::Measure(nodes) => {
            if !flow.begun {
                // SAFETY: no native is running.
                unsafe { (*document).cost = Cost::default() };
            }
            run_call(machine, flow, transcript, 2, nodes);
            if !flow.begun {
                // SAFETY: as above.
                report_cost(transcript, unsafe { &*document }, nodes);
            }
        }
        Stage::Spin(count) => {
            // The whole call in one step, timed around the jobs alone, so
            // the bring-up is not in it.
            run_call(machine, flow, transcript, 3, count);
            flow.fuel_before = machine.fuel();
            // SAFETY: the table outlives the module.
            flow.micros_before = unsafe { dev_micros(&*syscalls) };
            run_jobs(machine, flow, transcript);
            if !flow.begun {
                let fuel = flow.fuel_before.saturating_sub(machine.fuel());
                // SAFETY: as above.
                let micros = unsafe { dev_micros(&*syscalls) }.saturating_sub(flow.micros_before);
                let mut a = [0u8; 20];
                let mut b = [0u8; 20];
                let la = number(fuel, &mut a);
                let lb = number(micros, &mut b);
                say(
                    transcript.0,
                    transcript.1,
                    &[
                        b"measure spin fuel ",
                        a.get(..la).unwrap_or(&[]),
                        b" us ",
                        b.get(..lb).unwrap_or(&[]),
                        b"\n",
                    ],
                );
            }
        }
        Stage::Click => {
            if !flow.begun {
                flow.begun = true;
                // One synthetic click, on the node with a listener, as a
                // job: the listener runs on a later turn, never inside the
                // fixture's own code.
                // SAFETY: no native is running.
                let target = unsafe { &*document }
                    .nodes
                    .iter()
                    .position(|node| node.used && node.listener)
                    .and_then(|index| unsafe { &*document }.nodes.get(index))
                    .map(|node| node.handle);
                let delivered = target.is_some_and(|handle| {
                    machine
                        .host_object(handle)
                        .and_then(|object| dispatch_click(machine, object))
                        .is_ok_and(|count| count > 0)
                });
                if !delivered {
                    line!(transcript, b"click not delivered");
                    flow.failed = true;
                }
                return;
            }
            run_jobs(machine, flow, transcript);
        }
        Stage::CollectThenCall(which, function) => {
            if !flow.begun {
                let digits = number(u64::from(which), &mut out);
                line!(
                    transcript,
                    b"collection ",
                    out.get(..digits).unwrap_or(&[]),
                    b" with a call queued"
                );
                // Queued first, then the collection opened: the call cannot
                // run until it closes.
                run_call(machine, flow, transcript, function, 0);
                if !machine.start_collection() {
                    flow.failed = true;
                }
                return;
            }
            run_jobs(machine, flow, transcript);
        }
        Stage::Done => {}
    }
}

/// What a thrown value says, as a line: its message where it has one.
fn render(machine: &mut Vm<'_, '_, '_, '_>, transcript: &mut Transcript<'_>, thrown: Value) {
    let message = machine
        .property(thrown, b"message")
        .unwrap_or(Value::UNDEFINED);
    let shown = if message.is_undefined() {
        thrown
    } else {
        message
    };
    let mut out = [0u8; 120];
    let length = machine.text_bytes(shown, &mut out).unwrap_or(0);
    say(
        transcript.0,
        transcript.1,
        &[out.get(..length).unwrap_or(&[]), b"\n"],
    );
}

impl Flow {
    fn next(&mut self) {
        self.stage = self.stage.saturating_add(1);
        self.begun = false;
    }
}

/// Call a program function as a job, and run jobs until none is left.
fn run_call(
    machine: &mut Vm<'_, '_, '_, '_>,
    flow: &mut Flow,
    transcript: &mut Transcript<'_>,
    which: u8,
    argument: u32,
) {
    if !flow.begun {
        flow.begun = true;
        let (name, length) = function_name(which);
        let function = machine
            .property(machine.global(), name.get(..length).unwrap_or(&[]))
            .unwrap_or(Value::UNDEFINED);
        if machine
            .enqueue_call(function, Value::number(f64::from(argument)))
            .is_err()
        {
            line!(transcript, b"call refused");
            flow.failed = true;
        }
        return;
    }
    run_jobs(machine, flow, transcript);
}

fn run_jobs(machine: &mut Vm<'_, '_, '_, '_>, flow: &mut Flow, transcript: &mut Transcript<'_>) {
    match machine.run_jobs(JOB_SLICE) {
        Ok(_) if machine.pending_jobs() == 0 => flow.next(),
        Ok(_) => {}
        Err(Completion::Throw(thrown)) => {
            line!(transcript, b"job threw");
            render(machine, transcript, thrown);
            flow.failed = true;
        }
        Err(_) => {
            line!(transcript, b"job stopped");
            flow.failed = true;
        }
    }
}

/// Drain the entries that died, free their nodes, and say which they were.
/// A drained handle is stale from here on, and that is checked.
fn report_deaths(
    machine: &mut Vm<'_, '_, '_, '_>,
    flow: &mut Flow,
    transcript: &mut Transcript<'_>,
    document: &mut Document,
) {
    let mut dead = [(0u64, 0u64); HOST_CAPACITY];
    let count = machine
        .host_registry()
        .map_or(0, |registry| registry.drain_dead(&mut dead));
    say(transcript.0, transcript.1, &[b"dead:"]);
    for &(handle, token) in dead.get(..count).unwrap_or(&[]) {
        let index = usize::try_from(token).unwrap_or(usize::MAX);
        let (tag, tag_length) = match document.nodes.get(index) {
            Some(node) if node.used && node.handle == handle => (node.tag, node.tag_length),
            _ => {
                say(transcript.0, transcript.1, &[b" ?"]);
                flow.failed = true;
                continue;
            }
        };
        say(
            transcript.0,
            transcript.1,
            &[b" ", tag.get(..usize::from(tag_length)).unwrap_or(&[])],
        );
        // Free the node. Its edges went with it: nothing live had one to
        // it, or it would not have died.
        if let Some(node) = document.nodes.get_mut(index) {
            *node = DomNode::EMPTY;
        }
        flow.stale_checked += 1;
        if machine
            .host_registry()
            .is_some_and(|registry| registry.token(handle).is_err())
        {
            flow.stale_refused += 1;
        }
    }
    let live = machine
        .host_registry()
        .map_or(0, |registry| registry.in_use());
    let mut out = [0u8; 20];
    let length = number(live as u64, &mut out);
    say(
        transcript.0,
        transcript.1,
        &[b"\nlive ", out.get(..length).unwrap_or(&[]), b"\n"],
    );
}

fn report_cost(transcript: &mut Transcript<'_>, document: &Document, nodes: u32) {
    let cost = document.cost;
    let values = [
        u64::from(nodes),
        u64::from(cost.layouts),
        cost.visits,
        cost.micros,
        u64::from(cost.worst_visits),
        cost.worst_micros,
    ];
    say(transcript.0, transcript.1, &[b"measure layout"]);
    let labels: [&[u8]; 6] = [
        b" added ",
        b" layouts ",
        b" visits ",
        b" us ",
        b" worst-visits ",
        b" worst-us ",
    ];
    for (label, value) in labels.iter().zip(values.iter()) {
        let mut out = [0u8; 20];
        let length = number(*value, &mut out);
        say(
            transcript.0,
            transcript.1,
            &[label, out.get(..length).unwrap_or(&[])],
        );
    }
    say(transcript.0, transcript.1, &[b"\n"]);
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
    match state.phase {
        0 => {
            state.document.syscalls = state.syscalls;
            if !compile(state) {
                let transcript = (&mut state.transcript, &mut state.transcript_length);
                line!(transcript, b"compile failed");
                state.flow.failed = true;
                state.phase = 2;
                // SAFETY: the table is the one the loader handed this module.
                unsafe { dev_wake_self(syscalls) };
                return StepReturn::Continue;
            }
            state.phase = 1;
            // SAFETY: as above.
            unsafe { dev_wake_self(syscalls) };
            StepReturn::Continue
        }
        1 => {
            // What is said so far leaves as it is said, so a run that stalls
            // shows where.
            let length = state.transcript_length;
            if let Err(refused) = wire::push_progress(
                syscalls,
                state.report_out,
                state.transcript.get(..length).unwrap_or(&[]),
                &mut state.written,
            ) {
                return refused.into();
            }
            if !advance(state) {
                state.flow.failed = true;
            }
            if state.flow.failed || stage(state.flow.stage) == Stage::Done {
                finish(state);
                state.phase = 2;
            }
            // The run has no input to wake it: each slice asks for the next.
            // SAFETY: the table is the one the loader handed this module.
            unsafe { dev_wake_self(syscalls) };
            StepReturn::Continue
        }
        2 => {
            let length = state.transcript_length;
            match wire::push_progress(
                syscalls,
                state.report_out,
                state.transcript.get(..length).unwrap_or(&[]),
                &mut state.written,
            ) {
                Ok(true) => {}
                Ok(false) => return StepReturn::Continue,
                Err(refused) => return refused.into(),
            }
            match wire::push_exit(syscalls, state.exit_out, state.flow.failed) {
                Ok(true) => {}
                Ok(false) => return StepReturn::Continue,
                Err(refused) => return refused.into(),
            }
            state.phase = 3;
            if state.flow.failed {
                StepReturn::error(-3)
            } else {
                StepReturn::Done
            }
        }
        _ => StepReturn::Done,
    }
}

/// The closing lines: every drained handle refused as stale, and the worst
/// step.
fn finish(state: &mut State) {
    let flow = &state.flow;
    let transcript = (&mut state.transcript, &mut state.transcript_length);
    let mut a = [0u8; 20];
    let mut b = [0u8; 20];
    let la = number(u64::from(flow.stale_refused), &mut a);
    let lb = number(u64::from(flow.stale_checked), &mut b);
    line!(
        transcript,
        b"stale ",
        a.get(..la).unwrap_or(&[]),
        b" of ",
        b.get(..lb).unwrap_or(&[]),
    );
    let mut c = [0u8; 20];
    let lc = number(flow.worst_step, &mut c);
    line!(
        transcript,
        b"measure worst-step-us ",
        c.get(..lc).unwrap_or(&[])
    );
    let sizes = [
        core::mem::size_of::<host_object::Slot>() as u64,
        core::mem::size_of::<Option<HostAttach<'_>>>() as u64,
        (core::mem::size_of::<host_object::Slot>() * HOST_CAPACITY
            + core::mem::size_of::<[Value; MAX_CLASSES]>()) as u64,
    ];
    let labels: [&[u8]; 3] = [b"measure size slot ", b" attach ", b" registry "];
    for (label, value) in labels.iter().zip(sizes.iter()) {
        let mut out = [0u8; 20];
        let length = number(*value, &mut out);
        say(
            transcript.0,
            transcript.1,
            &[label, out.get(..length).unwrap_or(&[])],
        );
    }
    say(transcript.0, transcript.1, &[b"\n"]);
    if state.flow.failed {
        line!(transcript, b"failed");
    } else {
        line!(transcript, b"phasor-dom-probe: done");
    }
}

fluxor_rt::wasm_entry!();
