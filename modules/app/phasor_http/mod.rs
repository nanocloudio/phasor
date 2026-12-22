//! An HTTP request, as a capability rather than a protocol.
//!
//! An isolate has no network and, with this adapter, no HTTP either: it has a
//! binding that performs one request against an authority the program names
//! and the deployment admits, and answers with a handle over the response.
//! What the protocol is, which version it negotiated, how the body was framed
//! on the wire — none of that reaches the program, and none of it is this
//! module's work. The protocol belongs to the provider the graph put behind
//! it.
//!
//! # The authority is one fact
//!
//! `send` names where the request goes, as `host[:port]`, and that name is
//! written into the record itself. The provider behind either output dials
//! it, the transport under that provider verifies it, and this module polices
//! it: `origins` is the deployment's allow-list, and an authority outside it
//! is refused here, before any record is composed. Empty means no policy at
//! this boundary: an applet granted `http` may reach any authority it names.
//!
//! The scheme picks the output. `https` goes to `publish_out`, which a graph
//! wires through its TLS leg; `http` goes to `plain_out`, wired straight to
//! the socket. A scheme whose leg the graph did not wire is refused rather
//! than sent down the other one: a deployment that wired no cleartext leg
//! has said so.
//!
//! That is what this adapter is for. HTTP/1.1 framing, chunked decoding and
//! a connection's lifetime are the provider's, where one implementation
//! serves every consumer on the platform; in the surface's JavaScript they
//! would be a second implementation that nothing else can share or replace.
//! Here the request crosses one seam as a record and the response comes back
//! as a head and a stream, so a deployment that wants HTTP/2 or keep-alive
//! wires a provider that has them.
//!
//! # The response is a resource
//!
//! `send` answers a handle, not a body. The status and the headers are read
//! from it, and the body is read through it in pieces, exactly as a file is.
//! That is what makes a response unbounded: nothing here has to hold all of
//! one, and a program that reads slowly is a program the bytes wait for.
//!
//! One request is in flight at a time, because one is what the surface behind
//! this carries. A second is refused as busy rather than queued: a queue here
//! would be a second implementation of ordering, in the module that has the
//! least idea what the requests mean.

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
#[path = "../../common/text.rs"]
pub mod text;
#[path = "../../common/value.rs"]
pub mod value;
#[path = "../../common/wire.rs"]
pub mod wire;

// The records this adapter composes and reads are fluxor's `exchange`
// contract, already carried by the `abi` mount above. Every provider that
// performs the request reads the same definition, so an offset written here
// could not disagree with one written there -- because neither end writes
// one.
use abi::contracts::exchange::{
    abort, flag, link, meta_fields, op, outcome, parse_response, write_abort, write_credit,
    write_request_head, ExchangeId, MetaWriter, Record, RequestHead, HDR, PAYLOAD_MAX, RECORD_MAX,
};
use abi::contracts::exchange_http::{self as http, header_lines, meta_from_header_lines, Http};
// The authority a request names is parsed by the stream contract's own
// reader, so what this module admits is exactly what a provider can dial:
// a name, a dotted quad, or a bracketed v6 literal, with a port or without.
use abi::contracts::net::net_proto as proto;
use binding::{
    Answer, CallRecord, Cause, CompletionRecord, Disposition, CALL_FRAME, COMPLETION_FRAME,
};

/// Bytes one call or completion may carry.
const PAYLOAD_BYTES: usize = 8 * 1024;
/// Bytes of a response body held before the provider is made to wait. It is
/// also the credit a request opens with: the provider never sends past what
/// is granted, and what is granted is never more than there is room for.
const BODY_BYTES: usize = 32 * 1024;
/// The response head: a status and the block of fields that came with it.
const HEAD_BYTES: usize = 4 * 1024;
/// Completions staged for the reply port.
const STAGE_BYTES: usize = 2 * (COMPLETION_FRAME + PAYLOAD_BYTES);
/// A CREDIT or ABORT record, the largest control record this adapter writes.
const CONTROL_BYTES: usize = HDR + 4;
/// The longest authority a provider dials: what fits a `host` field the
/// provider will carry.
const AUTHORITY_MAX: usize = 255;
/// Calls this adapter may hold while it waits.
const PENDING: usize = 4;

const METHOD_SEND: u32 = 0;
const METHOD_STATUS: u32 = 1;
const METHOD_HEADERS: u32 = 2;
const METHOD_READ: u32 = 3;
const METHOD_CLOSE: u32 = 4;
const METHOD_ORIGINS: u32 = 5;
/// Narrow the allow-list to the intersection with the one supplied.
///
/// The one direction it may move. A deployment's `origins` is the ceiling;
/// this only ever lowers it, so a caller that can reach this method — the
/// shell, carrying what an operator typed after `--grant http=` — cannot
/// widen what the graph admitted. An empty supplied list is a list of none
/// and refuses everything, which is what an operator asking for no origins
/// has asked for.
const METHOD_NARROW: u32 = 6;

