# Host Objects

Source: `modules/common/host_object.rs`, `modules/common/vm/host_objects.rs`,
`modules/common/binding.rs` (snapshot records), the spike
`modules/fixtures/phasor_dom_probe`, and its lane `tests/e2e/host_objects.sh`.
The spike is commit `c9ad9a9`.

This document defines how an embedder that holds state of its own — a
document's nodes, say — hands a program objects that stand for it, and
reports Experiment B (Prism `rfc_architecture.md` §6, backlog S1.5): whether
DOM-style host objects, with identity, collector tracing and forced layout,
fit the engine's step model, and on which tiers.

Everything here is opt-in, and caller storage like every other table the
engine borrows. A module that attaches no registry carries no registry and
no state for one; what every build carries is the code, measured in §7.

## 1. Natives an embedder supplies

Native ids are a closed table compiled into the engine, plus bindings from
`native::BINDING_BASE` (1024). An embedder adds its own from
`native::HOST_BASE` (`0x4000_0000`) up: every such id is dispatched to the
`HostFn` the embedder attached, less the base, with the embedder's context,
the machine, the receiver and the arguments.

The function is handed in by value on every bring-up (`agent::Attachments::host`,
or `Vm::attach_host`), as the in-place compiler is. No table of function
addresses exists anywhere in an image, so a module that loads without
relocations — every PIC target, and wasm, where a function value is a table
index — can attach one. Prototypes are built with `Vm::host_class` from the
same by-value `realm::Entry` rows the intrinsics use; `Entry::Accessor` adds a
getter and setter pair.

A host native runs inside one instruction, on the host's stack, with the
program paused. It may allocate, read and write properties, and open, wrap
and hold registry entries. It must not run program code: an event reaches a
listener through `Vm::enqueue_call`, as a job on a later turn.

## 2. The registry and identity

A host object is an ordinary, extensible object whose internal kind is
`host`. Its cell holds a registry index and generation; the registry entry
(24 bytes) holds the embedder's opaque token, the object while it has one,
its class, and its state. A packed handle is the index above a generation
that is never zero, so no handle packs to zero.

- `Registry::open(class, token)` opens an entry and answers its handle.
- `Vm::host_object(handle)` answers the entry's object, making it if it has
  none. **The same handle answers the same object for as long as that object
  lives.**
- `Vm::host_handle` and `Vm::host_token` go the other way, and refuse an
  object whose entry was released, or a copy of the bits on another object.
- `Vm::host_value` and `Vm::set_host_value` read and write one value the
  object carries for the embedder (the spike keeps its listener there). It is
  traced as the object's own, so it lives exactly as long as the object.

## 3. Reachability, tracing and death

An entry is alive while any of these holds:

1. the embedder holds it (`Registry::hold`), which makes it a root;
2. its object is reachable from the program;
3. a live entry reaches it by one of the embedder's edges.

The embedder states its edges through a `TraceFn`: given an entry's token,
it lists the handles that entry keeps alive (the spike: its parent, then its
children). It reads the embedder's state and changes nothing.

**How children are found during an incremental collection.** Marking runs in
slices, as before (`collection.md` §2). When the heap's grey cells drain, the
machine walks the registry before it lets compaction begin: every live entry
that is held, reached by an edge, or whose object the heap marked has its
edges followed, once per collection; every entry they reach is marked reached
and its object shaded. If anything was shaded, marking resumes from it, and
the walk runs again when it next drains. Once a walk shades nothing, every
live entry nothing reached is marked dead, its object goes with the rest of
the garbage, and compaction begins.

There is still no write barrier. The program is paused while a collection is
open, across as many module steps as it spans, and the same rule binds the
embedder: no entry is opened, held or released, and no edge changes, while
`Vm::collecting()` answers true. An embedder that changes its state only in
its natives, or between steps when no collection is open, keeps the rule
without doing anything. The walk is the live entries and their edges once
each, plus one scan of the table per pass; it is charged to fuel.

**Death.** `Registry::drain_dead` hands the embedder each dead entry as
`(handle, token)` and frees it; the handle is stale from then on. An entry
can only die with everything that reaches it, so a dead node never has a
live parent or child, and the embedder frees it without fixing up anything
live.

**What the rules buy.** A wrapper reachable only through the document
survives, with whatever the program put on it, because the document reaches
it. A detached subtree the program still holds survives whole, because its
root's object is marked and the edges reach the rest. A detached subtree the
program dropped dies whole. These are the browser's semantics for wrapper
lifetime, without weak references (`WeakRef` and `WeakMap` are still strong)
and without finalizers.

## 4. The snapshot record

A snapshot binding was one number. It can now also carry a record: bytes the
host commits (`Vm::commit_snapshot_record`) into a region of its own storage,
and a program copies out by calling the binding with a byte view it owns:

```js
const view = new Uint8Array(4);
const length = viewport(view);   // the record's length; view holds its bytes
viewport();                      // the number, as before
```

