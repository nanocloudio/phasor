# Fmod Catalogue

Every executable part of Phasor is an fmod. This page is the register of them:
what is built, what each one owns, what crosses its ports, and what each one
takes as a parameter. Names are ecosystem-unique. Port frames are bounded
binary records with explicit lengths and checked offsets.

## Engine fmods

| Fmod | Kind | Inputs | Outputs | Owns |
|---|---|---|---|---|
| `phasor_compile` | Transformer | `source_in` | `image_out`, `diagnostic`, `exit` | Lexing, parsing, early errors, bytecode emission, verification, image serialisation. The `goal` parameter says whether the source is a script or a module |
| `phasor_link` | Transformer | `unit_in` | `closure_out`, `exit` | Module closure: admitting each image, resolving every specifier and imported name, ordering the closure, writing the container |
| `phasor_isolate` | EventHandler | `image_in`, `completion_in`, `control_in`, `snapshot_in` | `result_out`, `call_out`, `diagnostic`, `exit` | Realm, machine, objects, heap, collection, jobs, promises, pending calls, module evaluation. The `grants` parameter states the capabilities this deployment admits, one binding each after the general `host` call; resources providers opened for the task are held here, so a granted member answering with a handle has somewhere for it to live. With `surface` set it is also the host a small part has instead of a shell: each granted interface becomes a global namespace (`clock`, `entropy`, …) holding its granted members, `print` is installed and its lines go to the kernel log as `[js]`, and the task runs while a call is in flight, as an event loop does. With an entropy grant it draws a seed from it before the program runs and installs `crypto.getRandomValues` and `Math.random` over a ChaCha20 generator keyed with it. The `image` parameter carries a compiled image in the graph's config for a part with no compiler on it, and then `image_in` and `result_out` need not be wired; an outcome nothing reads is logged. The `declare` parameter admits interfaces the register has no entry for (an embedder's), and the value of each declared snapshot member arrives on `snapshot_in`, taken only between turns. Drain-capable: asked to drain, the task ends as a cancel ends it and the module steps Done |
| `phasor_host_router` | Protocol | `call_in`, `reply_in`, `reply_in_b` | `completion_out`, `request_out`, `request_out_b` | Binding admission, routing, correlation, bounded in-flight table. A binding is an index the isolate admitted; an adapter knows its operations by method number, and this is where one becomes the other. The `interface` parameter names what the adapters behind it serve, one per leg in order -- the first on `request_out`/`reply_in`, the second on `request_out_b`/`reply_in_b` -- and `grants` states the same list the isolate was given, in the same order; a call on an interface no wired leg serves is refused here, because nothing behind it could answer. The `declare` parameter, the same table the isolate is given, maps the members of interfaces the register has no entry for |
| `phasor_cli` | Cli | `result_in`, `diagnostic_in`, `runtime_in` | `stdout`, `stderr`, `exit` | Human framing: the only place that turns a diagnostic's numbers into words |
| `phasor_time` | Adapter | `request_in`, `time_in` | `reply_out` | A time observation from the `source` its parameter names — monotonic milliseconds or microseconds, Unix milliseconds, or `frame`: the last FMP `clock.time` (u64 µs) received on `time_in`, 0 before the first — under the `quota` it sets. Also serves waiting: a `sleep` call is held until its delay has passed, which is what a timer is built on; under `frame` it completes only when a received time reaches its deadline, never from wall time |
| `phasor_entropy` | Adapter | `request_in` | `reply_out` | A random number from the platform's own source, 32 or 53 bits wide as the `width` parameter says, under a `quota` |
| `phasor_store` | Adapter | `request_in` | `reply_out` | An object store: keys and values a program put there and nothing else. Holds no bytes itself — one granted call becomes one operation on Fluxor's `storage.object` and `storage.namespace`, under the key prefix its `namespace` parameter names. Answers with bytes behind the frame, and with handles for `open`, under a call `quota` |
| `phasor_fs` | Adapter | `request_in` | `reply_out` | Files under the directory the graph runs in, and nothing above it: an absolute name or one that climbs is refused before anything is opened. Reading and writing are separate bindings, and `writable` gates writing in the adapter itself, which is what lets a read-only target serve the read members alone. Declares the Fluxor `fs` contract in its manifest |
| `phasor_net` | Adapter | `request_in`, `net_in` | `reply_out`, `net_out` | A TCP connection to the authority `connect` names, `host:port`, admitted by the `origins` allow-list and written into the connect record for the stack to resolve; `connect()` naming nothing goes to the graph's `authority`. Answers with a handle, carries bytes both ways behind the frame, and holds a read until the connection has some. Speaks Fluxor's stream protocol, to the socket or to `tls`, under a call `quota` |
| `phasor_http` | Adapter | `request_in`, `response_in`, `plain_in` | `reply_out`, `publish_out`, `plain_out` | One request against the authority `send` names, admitted by the `origins` allow-list and written as the `host` field of an exchange request for the open provider behind either leg to dial, each leg answering on an input of its own; the scheme picks the leg, `https` to `publish_out` and `http` to `plain_out`. Answered with a handle over the response: the status, the header block, and the body read through that handle. The protocol is the provider's — framing, chunked decoding, and a connection's lifetime never reach this module or the program. Under a call `quota` |
| `phasor_ws` | Adapter | `request_in`, `event_in`, `frames_in` | `reply_out`, `open_out`, `frames_out` | A WebSocket over the origin its `authority` parameter names: `open` takes the resource and not the host. The upgrade, the accept it verifies, the masking and the frame codec are the provider's; messages cross as `WsFrame`, so which link a message arrived on and whether it was text or binary are read from the contract |
| `phasor_surface` | Transformer | | `source_out` | The standard surface as source: written once, then a hang-up. A host that runs scripts reads it here instead of carrying it, so the surface grows to this module's room rather than the host's |
| `phasor_eval` | Transformer | `source_in` | `result_out`, `exit` | The bounded expression evaluator, kept as the smallest end-to-end path |
| `phasor_shell` | Cli | `args`, `stdin`, `surface_in`, `clock_reply`, `entropy_reply`, `store_reply`, `fs_reply`, `net_reply`, `http_reply`, `ws_reply` | `stdout`, `exit`, `clock_call`, `entropy_call`, `store_call`, `fs_call`, `net_call`, `http_call`, `ws_call` | The shell: a script, `-e`, or a REPL over one realm, each input a bounded task. It reads the standard surface from `surface_in` and compiles it ahead of the program, or leaves it out under `--bare`. A `--grant` admits one of the interfaces its graph wires to the adapters, each as a namespace of members, and `--steps` sets the fuel. Installed as the `phasor` applet from `packaging/applet/phasor/` |