/// Bytes the comma-separated `origins` allow-list may hold.
const ORIGINS_BYTES: usize = 512;

/// The response in flight, and what has arrived of it.
struct Response {
    live: bool,
    /// Whether the head has come. Until it has, the status and the fields are
    /// not yet anything, and a call asking for them waits.
    head: bool,
    status: u32,
    headers: [u8; HEAD_BYTES],
    headers_length: usize,
    body: [u8; BODY_BYTES],
    filled: usize,
    /// Whether the body's last record has come.
    complete: bool,
    /// Whether the provider gave the exchange up after its head: what has
    /// arrived is all there will be, and it is not the whole body.
    aborted: bool,
    /// The outcome the provider raised itself, in place of an answer: no
    /// peer answered, so there is no response to read, only a failure to
    /// report. Zero when the provider raised nothing.
    raised: u8,
}

impl Response {
    const EMPTY: Self = Self {
        live: false,
        head: false,
        status: 0,
        headers: [0; HEAD_BYTES],
        headers_length: 0,
        body: [0; BODY_BYTES],
        filled: 0,
        complete: false,
        aborted: false,
        raised: 0,
    };
}

/// One call held until the response can answer it.
#[derive(Clone, Copy)]
struct Held {
    request: u64,
    trace: u64,
    method: u32,
    wanted: usize,
    live: bool,
}

impl Held {
    const EMPTY: Self = Self {
        request: 0,
        trace: 0,
        method: 0,
        wanted: 0,
        live: false,
    };
}

#[repr(C)]
struct State {
    syscalls: *const SyscallTable,
    announced: bool,
    request_in: i32,
    /// The answers from the provider behind `publish_out`.
    response_in: i32,
    /// The answers from the provider behind `plain_out`.
    plain_in: i32,
    reply_out: i32,
    publish_out: i32,
    plain_out: i32,
    /// The output the exchange in flight went to: whichever leg the
    /// request's scheme picked. Its control records follow it there.
    exchange_port: i32,

    call: [u8; CALL_FRAME],
    call_filled: usize,
    payload: [u8; PAYLOAD_BYTES],
    payload_length: usize,

    replies: [u8; STAGE_BYTES],
    staged: usize,
    written: usize,

    /// The request HEAD, held here until the provider's port takes it.
    outbound: [u8; RECORD_MAX],
    outbound_box: ExchangeOutbox,
    /// A CREDIT or ABORT, behind the HEAD on the same port.
    control: [u8; CONTROL_BYTES],
    control_box: ExchangeOutbox,
    /// The answer of the first record an outbox refused for good, or 0: the
    /// step that meets it faults the adapter with it.
    refused: i32,
    /// Body bytes the program has read and the provider has not yet been
    /// told it may send again.
    credit_owed: u32,
    /// Whether a program closed an exchange before its response ended, which
    /// the provider is told to give up so it is free for the next. Plain
    /// fields rather than an `Option`: the state block starts as zeroes, and
    /// zero is `false` where it need not be `None`.
    abort_owed: bool,
    abort_id: ExchangeId,
    abort_port: i32,
    /// The port the held control record goes to.
    control_port: i32,

    response: Response,
    held: [Held; PENDING],
    /// The correlation the next request carries. Never zero, which is what
    /// the surface requires and what lets a reply be told from silence.
    corr: u64,
    answered: u64,
    /// The authorities a program may name, comma-separated, `host[:port]`
    /// each. Empty is no policy: every authority is admitted, and what the
    /// program wrote is what is dialled.
    origins: [u8; ORIGINS_BYTES],
    origins_length: usize,
    /// Requests this adapter will perform before it refuses.
    quota: u32,
    phase: u8,
}

