# Capability Register

Source: `modules/common/binding.rs`, `modules/common/capability.rs`.

Every capability a program can reach is listed here. An interface is granted
as a whole and admitted a member at a time, so a deployment gives reading
without writing by granting one binding and not the other.

## How a capability is named

A binding's identity is the digest of `<interface>#<member>`, where the
interface is the specifier **including its scheme**. The interface follows the
[WebAssembly System Interface](https://github.com/WebAssembly/WASI) where an
interface for the thing exists, so an adapter written to it means something
outside this project and a schema has a published definition to be the digest
of. Where no such interface exists the name carries the `phasor:` prefix and
is this project's own.

The scheme is part of the identity and not decoration: `wasi:sockets/tcp` is
the published interface, and a `phasor:sockets/tcp` would be this project's
own, and they are not the same capability. The whole of the name is therefore
`digest("wasi:sockets/tcp#connect")`, and both ends compute it with one
function, `capability::name_of`: two implementations of one name are two
names.

An image is not itself a capability. It arrives with the graph -- on a board
in the bundle's program section, under the slot's digest and, where the
firmware has a slot root, its signature -- so the authority that admits the
modules admits the program too, and a grant over the same bytes would be a
second authority over one decision. What the isolate adds is its own
admission: the image's format and feature digests and the verifier.

An image states what it requires through an import carrying a scheme, and the
deployment checks each requirement against what it granted before anything
runs. A capability that was not granted is `binding-not-granted` at admission,
never `undefined` at the call.

One that *was* granted resolves: the import names the binding that serves it,
so the program calls what it required. The table the gate checks against and
the table an image's imports resolve against are one table, which is what
makes those two sentences describe the same thing. Admitting an image for a
capability it could not then reach would answer the requirement with the very
`undefined` the check exists to prevent.

### The grammar

```text
interface := scheme ":" path
scheme    := [a-z] [a-z0-9-]*
path      := [a-z0-9] [a-z0-9/._@-]*
member    := [A-Za-z] [A-Za-z0-9]*
```

The interface is the whole of that production, scheme included, which is what
the digest covers. A member is at most 32 bytes.

A specifier carrying a scheme is a capability, whatever the scheme is: that is
the shape rather than a list, so no scheme is privileged and `wasi:` is read
like any other. A module specifier is a relative path or a bare name and
carries none.

The separator cannot appear in either part, which is what makes the joined
name injective. Without that rule `("a#b", "c")` and `("a", "b#c")` would be
one name for two capabilities.

Anything the grammar does not admit refuses the image. So does a name too long
to hold, an import too long to read, and more requirements than the reader was
given room for. None of them yields a shorter list of requirements, because a
shorter list is always the more permissive one, and the image that could not
be checked is exactly the one that would be admitted by it.

### What a deployment grants

The shell takes its grants from `--grant`, and names each interface by a short
namespace a program calls it through. A graph running the isolate states them
instead, because granting is the deployment's act:

```yaml
modules:
  - name: phasor_isolate
    params:
      grants: "phasor:store/keyvalue#read, wasi:clocks/wall-clock#now"
```

`examples/split/run.yaml` and `examples/split/run-granted.yaml` differ only in
that line, which is what lets one image be admitted by the second and refused
by the first.

Being admitted is not yet being served. A grant makes the isolate admit a
binding, numbered by its position in that list, with the general `host` call
first; an adapter knows its operations by method number instead, which is the
column below. `phasor_host_router` is where the one becomes the other, so a
graph tells it the interface the adapter behind it serves and the same grant
list, in the same order:

```yaml
  - name: phasor_host_router
    params:
      interface: phasor:store/keyvalue
      grants: "phasor:store/keyvalue#write, phasor:store/keyvalue#read"
```

A call on any binding that list does not name is refused at the router rather
than forwarded, because nothing behind it could answer. A graph that states no
grants there routes the general `host` call alone, which is what every
composition in `examples/capabilities/` but `store.yaml` does.
`tests/e2e/closure.sh` runs one closure against a graph that serves the
grant and against one that does not.

An interface name may be up to 64 bytes. A versioned WASI name reaches half of
that exactly -- `wasi:http/outgoing-handler@0.2.0` is thirty-two characters --
and a bound that a real name sits on is one that refuses the next name for no
reason anybody chose.

## The interfaces

| Interface | Member | Method | Class | Adapter | What it grants |
|---|---|---|---|---|---|
| `wasi:clocks/wall-clock` | `now` | 0 | snapshot | `phasor_time` | The time, in milliseconds, as of the task boundary |
| | `sleep` | 1 | async | | Being told later, which is what a timer is built on |
| `wasi:random/random` | `random` | 0 | async | `phasor_entropy` | A number the platform's own source produced |
| `wasi:filesystem/types` | `read` | 0 | async | `phasor_fs` | The bytes of a file under the root |
| | `write` | 1 | async | | Bytes into a file under the root, created if absent |
| | `open` | 4 | async | | A handle over a file under the root |
| | `readAt` | 5 | async | | Bytes through a handle, continuing where it left off |
| | `close` | 6 | async | | Releasing a handle |
| | `size` | 7 | async | | A file's length in bytes |
| `phasor:store/keyvalue` | `read` | 0 | async | `phasor_store` | The bytes held under a key |
| | `write` | 1 | async | | Bytes under a key |
| | `list` | 2 | async | | The keys this program holds, NUL-separated |
| | `delete` | 3 | async | | Removing a key |
| | `open` | 4 | async | | A handle over an entry |
| | `readAt` | 5 | async | | Bytes through a handle, continuing where it left off |
| `wasi:http/outgoing-handler` | `send` | 0 | async | `phasor_http` | A request performed against the authority it names, under the `origins` policy, answered with a handle over the response |
| | `status` | 1 | async | | The response's status, once there is one |
| | `headers` | 2 | async | | The response's header block |
| | `read` | 3 | async | | Bytes of the body through the handle; nothing when it is whole |
| | `close` | 4 | async | | Releasing the response |
| | `origins` | 5 | async | | The authorities the deployment granted, comma-separated; empty when it granted them all |
| `wasi:sockets/tcp` | `connect` | 0 | async | `phasor_net` | A handle over a connection to the authority it names, under the `origins` policy, or to the graph's when it names none |
| | `send` | 1 | async | | Bytes onto a connection |
| | `receive` | 2 | async | | Bytes off a connection, up to a length |
| | `close` | 3 | async | | Ending a connection |
| | `endpoint` | 4 | async | | The authority the last connection was opened to; the graph's before any was |
| `phasor:net/websocket` | `open` | 0 | async | `phasor_ws` | A handle over a WebSocket to a resource on the wired origin |
| | `send` | 1 | async | | One message, as text or as binary |
| | `receive` | 2 | async | | The next message, led by its opcode; a close opcode when there will be no more |
| | `close` | 3 | async | | Ending a link |
| | `origin` | 4 | async | | What the deployment called the origin it wired |

`phasor:net/websocket` carries no WASI name because WASI has none for it. The
protocol itself is not here at all: the upgrade, the accept it verifies, the
masking and the frame codec belong to the provider a deployment wires, which
is where one implementation serves every consumer on the platform instead of
a second one in JavaScript spending the program's own fuel on the SHA-1 of
every handshake. A message crosses led by its WebSocket opcode, so text and
binary stay distinguishable and a reader learns that a link has ended in the
same answer it was waiting on.

The shell names each interface by a short namespace a program calls it
through: `clock`, `entropy`, `fs`, `store`, `net`, `http`, `websocket`. That
name is the JavaScript surface and has nothing to do with admission; the
identifier above is what the deployment grants and what the digest covers.

## How each class is served

**Snapshot.** The host supplies the value at the task boundary, before any of
the program runs, and reading it is local. That is what lets a clock be a
capability and still answer at once, with no channel round trip inside a
synchronous language operation.

Where the value comes from depends on the host. The shell fetches a clock's
`now` itself, with a call, before each input it runs. The isolate takes the
value of a snapshot member of a declared interface (below) from an adapter
across the graph, on its `snapshot_in` port: the adapter sends a frame
whenever its state changes, and the isolate takes what has arrived only
between turns -- before the body runs, and whenever the body is done and no
reaction is queued. A value therefore never changes while a turn runs, and a
turn reads the last one sent before it began. The frame is
`binding::SnapshotFrame`:

```text
name    [0..32]   the binding's name: capability::name_of(interface, member)
value   [32..40]  the number the member reads as, an f64's bits, LE
length  [40..42]  the record's length, u16 LE, at most 256
record  then      that many bytes
```

A program reads the number with `member()` and copies the record out with
`member(view)`, which answers its length. Records are held per binding index;
the embedded profile holds them for `host` and the first three grants only
(1 KiB), so a deployment lists its snapshot grants first, and a snapshot
granted later reads its number with an empty record. The register's own
snapshot member, `wasi:clocks/wall-clock#now`, stays a call in the isolate:
it supplies no value for it.

Whether the transport underneath is encrypted is the deployment's to say and
no part of the interface: a graph that puts Fluxor's `tls` between the adapter
and the socket changes neither the binding nor the façade, and a program
cannot tell which graph it is running in. `examples/net/https.yaml` is that
graph, and what it will trust is stated there rather than anywhere a program
can reach.

The store is not here. `phasor_store` holds no keys and no bytes: it turns a
granted call into one operation on Fluxor's `storage.object` and
`storage.namespace` contracts and answers with what came back. Which provider
serves those is the deployment's to wire -- the local versioned store, the
browser's OPFS, Fluxor's `fs_object` (files over the `fs` contract, which is
how a Pi 5 or a Pico keeps a store on FAT32 without a storage cluster), Loam's
node, or anything else that conforms -- and a program cannot tell one from
another. `examples/capabilities/store-fs.yaml` is the `fs_object` graph and
`tests/e2e/store_fs.sh` drives it. A key is a flat name under the prefix the graph gave the
adapter; the prefix is joined on the way in and stripped on the way out, so
two programs in one graph reach the same provider and never each other's
keys, and the separator that would express "outside" is not a character a key
may contain. With no provider wired, a write is refused rather than kept
somewhere it would not survive.

A provider may answer a read with "not yet" rather than with bytes or a
refusal: Fluxor's `RETRY`, which the contract says a consumer must treat as
ask-again and never as absent. A write's "not yet" is `IN_PROGRESS`: taken,
not yet decided, and asked again with the same request until the decision
comes back. The adapter holds either call and asks on its next step. On
WebAssembly both the object and the filesystem providers fetch from the
host, so the first answer for a key or a file is pending by construction;
`examples/wasm/store.yaml` and `examples/wasm/fs.yaml` are those two, and
`tests/wasm/run.sh` refuses a pass in which either provider never said "not
yet". On Linux, Loam's storage node answers every op that way, because its
admin plane decides after the call returns; `examples/capabilities/store-loam.yaml`
is that graph and `tests/e2e/loam.sh` drives it.

A store with mesh roots, as Loam's is, admits nothing without a grant. The
graph gives `phasor_store` a `scope` and the `capability` chain that
authorises it, and the adapter presents them before it takes a call; until
the store has decided, calls wait. Every op then runs under the grant, and a
listing goes through the object surface, since such a store refuses its
namespace surface. A chain the store refuses makes every call the
deployment's refusal, `Denied`; a chain that only reads leaves writes refused
by the store. The scope is the deployment's to name and the namespace must
lie inside it, so a program still sees only its own keys.

Holding it is not the same as holding it once. A call the provider defers a
second time stays held; a whole-file read is retried by re-opening, since the
descriptor the first attempt used is closed, and the retry runs the member
that was held rather than whichever one the retry was written for. No new
call is taken while one is held, which is what keeps a held write's own bytes
staged for it.

**Asynchronous.** The call returns a promise and completes through a later
job. Bytes travel behind the fixed frame in both directions, and a provider
that answers with a resource answers with a handle the issuing binding
checks.

A handle is held by whatever runs the program: `phasor_isolate` and
`phasor_shell` each keep a bounded table of them, and a host with no such
table cannot be granted a member that answers with one -- it would admit the
grant and then refuse every call to it. Both hold sixteen.

An adapter reading the network stack's outbound lane shares it. The lane
carries every connection the graph has open, whoever opened it, and a copy
reaches every adapter wired to it — so an adapter takes only what it asked
for, and passes over the rest without keeping it. The rule matters more than
it sounds: an adapter that adopts a connection it did not open buffers a
stream nothing will ever read, and once that buffer is full it stops taking
from the lane at all, which stops it for the module the connection actually
belongs to. One adapter's tidiness is another's liveness. `tests/e2e/http.sh`
holds this with a response large enough to fill a buffer, run on a graph that
wires a second adapter to the same lane.

## What a payload is

Bytes, in both directions, and nothing more.

A string crossing the seam is one byte a character: the unit `0x41` is the
byte `0x41`, and a unit above a byte is refused rather than truncated or
re-encoded behind the program's back. The answer arrives under the same rule,
so what a program receives it can send back unchanged. A typed array crosses
as the bytes it views.

Text is a *reading* of bytes rather than what they are, so the seam does not
perform it: the surface decodes a response body, and encodes a request body,
where knowing that it is text belongs. That is why a body that is not text
survives at all — decoding at the seam would replace every byte that is not
valid UTF-8 and lose what arrived, with nothing to say it had happened.

A provider checks the shape of what it is given rather than reading it as
though it were right: a call that does not have the fields its member takes is
refused as malformed, which the frame below makes checkable.

Arguments are length-prefixed, not separated:

```text
count: u16 LE, then for each argument: length: u32 LE, bytes
```

A separator has to be a byte that cannot occur inside a field, and a call
carries both text that may hold U+0000 and bytes that may hold `0x00`, so no
such byte exists. A call with no arguments carries no payload at all.

## Where the façade lives

A façade is a module of the closure, linked ahead of the program. The isolate
runs linked closures, so a deployment compiles its surface, links it first,
and the program imports from it. `tests/e2e/closure.sh` proves it end to end.

The shell runs scripts rather than closures and so has nowhere to link one.
It reads the surface over a port instead: `phasor_surface` writes the source
once and hangs up, and the shell compiles it through the same front end and
verifier as any other program. The surface therefore grows to that module's
room rather than the host's, which is what the loader's megabyte of code per
module would otherwise bind.

The surface builds on what is there. `fetch` exists only when the `net`
binding was granted, because it is written over that binding and the façade
declines to define a function it cannot serve. A program that was granted
nothing finds no `fetch` at all rather than one that fails at the call.

`WebSocket` is the same argument twice over. It is an HTTP request that
changes protocol, and the protocol above it is frames the surface writes and
reads, so it needs no capability of its own — but a client must mask every
frame it sends with something a peer cannot predict, so it needs the
randomness a deployment granted. Granted `net` without `entropy`, or either
without the other, there is no `WebSocket`.

## What a deployment trusts

Whether the transport under a capability is encrypted, and what it will
authenticate, is stated in the graph and nowhere a program can reach. Fluxor's
`tls` takes a posture by name — `pinned`, `ca_dns`, `ca_uri`,
`insecure_no_verify` — and that closed set is the whole vocabulary. It stays
the whole vocabulary: a posture is added as a member whose name says what it
does not authenticate, never as a flag that weakens one. `verify_hostname:
off` and `allow_expired` are how a configuration surface becomes forty
switches and a hundred reachable combinations, most of them wrong.

A posture that a target cannot honour is refused when the graph is built, not
discovered at runtime. `ca_dns` with lifetime enforcement declares that it
needs the `time.wall` capability, and silicon that does not offer one cannot
build the graph at all.

### The ledger

These are the limits of the verifier the engine carries, which is what
decides a chain on a target that offers no `trust` provider. A graph that
sets `trust: system` asks the platform instead, and reaches whatever the host
itself would; none of what follows applies to it.
`packaging/applet/phasor/linux.yaml` is such a graph.

What the engine verifies: P-256, P-384, Ed25519 and ML-DSA signatures, and
RSA from 2048 to 4096 bits (PKCS#1 v1.5 in certificates, PSS in
CertificateVerify), against an anchor that may be a bundle of authorities —
so a deployment that mounts the public roots it trusts reaches public
issuers. RSA-PSS as a *certificate* signature is named and refused.

Two things are still tolerated. Each is named, each is held by
`tests/e2e/tls.sh`, and each has the one change that deletes it — not a
setting that hides it.

| Tolerated | Why | Deleted by |
|---|---|---|
| Certificate lifetimes unchecked (`clock_policy: unchecked`) on a target with no trusted clock | RP parts and wasm report no `time.wall`; the Pi 5 reports one only once a time-sync module (`sntp`) anchors it | A trusted clock on that target. The Linux host has one, so its graphs require it and an expired certificate is refused (`reason=expired`) |
| A privately issued leaf with no extended key usage is refused | The certificate omits `serverAuth` | Reissuing that certificate — this one is the world being wrong, not the code |

The lane asserts the refusals as well as the acceptances: an expired
certificate is refused on the host by name. A chain signed in a suite the
engine names but does not verify — RSA-PSS as a certificate signature — is
refused as `unsupported-suite` rather than accepted unverified, which
Fluxor's own TLS suite holds.

`ca_dns` therefore still differs between targets in one respect — whether a
certificate's lifetime is a check that runs — and anything relying on it
says which target it means, and whether the engine or the platform is the
one deciding.

## What is not here

HTTP is a capability of its own, and the protocol is not this project's. A
granted call crosses one seam as a record and the answer comes back as a head
and then a stream, so what version carried it and how the body was framed
reaches no program — and a deployment that wants HTTP/2 wires a provider that
has it rather than waiting for the surface to grow one. `fetch` is the surface
over that binding and owns no framing at all.

A response is a resource: `send` answers a handle, the status and the headers
are read from it, and the body is read through it in pieces exactly as a file
is. That is what makes a response unbounded — nothing holds all of one.

The network interface opens a connection to an authority, `host[:port]`, and
the authority is one fact: the program names it, the adapter admits it under
its `origins` allow-list and writes it into the connect record, the network
resolves it, and a transport between them verifies it, because the same bytes
reach each. `phasor_net`'s `connect` takes the authority, or takes none and
goes to the one the graph's `authority` parameter holds; `phasor_http`'s
`send` takes it with the scheme, which picks the leg — `publish_out` for
`https`, `plain_out` for `http` — and a scheme whose leg the graph did not
wire is refused rather than carried by the other. `origins` empty is no policy
at that boundary. There is no resolver in any adapter, no listening socket,
and no address arithmetic: an authority is parsed by the stream contract's own
reader. There is no process, environment, or subprocess interface, and no
interface for spawning another isolate. Each is absent rather than
half-present: a program finds nothing, and a deployment cannot grant what does
not exist.

## Declared interfaces

An embedder serves interfaces this register has no entry for: a document
engine's model, a shell's widget tree, any host with its own state. A
deployment declares them, in the same text to the isolate and to the router,
as their `declare` parameter:

```yaml
- name: phasor_isolate
  params:
    surface: 1
    declare: "prism:model=state:0:snapshot,commit:1:async,next:2:async"
    grants: "prism:model#state, prism:model#commit, prism:model#next"
- name: phasor_host_router
  params:
    interface: "prism:model"
    declare: "prism:model=state:0:snapshot,commit:1:async,next:2:async"
    grants: "prism:model#state, prism:model#commit, prism:model#next"
```

The grammar is `<interface>[@<word>]=<member>:<method>:<class>,...`, with
further interfaces after a `;`. `class` is `async` or `snapshot`. `word` is the
global a surfaced program finds the members under, the interface's last
segment when it is left out (`model` above). A member name is at most sixteen
bytes; a table is at most 512, carried chunked. The parameter is `declare`
rather than `interfaces` because the router already has an `interface` (its
legs), and two names a letter apart are a misconfiguration waiting to happen.

A declared interface is named, granted, digested and refused exactly as a
register entry is: `capability::name_of` gives its members' names, an image
that requires one is refused at admission unless the deployment granted it,
and the router maps a call to the declared method. Two things it cannot do:
redeclare an interface the register holds (the register's members stand), and
survive a typo -- a table that does not read is refused whole, and nothing of
it is admitted, so a mistake shows as a missing interface rather than a
missing member. `examples/capabilities/model.yaml` is such a deployment, with
`phasor_snapshot_feed` standing in for the embedder's adapter, and
`tests/e2e/model.sh` drives it.

## Adding one

A new capability is four things, in this order: an entry in this register
with its identifier and class; an adapter fmod that serves it and declares
whatever Fluxor contract it needs in its own manifest; a grant in the host
that admits it; and three tests — a probe for the mechanism, a lane through
a real graph, and a lane proving the ungranted case fails closed. The third
is not optional: a capability whose refusal is untested is a capability whose
refusal is a guess.