A source stream ending in a hang-up is one source; an image stream ending in a
hang-up is one image. Nothing carries a length prefix it could lie about, and
an image is content-addressed, so what runs is the bytes that arrived.

`phasor_compile` and `phasor_isolate` are separable: the two halves of
`examples/split` run in different processes with the image passing between them.

## Adapter and fixture fmods

| Fmod | Purpose | Shipping rule |
|---|---|---|
| `phasor_fault_host` | Answers a router's calls the way its `mode` parameter says: with a `value`, a denial, an unavailable provider, or silence, after a `grace` | Fixture only |
| `phasor_snapshot_feed` | Sends `binding::SnapshotFrame`s for one member (`name`), one per value in `values`, `every_ms` milliseconds apart, each with the record `<record><value>`, then completes: an embedder's model host, for the isolate's `snapshot_in` | Fixture only |
| `phasor_clock_feed` | Sends the `times` its parameter lists (µs) as FMP `clock.time` messages on `clock_out`, `every_ms` milliseconds apart, then completes: a fed clock for `phasor_time`'s `source: frame` | Fixture only |
| `phasor_expect` | States a program as `source` and the answer it must produce as `expect` (or a `shape` such as `digits`); feeds the one to `phasor_compile` and completes only when the isolate's result was the other, which is how a self-contained WebAssembly bundle holds a capability round trip without a standard input or output. When the program is a module, its image comes back on `image_in` and leaves on `record_out` as the one linker record `phasor_link` needs, under the `specifier` parameter's name | Fixture only |
| `phasor_test262` | Tokenizes and parses a batch of Test262 cases on the graph and reports per-area evidence | Fixture only |
| `phasor_run262` | Compiles and runs a batch of Test262 cases behind the harness and answers one verdict per case | Fixture only |
| `phasor_lex_probe`, `phasor_parse_probe`, `phasor_compile_probe`, `phasor_bytecode_probe` | Front-end assertions | Fixture only |
| `phasor_value_probe`, `phasor_string_probe`, `phasor_object_probe`, `phasor_gc_probe` | Value, string, object, and collection assertions | Fixture only |
| `phasor_vm_probe`, `phasor_error_probe`, `phasor_promise_probe`, `phasor_control_probe` | Machine, unwinding, job, and budget assertions | Fixture only |
| `phasor_binding_probe`, `phasor_module_probe`, `phasor_replay_probe`, `phasor_invariant_probe` | Capability, module, replay, and invariant assertions | Fixture only |
| `phasor_conformance_probe`, `phasor_eval_probe` | Vector and expression-evaluator assertions | Fixture only |