fluxor_rt::define_params! {
    State;

    1, quota, u32, 0
        => |s, d, len| { s.quota = p_u32(d, len, 0, 0); };
    // 2: retired.
    3, origins, str, 0
        => |s, d, len| {
            // A policy too long to hold is not held in part: the first
            // `ORIGINS_BYTES` of a longer list is a different policy, and an
            // empty one would be no policy at all — every origin admitted.
            // It becomes instead a list of one empty entry, which no
            // authority equals, so every request is refused until the
            // deployment writes a list that fits.
            if len > ORIGINS_BYTES {
                s.origins[0] = b',';
                s.origins_length = 1;
                return;
            }
            let taken = len;
            s.origins_length = taken;
            if taken > 0 {
                // SAFETY: the params reader hands a pointer valid for `len`
                // bytes, and `taken` is no larger than it or the field.
                unsafe {
                    core::ptr::copy_nonoverlapping(d, s.origins.as_mut_ptr(), taken);
                }
            }
        };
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

/// Copy `src` into `dst` when they are the same length, answering whether
/// they were: a copy whose lengths the compiler cannot prove equal would
/// carry a panic path, and a module image carries none. The copy itself is
/// a raw one, because at `opt_level = "z"` the slice copy is not inlined
/// and its own length check, though never reached, is a panic path too.
fn copy_into(dst: &mut [u8], src: &[u8]) -> bool {
    if dst.len() != src.len() {
        return false;
    }
    // SAFETY: the lengths are equal, and two distinct slices never overlap.
    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), src.len()) };
    true
}

/// Read digits, which is how a handle the engine resolved arrives.
fn digits(text: &[u8]) -> Option<usize> {
    if text.is_empty() {
        return None;
    }
    let mut value = 0usize;
    for &byte in text {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value
            .checked_mul(10)?
            .checked_add(usize::from(byte - b'0'))?;
    }
    Some(value)
}

/// The port an authority names, if it names one. A bracketed IPv6 literal
/// carries colons of its own, so the port is the text after the LAST colon
/// and only when that colon follows the closing bracket.
fn port_of(authority: &[u8]) -> Option<&[u8]> {
    let close = authority.iter().rposition(|&c| c == b']');
    let colon = authority.iter().rposition(|&c| c == b':')?;
    match close {
        Some(at) if colon < at => None,
        _ => authority.get(colon + 1..).filter(|p| !p.is_empty()),
    }
}