**Bound: 256 bytes per record** (`binding::SNAPSHOT_RECORD_MAX`), plus a
two-byte length per region. The host chooses the region size, up to that
bound, per deployment (`agent::Storage::records`). A read allocates nothing,
copies at most the view's length, and leaves the program holding nothing
that reaches the host's storage. A record that does not fit its region is
refused whole, not cut. This is the "snapshot" binding form of Prism's D20
rule 6, and it is the shape of Prism's model contract (state copied into a
fixed store at a commit).

A host in the same module commits a record directly. An adapter elsewhere in
the graph supplies one to the isolate instead: the snapshot members of an
interface the deployment declares (`declare`) take their number and record
from frames on the isolate's `snapshot_in`, which the isolate commits only
between turns (`docs/reference/capability-register.md`, "Declared
interfaces"). That is the form Prism's model host uses, with no host object
and nothing resident.

## 5. The spike

`phasor_dom_probe` compiles a program and runs it on `agent::fresh` and
`agent::adopt`, the bring-up the isolate uses: the machine is rebuilt every
module step, and the registry and document live in the fixture's state between
steps. The document is a toy: each element is one 16 px line in document
order, a block is as tall as its lines and as wide as its widest line, and a
byte of text is 8 px. It exposes `document.createElement`, `document.body`,
`appendChild`, `textContent` (get and set), `getBoundingClientRect` (forced
layout: the tree is laid out inside the native if it is dirty), `firstChild`,
`lastChild`, `parentNode`, `tagName`, `removeChild`, `insertBefore` (and
`appendChild` of an attached node, which moves it), `addEventListener` and
`removeEventListener`, and `click()`.

The fixture opens six collections, each spread over some 110 to 130 module
steps (one 512-unit slice per step), calls program functions between them,
and dispatches clicks as jobs. The lane compares every line but the `measure`
ones exactly:

```
b 0,32,16,16
b again 0,32,16,16          (no layout: nothing changed)
b moved 0,48,16,16          (a gained a child: forced layout moved b)
a 0,16,80,32
body 0,0,80,64
identity true true true true
layouts 2
detached 0,0,0,0
viewport 2 80x60 4800       (snapshot record and number)
collection 1
dead: lost1 lost2 lost3     (dropped, never attached)
live 7
phase2 p kept held true     (expando on a node reachable only via the tree)
collection 2
dead: div i                 (detached subtree, held, then dropped)
live 5
click click true kept       (listener reachable only via the tree)
phase3 kept 0,48,16,16
collection 3
dead:
live 5
removed true true true      (removeChild answers the child and detaches it)
listener first              (several listeners, in the order added;
listener second              a duplicate is ignored, a removed one not called)
reported boom               (a listener that throws is reported...
listener after boom          ...and the next one still runs)
collection 4
dead: gone                  (the removed child, at the next collection)
live 10                     (WeakRef and WeakMap targets held: strong)
collection 5 with a call queued
dead:
live 10
move true true true         (the move ran after the collection closed)
collection 6
dead:
live 10
phase6 m moved true weak    (the moved subtree, and the WeakRef's target)
stale 6 of 6                (every drained handle refused afterwards)
phasor-dom-probe: done
```

## 6. Measurements

Measured on a Raspberry Pi 5 (Cortex-A76, linux), fixture as above.

| What | Measured |
|---|---|
| Identity across a collection | Holds: the same object, its properties and its listener survive with no program reference, reached through the document |
| Tracing and death without a barrier | Hold: every dropped node reported dead (5 of 5), none live reported, collections spanning 107–125 steps |
| Bytecode instruction | 21.2 ns (200,000-iteration loop: 3,400,015 fuel in 72.1 ms) |
| Forced layout, 21 nodes | worst 1 µs; 1,344 visits in 16 µs over 64 layouts |
| Forced layout, 70 nodes | worst 1 µs; 4,480 visits in 31 µs |
| Forced layout, 247 nodes | worst 2 µs; 15,808 visits in 84 µs, about 5.3 ns a node |
| Registry entry | 24 bytes |
| Attachment in the machine | 48 bytes on aarch64 |

**The toy's layout is not a layout's cost.** At 5 ns a node it is a quarter
of an instruction, so 247 nodes cost about a hundred instructions, far inside
`SLICE` (4,096, or 256 on the small profile). A real block-and-inline layout
with text shaping costs orders of magnitude more per node. What the spike
does establish is the shape: **a forced layout is work proportional to the
attached tree, run inside one instruction, which the slice cannot interrupt.**
It is bounded only by the size of the tree the embedder admits. The spike
charges one fuel unit a node visited (`Vm::charge`), which also shortens the
slice, so the step yields sooner after a costly read. But the read itself is
not divisible.

The forced layout was not timed on the RP2350. The fixture's state (a
512 KiB arena and an in-module compiler) does not fit a Pico; a cut-down
variant would be needed. The isolate's sizes on the RP2350 profile are
measured in §7.

## 7. What each isolate gains

Measured from `phasor_isolate` built at HEAD (`145823a`) and with this
change, `.text` plus `.rodata`. The isolate attaches no registry, so this is
what every build pays for the seam existing:

| Build | rp2350 (thumbv8m) | bcm2712 (aarch64) | wasm32 (fmod) |
|---|---|---|---|
| `phasor_isolate` | +1,008 B (509,336 → 510,344) | +2,232 B | +4,337 B |
| `phasor_isolate-embedded` | +1,008 B | +1,968 B | +4,337 B |
| `phasor_isolate-embedded_lean` | +1,176 B | +1,984 B | +4,424 B |

**State: none.** The isolate's `State` gains no field, and its saves are
unchanged: the registry, the prototypes and the snapshot regions are storage
only a deployment that admits them declares. On the host stack, while a step
runs, the machine carries one more `Option<HostAttach>` (48 bytes on aarch64,
measured; 24 bytes on the M33 by its layout of two slices, a context and two
function pointers) and the binding table one more slice and stride (12 bytes
on the M33).

An isolate that admitted host objects would add, in state: 24 bytes an entry
(`Slot`, the same on both targets), eight class prototypes (128 bytes), and
`SNAPSHOT_RECORD_HEADER` plus the record size for each snapshot binding that
carries one. A 64-entry registry is 1,664 bytes, inside the Pico 2 W's
5.6 KiB of state slack; the spike's 256-entry one is 6,272 bytes (measured),
which is not. The embedder's own state (its node table) is on top.

## 8. Recommendation

**The synchronous host-object form fits the step model, and can be a bounded
capability. It is not a form every tier shares.**

It fits: identity is a registry index and generation, the collector follows
the embedder's edges at the end of marking with no barrier, deaths are
reported through a drained list, and all of it works with a collection open
across many steps. Nothing in it needs a pointer in an image, so it builds
for the RP2350, bcm2712 and wasm alike.

It is bounded only conditionally. The registry is fixed caller storage, and
the trace walk is linear in it. But a forced read (`getBoundingClientRect`, or
anything else that answers from derived state) does work proportional to the
embedder's state inside one instruction, so its bound is the embedder's: the
node capacity times the per-node cost of its layout. A profile can state
that number, and on a part with a 256-instruction slice it will be the
largest single step in the system.

So:

- **`script` with host objects**, on a profile that admits it: the
  deployment states the registry size and the layout's worst case (nodes ×
  measured cost a node), and the profile admits it only where that worst
  case fits its step deadline. This is a browser-class tier, and a panel
  profile can admit a small one if its numbers fit.
- **Every tier shares only** the async form (a promise, a bounded channel, at
  most the records in flight) and the snapshot form (a number, or a record of
  at most 256 bytes, copied at a commit). Neither runs embedder work inside an
  instruction, and both have bounds a profile can state before it runs.

Prism's T1.13.6 note stands as written: the snapshot form is the model
contract, the async form is bounded messages, and D4's resident host objects
belong to the browser-class tier's own contract, admitted by its `script`
capability. Experiment B adds the condition under which a smaller profile may
admit them too: a stated node capacity and a measured per-node layout cost.

## 9. Finished since

What §8 listed as not yet done (Prism's P-3):

- **Several listeners.** The machine keeps an embedder's list in an object's
  host value (`Vm::list_append`, `list_remove`, `list_matching`): entries in
  the order they were added, each a plain object, so the list lives exactly
  as long as the object and the collector traces it as it traces any
  property. Adding the same listener under the same type twice keeps one, as
  `addEventListener` does. Delivery reads the list before any listener runs,
  so one added or removed during an event changes the next delivery.
- **Removing and moving a node.** Both are edge changes in the embedder's own
  tree, and no edge changes while a collection is open, because no program
  code runs while one is: a collection either finishes inside the call that
  began it or is finished first, at the start of the next step, before any
  job (`run_jobs`, the isolate's `advance`). A native, which runs only from
  program code, therefore never changes an edge the collector is walking,
  and no write barrier is needed. What an embedder must not do is change its
  tree from outside program code while a collection is open; the fixture's
  `CollectThenCall` stage queues a move as a collection opens, and the move
  runs after it closes.
- **A listener that throws.** `enqueue_call` queues a task job
  (`JobKind::Task`): a throw ends that job only and goes to the embedder's
  `HostAttach::report`, and the jobs after it still run -- HTML's "report the
  exception". A host prints it in order with the program's output
  (`Vm::print_bytes`).
- **Weak references are strong.** `WeakRef`, `WeakMap` and `WeakSet` hold
  their targets as ordinary references, host objects included:
  `deref()` always answers the target, and a weak-map key keeps its entry
  and its host object alive (`live 10` above). `FinalizationRegistry` is not
  provided. A profile states this as the contract rather than promising
  weakness the collector does not implement.

One rule the language sets, which a test of reachability has to respect: a
closure's environment holds every binding of the function that made it, so a
node a function made is reachable for as long as any closure that function
made is. The fixture removes its child in a function that makes none.

Not measured: the probe's forced layout on the RP2350. The fixture holds a
256-entry registry and the whole front end in its state, which a Pico's
arena does not; a cut-down fixture would be needed for that number.