Every probe reports a count and an exit status, and a graph gate asserts the
exact text. A fixture never ships in a production bundle.

## Frame contracts

| Frame | Producer -> consumer | Fields |
|---|---|---|
| Source | provider -> `phasor_compile` | the source bytes, ended by a hang-up |
| Unit image | `phasor_compile` -> `phasor_isolate` | magic, format digest, feature digest, header, functions, constants, code, exception regions, safe points, imports, exports |
| Module record | provider -> `phasor_link` | a specifier and an image, each with its length in front |
| Linked closure | `phasor_link` -> `phasor_isolate` | magic, format digest, feature digest, a digest of the payload, and every module's specifier and image in evaluation order |
| `Diagnostic` | any phase -> `phasor_cli` | code, severity, span, and up to four arguments — 32 bytes, and never text |
| `CallRecord` | `phasor_isolate` -> `phasor_host_router` -> adapter | request id, binding index, trace context, payload digest and length — 56 bytes, with the payload's own bytes following it |
| `CompletionRecord` | adapter -> `phasor_host_router` -> `phasor_isolate` | request id, disposition, typed cause, trace context, and the answer: nothing, a number, bytes, or a resource handle — 32 bytes, with any bytes following it |
| Result | `phasor_isolate` -> caller | the result's text, or `rejected: <cause>` |

A call record carries no address, no credential, no pointer, and no display
text. The caller's identity is which port the record arrived on. A completion
must carry back the trace the call went out under: the isolate refuses one that
does not match, and the router refuses to route it.

## Ceilings

Every fmod's work is bounded per step and its state carries the rest.

| Fmod | Bounded by |
|---|---|
| `phasor_compile` | source bytes staged per step, syntax nodes, constants, code bytes |
| `phasor_link` | modules in a closure, bytes of stream and closure |
| `phasor_isolate` | `steps` a program may run and `call_wait_ms`, the milliseconds a task may wait on unanswered calls with nothing else to do before they time out, both parameters clamped to the compiled-in ceiling; instructions per slice, jobs per slice, collection slice, calls in flight, bindings admitted, resources held open at once, and bytes of payload behind the calls of one step or one answer, all compiled in, in one of two storage profiles the silicon selects: an application-class target takes the arena and tables a deployed program needs, RP2350 takes ones that share its 240 KiB module-state arena, and the `embedded` variant selects the latter on any silicon; on RP2350 that profile also bounds the host stack the engine's recursions may spend, which is what lets the module declare its stack. The `lean` variant leaves `JSON` and `RegExp` out, and `embedded_lean` is both, the one an RP graph can admit and refuses an image that carries a regular expression literal when it is admitted. The language, the bytecode format and the feature digest are the same in every build, so one image is admitted by all of them |
| `phasor_host_router` | legs, calls in flight, frames staged per output, bytes of payload behind one frame, in a smaller profile on RP2350 |
| `phasor_fault_host`, `phasor_time`, `phasor_entropy`, `phasor_clock_feed` | replies staged, and the quota an adapter was given |
| `phasor_cli` | bytes of result and of rendered text |
| `phasor_store` | entries held open at once, bytes per key and per value across the seam, calls answered |
| `phasor_fs` | files open at once, bytes per read, name length, calls answered |
| `phasor_net` | connections open at once, bytes per send and per read, reads held, calls answered |
| `phasor_http` | requests in flight, bytes of head and of body staged, calls answered |
| `phasor_ws` | links open at once, bytes per message, frames staged per output, calls answered |
| `phasor_shell` | `--steps` a program may run, clamped to the ceiling; instructions per slice, jobs per slice, collection slice, calls in flight, units a session may make, and what `print` may write between steps, all compiled in |

No step loops until a variable-sized input is exhausted. The isolate rebuilds
its machine over its own storage on each step, which is what lets a task that
is waiting on an answer survive between steps without holding the scheduler.

## Port and backpressure rules

- A whole record is reassembled before it is interpreted; a partial record is
  not a record.
- An image is invisible until it verifies. An image that does not verify is
  refused, and so is one that asks for a construct this build does not run.
- A call is taken only when there is room to answer it, which is what keeps an
  answer from being dropped for want of space.
- The router never drops or silently reorders a completion. A call it cannot
  admit or forward is answered immediately with the reason.
- A call that cannot be answered is not left open: a provider that never
  answers is timed out by the isolate, and a graph that wired no call port has
  its calls refused as unavailable.

## Ports the isolate deliberately does not have

The isolate has no `task` inbox and no `lifecycle` outbox. One image is one
task, and the evidence a run leaves is its result and its exit status.