/// Whether two authorities are the same one. A host is case-insensitive
/// and a port is digits, so an ASCII fold is the whole comparison.
fn same_authority(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// One entry with its surrounding spaces removed, which a hand-written list
/// may carry after a comma.
fn trim_spaces(mut entry: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = entry.split_first() {
        if first != b' ' {
            break;
        }
        entry = rest;
    }
    while let Some((&last, rest)) = entry.split_last() {
        if last != b' ' {
            break;
        }
        entry = rest;
    }
    entry
}

/// Whether the allow-list admits `authority`. An empty list is no policy;
/// otherwise the authority must be one of its comma-separated entries,
/// with the space a hand-written list may put after a comma ignored.
fn granted(list: &[u8], authority: &[u8]) -> bool {
    if list.is_empty() {
        return true;
    }
    list.split(|&c| c == b',').any(|entry| {
        let mut entry = entry;
        while let Some((&first, rest)) = entry.split_first() {
            if first != b' ' {
                break;
            }
            entry = rest;
        }
        while let Some((&last, rest)) = entry.split_last() {
            if last != b' ' {
                break;
            }
            entry = rest;
        }
        !entry.is_empty() && same_authority(entry, authority)
    })
}

/// The verb code a method name asks for, or none for a word that is not one
/// or that opens a session rather than asking for an answer. The table is the
/// binding's; only the shape of the answer is this adapter's, which wants
/// absence rather than a sentinel.
fn verb_of(name: &[u8]) -> Option<u8> {
    match http::method_from_token(name) {
        0 => None,
        verb if http::method::opens(verb) => None,
        verb => Some(verb),
    }
}

/// Whether an authority can travel as a `host` field: something, not too
/// long for the provider to dial, and visible ASCII throughout, so it cannot
/// end the field it is written into.
fn authority_ok(authority: &[u8]) -> bool {
    !authority.is_empty()
        && authority.len() <= AUTHORITY_MAX
        && authority.iter().all(|&c| c > 0x20 && c < 0x7F)
}

/// Stage one completion, with the bytes it answers with behind it.
fn reply(state: &mut State, record: CompletionRecord, bytes: &[u8]) {
    let at = state.staged;
    let total = COMPLETION_FRAME + bytes.len();
    let Some(slot) = state.replies.get_mut(at..at + total) else {
        return;
    };
    let frame = record.encode();
    if !copy_into(slot.get_mut(..COMPLETION_FRAME).unwrap_or(&mut []), &frame) {
        return;
    }
    if !copy_into(slot.get_mut(COMPLETION_FRAME..).unwrap_or(&mut []), bytes) {
        return;
    }
    state.staged = at + total;
}

fn refuse(state: &mut State, request: u64, trace: u64, cause: Cause) {
    reply(
        state,
        CompletionRecord {
            request,
            disposition: Disposition::Rejected,
            cause,
            trace,
            answer: Answer::None,
        },
        &[],
    );
}

fn fulfil(state: &mut State, request: u64, trace: u64, answer: Answer, bytes: &[u8]) {
    reply(
        state,
        CompletionRecord {
            request,
            disposition: Disposition::Fulfilled,
            cause: Cause::None,
            trace,
            answer,
        },
        bytes,
    );
}

/// Hold a call until the response can answer it.
fn hold(state: &mut State, record: &CallRecord, wanted: usize) -> bool {
    let Some(index) = state.held.iter().position(|held| !held.live) else {
        return false;
    };
    state.held[index] = Held {
        request: record.request,
        trace: record.trace,
        method: record.binding,
        wanted,
        live: true,
    };
    true
}

/// Answer every held call the response can now answer.
fn serve_held(state: &mut State) {
    let mut index = 0usize;
    while index < PENDING {
        let held = state.held[index];
        if !held.live {
            index += 1;
            continue;
        }
        if state.staged + COMPLETION_FRAME + PAYLOAD_BYTES > state.replies.len() {
            break;
        }
        match held.method {
            METHOD_STATUS | METHOD_HEADERS if state.response.head => {
                state.held[index] = Held::EMPTY;
                if state.response.status == 0 {
                    // Given up before a head came: there is no status to
                    // read, and the response that would have had one is not
                    // coming.
                    refuse(state, held.request, held.trace, failure(state));
                } else if held.method == METHOD_STATUS {
                    let status = softfloat::from_u64(u64::from(state.response.status));
                    fulfil(state, held.request, held.trace, Answer::Number(status), &[]);
                } else {
                    let length = state.response.headers_length.min(PAYLOAD_BYTES);
                    let mut bytes = [0u8; PAYLOAD_BYTES];
                    copy_into(
                        bytes.get_mut(..length).unwrap_or(&mut []),
                        state.response.headers.get(..length).unwrap_or(&[]),
                    );
                    fulfil(
                        state,
                        held.request,
                        held.trace,
                        Answer::Payload(u32::try_from(length).unwrap_or(0)),
                        bytes.get(..length).unwrap_or(&[]),
                    );
                }
                continue;
            }
            METHOD_READ => {
                if state.response.filled == 0 && state.response.aborted {
                    // Drained, and the rest is never coming: answering with
                    // nothing would tell the reader the body was whole.
                    state.held[index] = Held::EMPTY;
                    refuse(state, held.request, held.trace, failure(state));
                    continue;
                }
                if state.response.filled == 0 && !state.response.complete {
                    index += 1;
                    continue;
                }
                // A body that is whole and drained answers with nothing,
                // which is how a reader learns it has all of it.
                let taken = state.response.filled.min(held.wanted).min(PAYLOAD_BYTES);
                let mut bytes = [0u8; PAYLOAD_BYTES];
                copy_into(
                    bytes.get_mut(..taken).unwrap_or(&mut []),
                    state.response.body.get(..taken).unwrap_or(&[]),
                );
                state.held[index] = Held::EMPTY;
                let rest = state.response.filled - taken;
                let mut at = 0usize;
                while at < rest {
                    state.response.body[at] = state.response.body[taken + at];
                    at += 1;
                }
                state.response.filled = rest;
                // The room just made is room the provider may fill.
                if !state.response.complete {
                    state.credit_owed = state
                        .credit_owed
                        .saturating_add(u32::try_from(taken).unwrap_or(0));
                }
                fulfil(
                    state,
                    held.request,
                    held.trace,
                    Answer::Payload(u32::try_from(taken).unwrap_or(0)),
                    bytes.get(..taken).unwrap_or(&[]),
                );
                continue;
            }
            _ => {}
        }
        index += 1;
    }
}

// Each leg answers on an input of its own. Exchange records are framed, so
// each edge is a mailbox a reader takes whole records from, and two writers
// into one would be two mailboxes behind one port. Only the leg a request
// went down has anything to say, and every record carries the exchange id
// this module chose, so both are read by the same reader.
entry! {
    State;
    primary { request_in, reply_out }
    inputs { response_in = 1, plain_in = 2 }
    outputs { publish_out = 1, plain_out = 2 }
    params apply_params
}

/// Perform one call, or hold it until the response can.
fn serve(state: &mut State, record: &CallRecord) {
    let length = state.payload_length.min(state.payload.len());
    let mut held_payload = [0u8; PAYLOAD_BYTES];
    copy_into(
        held_payload.get_mut(..length).unwrap_or(&mut []),
        state.payload.get(..length).unwrap_or(&[]),
    );
    let mut parts: [&[u8]; 6] = [&[], &[], &[], &[], &[], &[]];
    let taken = wire::fields(held_payload.get(..length).unwrap_or(&[]), &mut parts);
    // How many fields each method is: the shape of a call, checked rather
    // than assumed. `send` is authority, scheme, method, path, and then
    // the header block and the body, either of which may be left off.
    let shape = match record.binding {
        METHOD_ORIGINS => (0, 0),
        METHOD_STATUS | METHOD_HEADERS | METHOD_CLOSE => (1, 1),
        METHOD_READ => (1, 2),
        METHOD_SEND => (4, 6),
        _ => (0, usize::MAX),
    };
    if taken < shape.0 || taken > shape.1 {
        refuse(state, record.request, record.trace, Cause::Malformed);
        return;
    }

    if record.binding == METHOD_ORIGINS {
        // The allow-list as the graph wrote it, so a surface can say why a
        // request was refused, and can pick an origin for a program that
        // wrote a bare path. Empty when there is no policy.
        let length = state.origins_length.min(ORIGINS_BYTES);
        let mut text = [0u8; ORIGINS_BYTES];
        copy_into(
            text.get_mut(..length).unwrap_or(&mut []),
            state.origins.get(..length).unwrap_or(&[]),
        );
        fulfil(
            state,
            record.request,
            record.trace,
            Answer::Payload(u32::try_from(length).unwrap_or(0)),
            text.get(..length).unwrap_or(&[]),
        );
        return;
    }

    if record.binding == METHOD_NARROW {
        let supplied = state
            .payload
            .get(..state.payload_length.min(ORIGINS_BYTES))
            .unwrap_or(&[]);
        let existing_len = state.origins_length.min(ORIGINS_BYTES);
        let mut narrowed = [0u8; ORIGINS_BYTES];
        let mut at = 0usize;
        // The intersection, written out as the same comma-separated text the
        // parameter carries. An existing empty list is no policy, so the
        // supplied list becomes the policy entire.
        for entry in supplied.split(|&c| c == b',') {
            let entry = trim_spaces(entry);
            if entry.is_empty() {
                continue;
            }
            let admitted = existing_len == 0
                || granted(state.origins.get(..existing_len).unwrap_or(&[]), entry);
            if !admitted {
                continue;
            }
            if at > 0 && at < narrowed.len() {
                narrowed[at] = b',';
                at += 1;
            }
            if at + entry.len() > narrowed.len() {
                refuse(state, record.request, record.trace, Cause::Malformed);
                return;
            }
            if !copy_into(
                narrowed.get_mut(at..at + entry.len()).unwrap_or(&mut []),
                entry,
            ) {
                refuse(state, record.request, record.trace, Cause::Malformed);
                return;
            }
            at += entry.len();
        }
        // A narrowing that admits nothing is still a narrowing: it is
        // recorded as one empty entry, which no authority equals, so every
        // request is refused rather than every request being allowed.
        if at == 0 && !supplied.is_empty() {
            narrowed[0] = b' ';
            at = 1;
        }
        copy_into(
            state.origins.get_mut(..at).unwrap_or(&mut []),
            narrowed.get(..at).unwrap_or(&[]),
        );
        state.origins_length = at;
        fulfil(state, record.request, record.trace, Answer::Payload(0), &[]);
        return;
    }

    if record.binding == METHOD_SEND {
        if state.quota != 0 && state.answered >= u64::from(state.quota) {
            refuse(state, record.request, record.trace, Cause::Denied);
            return;
        }
        // One request is in flight at a time, because one is what the surface
        // behind this carries.
        if state.response.live
            || state.outbound_box.holding()
            || state.control_box.holding()
            || state.abort_owed
        {
            refuse(state, record.request, record.trace, Cause::Busy);
            return;
        }
        let authority = parts[0];
        let scheme = parts[1];
        let Some(verb) = verb_of(parts[2]) else {
            refuse(state, record.request, record.trace, Cause::Malformed);
            return;
        };
        let path = parts[3];
        let headers = if taken > 4 { parts[4] } else { &[] };
        let body = if taken > 5 { parts[5] } else { &[] };
        // An authority is one a provider can dial and the record can carry,
        // or the call is malformed: nothing here guesses at a name.
        if path.is_empty() || !authority_ok(authority) || proto::Target::parse(authority).is_none()
        {
            refuse(state, record.request, record.trace, Cause::Malformed);
            return;
        }
        // The scheme picks the leg. An empty scheme is a program that wrote
        // a bare path and left the choice to the deployment: the TLS leg
        // when the graph wired one, the cleartext leg otherwise.
        let port = match scheme {
            b"https" => state.publish_out,
            b"http" => state.plain_out,
            b"" if state.publish_out >= 0 => state.publish_out,
            b"" => state.plain_out,
            _ => {
                refuse(state, record.request, record.trace, Cause::Malformed);
                return;
            }
        };
        // The policy, and the only place it lives: an authority the
        // deployment did not admit goes nowhere.
        let origins_length = state.origins_length.min(ORIGINS_BYTES);
        if !granted(
            state.origins.get(..origins_length).unwrap_or(&[]),
            authority,
        ) {
            refuse(state, record.request, record.trace, Cause::Denied);
            return;
        }
        // No leg for this scheme is wired: the deployment provided no way
        // to carry it, which is a refusal and not a fallback to the other.
        if port < 0 {
            refuse(state, record.request, record.trace, Cause::Denied);
            return;
        }
        // The authority travels as the request's `host` field, written here
        // and nowhere else: a block naming one of its own would be a second
        // answer to where the request goes.
        if header_lines(headers).any(|(name, _)| name.eq_ignore_ascii_case(b"host")) {
            refuse(state, record.request, record.trace, Cause::Malformed);
            return;
        }
        // The record the provider takes, composed by the contract that owns
        // it, naming the authority in its `host` field so the open provider
        // behind either leg dials it.
        //
        // An authority that names no port is completed here, because the
        // port a scheme implies is known here and nowhere below: the
        // provider's own default is its protocol's, which is the cleartext
        // one. The leg the scheme picked is what says which port that is.
        let mut dialled = [0u8; AUTHORITY_MAX + 4];
        let authority = match (port == state.publish_out, port_of(authority)) {
            (true, None) => {
                let n = authority.len();
                if n + 4 > dialled.len() {
                    refuse(state, record.request, record.trace, Cause::Malformed);
                    return;
                }
                if !copy_into(dialled.get_mut(..n).unwrap_or(&mut []), authority)
                    || !copy_into(dialled.get_mut(n..n + 4).unwrap_or(&mut []), b":443")
                {
                    refuse(state, record.request, record.trace, Cause::Malformed);
                    return;
                }
                dialled.get(..n + 4).unwrap_or(&[])
            }
            _ => authority,
        };
        // The `host` field, then the program's own block as fields.
        let mut meta = [0u8; PAYLOAD_BYTES + AUTHORITY_MAX + 16];
        let mut writer = MetaWriter::new(&mut meta);
        writer.put(b"host", authority);
        let Some(host) = writer.finish() else {
            refuse(state, record.request, record.trace, Cause::Malformed);
            return;
        };
        let Some(fields) = meta_from_header_lines(headers, meta.get_mut(host..).unwrap_or(&mut []))
        else {
            refuse(state, record.request, record.trace, Cause::Malformed);
            return;
        };
        let filled = host + fields;
        state.corr = state.corr.wrapping_add(1).max(1);
        // The whole request goes in one HEAD, body inline: a call carries no
        // more than a record holds, so there is never request body to wait
        // for credit on. One that does not fit is refused, as it was before.
        let head = RequestHead {
            id: ExchangeId::from_u64(state.corr),
            flags: 0,
            op: op::CALL,
            verb,
            target: path,
            meta: meta.get(..filled).unwrap_or(&[]),
            peer: &[],
            resp_credit: BODY_BYTES as u32,
            body,
        };
        let Some(length) = write_request_head::<Http>(&head, PAYLOAD_MAX, &mut state.outbound)
        else {
            refuse(state, record.request, record.trace, Cause::Malformed);
            return;
        };
        // Held rather than written: the step loop places it, after the
        // completions this call stages, on the leg the scheme picked.
        if let Err(answer) = state.outbound_box.hold(length) {
            state.refused = answer;
            return;
        }
        state.exchange_port = port;
        state.credit_owed = 0;
        state.response = Response {
            live: true,
            ..Response::EMPTY
        };
        state.answered = state.answered.saturating_add(1);
        // The handle is answered now, not when the head comes: a program
        // reads the status through it, and waiting to hand it over would
        // mean waiting for the thing the handle is how you ask about.
        fulfil(
            state,
            record.request,
            record.trace,
            Answer::Resource(0),
            &[],
        );
        return;
    }

    // Every other method names the response it is about.
    let Some(slot) = digits(parts[0]) else {
        refuse(state, record.request, record.trace, Cause::Malformed);
        return;
    };
    if slot != 0 || !state.response.live {
        refuse(state, record.request, record.trace, Cause::Malformed);
        return;
    }
    match record.binding {
        METHOD_CLOSE => {
            if state.outbound_box.holding() {
                // The request never left, so there is nothing to give up.
                state.outbound_box = ExchangeOutbox::new();
            } else if !state.response.complete && !state.response.aborted {
                // The provider performs one exchange at a time and holds this
                // one until it ends; a program that stops reading would
                // otherwise hold it, short of credit, for good.
                state.abort_owed = true;
                state.abort_id = ExchangeId::from_u64(state.corr);
                state.abort_port = state.exchange_port;
            }
            state.credit_owed = 0;
            state.response = Response::EMPTY;
            fulfil(state, record.request, record.trace, Answer::None, &[]);
        }
        METHOD_STATUS | METHOD_HEADERS | METHOD_READ => {
            let wanted = if record.binding == METHOD_READ {
                digits(if taken > 1 { parts[1] } else { &[] }).unwrap_or(PAYLOAD_BYTES)
            } else {
                0
            };
            if !hold(state, record, wanted.min(PAYLOAD_BYTES)) {
                refuse(state, record.request, record.trace, Cause::Busy);
                return;
            }
            serve_held(state);
        }
        _ => refuse(state, record.request, record.trace, Cause::Malformed),
    }
}

/// Why the response in flight will not be answered, as a program is told it.
/// An outcome the provider raised keeps its meaning across the binding: a
/// request it would not perform is malformed, a provider at capacity is busy,
/// an origin that did not answer in time timed out. Anything else — an origin
/// that could not be reached, a link that went, a body cut short — is a
/// provider with no answer to give.
fn failure(state: &State) -> Cause {
    match state.response.raised {
        outcome::REFUSED | outcome::TOO_LARGE => Cause::Malformed,
        outcome::BUSY => Cause::Busy,
        outcome::TIMEOUT => Cause::Timeout,
        outcome::FAILED => Cause::Internal,
        _ => Cause::Unavailable,
    }
}

/// The exchange in flight, as the id its records carry.
fn current_id(state: &State) -> ExchangeId {
    ExchangeId::from_u64(state.corr)
}

/// The provider will say no more about the response in flight. Before its
/// head that is a response that never came; after it, a body that stops
/// short. Either way every call waiting on what will not arrive is told so,
/// by `serve_held`, rather than answered as if it had.
fn give_up(state: &mut State) {
    state.response.head = true;
    state.response.aborted = true;
    state.credit_owed = 0;
}

/// Take body bytes into the buffer. Credit is what keeps them within it; a
/// provider that sends past its credit has broken the exchange, and is told
/// to give it up.
fn take_body(state: &mut State, bytes: &[u8], more: bool) {
    let at = state.response.filled;
    if !copy_into(
        state
            .response
            .body
            .get_mut(at..at + bytes.len())
            .unwrap_or(&mut []),
        bytes,
    ) {
        give_up(state);
        state.abort_owed = true;
        state.abort_id = current_id(state);
        state.abort_port = state.exchange_port;
        return;
    }
    state.response.filled = at + bytes.len();
    if !more {
        state.response.complete = true;
    }
}

/// Take the head of the response: its status, its fields, and the first of
/// its body. A program reads one `name: value` block, so the fields go back
/// into one, as many whole lines as the block holds; the binding's own `:`
/// fields, and any whose value would end its line, never leave as a line.
fn apply_head(state: &mut State, status: u16, meta: &[u8]) {
    state.response.status = u32::from(status);
    let mut kept = 0usize;
    for (key, value) in meta_fields(meta) {
        if key.first() == Some(&b':') || value.iter().any(|&c| c == b'\r' || c == b'\n') {
            continue;
        }
        let end = kept + key.len() + 2 + value.len() + 2;
        let Some(line) = state.response.headers.get_mut(kept..end) else {
            break;
        };
        let mut at = 0usize;
        for part in [key, &b": "[..], value, b"\r\n"] {
            copy_into(line.get_mut(at..at + part.len()).unwrap_or(&mut []), part);
            at += part.len();
        }
        kept = end;
    }
    state.response.headers_length = kept;
    state.response.head = true;
}

/// Take one response record. A record for any exchange but the one in
/// flight is a closed exchange's tail, and is dropped.
fn apply_record(state: &mut State, record: &[u8]) {
    let Ok(parsed) = parse_response::<Http>(record) else {
        return;
    };
    if !state.response.live || state.response.complete || state.response.aborted {
        return;
    }
    let id = current_id(state);
    match parsed {
        Record::Head(head) if head.id == id && head.flags & flag::RAISED != 0 => {
            // No peer answered. The status is the provider's report of why,
            // which a program learns as a failure, not as a response: a
            // `fetch` with no origin behind it rejects. Any account the
            // provider gives in a body is its own and is not read; one still
            // to come is declined, so the exchange does not wait on credit.
            give_up(state);
            state.response.raised = head.outcome;
            if head.flags & flag::MORE != 0 {
                state.abort_owed = true;
                state.abort_id = id;
                state.abort_port = state.exchange_port;
            }
        }
        Record::Head(head) if head.id == id && !state.response.head => {
            apply_head(state, http::status_of(&head), head.meta);
            take_body(state, head.body, head.flags & flag::MORE != 0);
        }
        Record::Body {
            id: of,
            flags,
            data,
        } if of == id && state.response.head => {
            take_body(state, data, flags & flag::MORE != 0);
        }
        Record::Abort { id: of, .. } if of == id => give_up(state),
        // The link under the exchange went, and with it the answer.
        Record::Link { state: link::DOWN } => give_up(state),
        // Request-body credit is never waited on: every body goes inline.
        _ => {}
    }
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

    // Whole records from either leg: a mailbox read is one record or none.
    // Drained rather than read once, so a provider writing faster than this
    // takes is not left with writes that fail.
    for port in [state.response_in, state.plain_in] {
        if port < 0 {
            continue;
        }
        loop {
            let mut record = [0u8; RECORD_MAX];
            let read = wire::read_available(syscalls, port, &mut record);
            if read == 0 {
                break;
            }
            apply_record(state, record.get(..read).unwrap_or(&[]));
        }
    }
    let room_for_held = state.staged + COMPLETION_FRAME + PAYLOAD_BYTES <= state.replies.len();
    serve_held(state);

    // One call is taken only when there is room for what it may answer with.
    if state.staged + COMPLETION_FRAME + PAYLOAD_BYTES <= state.replies.len()
        && wire::take_frame(
            syscalls,
            state.request_in,
            &mut state.call,
            &mut state.call_filled,
        )
    {
        if let Some(record) = CallRecord::decode(&state.call) {
            let wanted = record.payload_length as usize;
            if wanted == 0
                || wire::take_payload(
                    syscalls,
                    state.request_in,
                    &mut state.payload,
                    &mut state.payload_length,
                    wanted,
                )
            {
                state.call_filled = 0;
                state.payload_length = wanted.min(state.payload.len());
                serve(state, &record);
                state.payload_length = 0;
            }
        } else {
            state.call_filled = 0;
        }
    }

    // The request first, then what follows it on the same port: a CREDIT or
    // ABORT that overtook its HEAD would name an exchange the provider has
    // not heard of.
    // SAFETY: `syscalls` is the loader's table, and each record stays in its
    // buffer until its outbox reports it placed.
    if let Err(answer) = unsafe { place_records(state, syscalls) } {
        state.refused = answer;
    }
    if state.refused != 0 {
        return StepReturn::error(state.refused);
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
    arm_wake(state, syscalls, room_for_held);
    StepReturn::Continue
}

/// Place the held request, then the CREDIT or ABORT that follows it on the
/// same port: one that overtook its HEAD would name an exchange the provider
/// has not heard of. `Err` with the answer of a record that can never land.
///
/// # Safety
/// `syscalls` is the loader's table, and each record stays in its buffer
/// until its outbox reports it placed.
unsafe fn place_records(state: &mut State, syscalls: &SyscallTable) -> Result<(), i32> {
    if !state
        .outbound_box
        .flush(syscalls, state.exchange_port, &state.outbound)?
        || !state
            .control_box
            .flush(syscalls, state.control_port, &state.control)?
    {
        return Ok(());
    }
    if state.abort_owed {
        state.abort_owed = false;
        if let Some(length) = write_abort(&state.abort_id, abort::UNDELIVERABLE, &mut state.control)
        {
            state.control_port = state.abort_port;
            state
                .control_box
                .send(syscalls, state.control_port, &state.control, length)?;
        }
    } else if state.credit_owed > 0 && state.response.live {
        let id = current_id(state);
        if let Some(length) = write_credit(&id, state.credit_owed, &mut state.control) {
            state.credit_owed = 0;
            state.control_port = state.exchange_port;
            state
                .control_box
                .send(syscalls, state.control_port, &state.control, length)?;
        }
    }
    Ok(())
}

/// Ask for the next pass when work this step left behind can now move and
/// nothing else would wake the adapter for it: held calls that stopped for
/// reply room this step freed, a call left unread for the same reason, or a
/// credit owed behind an abort that has just left. A record or reply a port
/// refused waits for that port to drain, and new input wakes the adapter, so
/// neither needs arming.
fn arm_wake(state: &State, syscalls: &SyscallTable, room_for_held: bool) {
    let room = state.staged + COMPLETION_FRAME + PAYLOAD_BYTES <= state.replies.len();
    let boxes_clear = !state.outbound_box.holding() && !state.control_box.holding();
    let waiting = (room && !room_for_held && state.held.iter().any(|held| held.live))
        || (room && wire::has_input(syscalls, state.request_in))
        || (boxes_clear && (state.abort_owed || (state.credit_owed > 0 && state.response.live)));
    if waiting {
        // SAFETY: the table is the one the loader handed this module.
        unsafe { dev_wake_self(syscalls) };
    }
}

fluxor_rt::wasm_entry!();
