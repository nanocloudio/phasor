//! Bytes between a module and its ports.
//!
//! Every fmod moves bytes the same three ways: it stages an input stream until
//! the writer hangs up, it reads fixed-width frames in whatever pieces they
//! arrive, and it pushes staged bytes out as the port takes them. This file is
//! those three, once. It holds no state of its own and knows nothing about
//! what a frame means: every buffer and every count is the caller's.
//!
//! It is one of the few common files that names the Fluxor ABI, and the only
//! one whose job is to hold the `unsafe` a syscall takes. A module mounts it
//! beside the SDK, so `crate::abi` and the poll constants resolve here as
//! they do in the module's own entry file.

use crate::abi::SyscallTable;

/// What staging an input stream found this step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Staged {
    /// Nothing arrived and the writer is still there.
    Idle,
    /// Bytes arrived, or were discarded past the buffer's end.
    Partial,
    /// The writer hung up: the stream is whole, as far as it will ever be.
    Complete,
}

/// Poll a port for `events`, answering the events that are ready.
fn ready(sys: &SyscallTable, port: i32, events: u32) -> u32 {
    // SAFETY: the table is the one the loader handed this module, live for
    // the module's lifetime, and `port` is a handle it resolved.
    let poll = unsafe { (sys.channel_poll)(port, events) };
    if poll <= 0 {
        return 0;
    }
    (poll as u32) & events
}

/// Read up to `into.len()` bytes from a port, answering how many arrived.
fn read(sys: &SyscallTable, port: i32, into: &mut [u8]) -> usize {
    // SAFETY: `into` is a live, writable slice of exactly the length passed,
    // and the port handle belongs to this module.
    let read = unsafe { (sys.channel_read)(port, into.as_mut_ptr(), into.len()) };
    if read <= 0 {
        return 0;
    }
    usize::try_from(read).unwrap_or(0).min(into.len())
}

/// A write its port refused for good: larger than the port's ring, length
/// prefix included, so no drain will ever make room for it. It carries the
/// port's answer, and the module that meets it faults with that answer
/// rather than wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refused(pub i32);

impl From<Refused> for fluxor_rt::StepReturn {
    fn from(refused: Refused) -> Self {
        Self::error(refused.0)
    }
}

/// Write `from` to a port as one record, answering how many bytes it took:
/// all of them, or none while the port is full.
fn write(sys: &SyscallTable, port: i32, from: &[u8]) -> Result<usize, Refused> {
    // SAFETY: `from` is a live slice of exactly the length passed, and the
    // port handle belongs to this module.
    let written = unsafe { (sys.channel_write)(port, from.as_ptr(), from.len()) };
    if written == crate::abi::kernel_abi::answer::INVALID {
        return Err(Refused(written));
    }
    if written <= 0 {
        return Ok(0);
    }
    Ok(usize::try_from(written).unwrap_or(0).min(from.len()))
}

/// Write `from` as a stream, answering how many bytes the port took: as many
/// as its ring has room for, a record at a time, so none of it waits on a
/// ring smaller than the whole. Asking for the room is what arms the wake
/// for more once the ring has filled. A mailbox, which has no ring to
/// measure, is offered all of it, and a refusal is what wakes the writer
/// once it drains.
fn write_stream(sys: &SyscallTable, port: i32, from: &[u8]) -> Result<usize, Refused> {
    let mut sent = 0usize;
    while sent < from.len() {
        let rest = from.get(sent..).unwrap_or(&[]);
        // SAFETY: the table is the one the loader handed this module, and
        // the port handle belongs to it.
        let room = unsafe { fluxor_rt::dev_channel_writable(sys, port) };
        let take = match usize::try_from(room) {
            Ok(room) if room > 0 => rest.len().min(room),
            _ if sent > 0 => break,
            _ => rest.len(),
        };
        let took = write(sys, port, rest.get(..take).unwrap_or(rest))?;
        if took == 0 {
            break;
        }
        sent += took;
    }
    Ok(sent)
}

/// Stage an input stream until the writer hangs up.
///
/// `filled` is how much of `buffer` holds the stream so far. A stream larger
/// than the buffer sets `overflowed` and is drained, never truncated: the
/// caller refuses it whole. Each call takes all that is waiting, so the
/// answer is `Complete` on the step that sees the hang-up behind the last
/// bytes.
pub fn stage_stream(
    sys: &SyscallTable,
    port: i32,
    buffer: &mut [u8],
    filled: &mut usize,
    overflowed: &mut bool,
) -> Staged {
    let mut events = ready(sys, port, crate::POLL_IN | crate::POLL_HUP);
    let mut moved = false;
    // Everything waiting is taken now: the write that woke this step is the
    // only wake it gets, so bytes left behind, or a hang-up behind them,
    // would never be seen.
    while events & crate::POLL_IN != 0 {
        let offset = (*filled).min(buffer.len());
        let taken = match buffer.get_mut(offset..) {
            Some(room) if !room.is_empty() => {
                let taken = read(sys, port, room);
                *filled = offset + taken;
                taken
            }
            _ => {
                *overflowed = true;
                let mut discard = [0u8; 64];
                read(sys, port, &mut discard)
            }
        };
        if taken == 0 {
            break;
        }
        moved = true;
        events = ready(sys, port, crate::POLL_IN | crate::POLL_HUP);
    }
    if events & crate::POLL_HUP != 0 && events & crate::POLL_IN == 0 {
        Staged::Complete
    } else if moved {
        Staged::Partial
    } else {
        Staged::Idle
    }
}

/// Read whatever is waiting on a port into `into`, answering how many bytes
/// arrived. A rolling record stream is staged this way: the caller drains
/// whole records and keeps the rest.
pub fn read_available(sys: &SyscallTable, port: i32, into: &mut [u8]) -> usize {
    if port < 0 || into.is_empty() || ready(sys, port, crate::POLL_IN) == 0 {
        return 0;
    }
    read(sys, port, into)
}

/// Read into `into` until it is full or the port has nothing more waiting,
/// answering how many bytes arrived. Bytes a writer sent in pieces arrive as
/// several records, and the write that woke this step is the only wake it
/// gets: what is waiting is taken now, not left for a step that never comes.
fn read_waiting(sys: &SyscallTable, port: i32, into: &mut [u8]) -> usize {
    let mut got = 0usize;
    while got < into.len() && ready(sys, port, crate::POLL_IN) != 0 {
        let taken = read(sys, port, into.get_mut(got..).unwrap_or(&mut []));
        if taken == 0 {
            break;
        }
        got += taken;
    }
    got
}

/// Read one fixed-width frame in pieces. `filled` is how much of `frame` has
/// arrived; the answer is `true` once the frame is whole.
pub fn take_frame(sys: &SyscallTable, port: i32, frame: &mut [u8], filled: &mut usize) -> bool {
    if port < 0 {
        return false;
    }
    if ready(sys, port, crate::POLL_IN) == 0 {
        return false;
    }
    let offset = (*filled).min(frame.len());
    let Some(room) = frame.get_mut(offset..) else {
        return false;
    };
    if room.is_empty() {
        return true;
    }
    *filled = offset + read_waiting(sys, port, room);
    *filled == frame.len()
}

/// Take a payload of exactly `length` bytes, in whatever pieces it arrives.
///
/// A payload follows the fixed frame that declares it, on the same port. It
/// is not a record of its own: until every byte of it is here, the frame it
/// belongs to has not been answered.
pub fn take_payload(
    sys: &SyscallTable,
    port: i32,
    into: &mut [u8],
    filled: &mut usize,
    length: usize,
) -> bool {
    if *filled >= length {
        return true;
    }
    let wanted = length.min(into.len());
    let Some(rest) = into.get_mut(*filled..wanted) else {
        return true;
    };
    let read = if port < 0 {
        0
    } else {
        read_waiting(sys, port, rest)
    };
    *filled += read;
    *filled >= wanted
}

/// Push `bytes[written..staged]` out as a stream, and forget them once they
/// are all gone: both counts return to zero when the port has taken
/// everything. The bytes leave in pieces as the port's ring has room, so the
/// reader must take frames in whatever pieces they arrive (`take_frame`).
/// `Err` when the port can never take them.
pub fn push_staged(
    sys: &SyscallTable,
    port: i32,
    bytes: &[u8],
    staged: &mut usize,
    written: &mut usize,
) -> Result<(), Refused> {
    if port < 0 || *written >= *staged {
        return Ok(());
    }
    if ready(sys, port, crate::POLL_OUT) == 0 {
        return Ok(());
    }
    let end = (*staged).min(bytes.len());
    let offset = (*written).min(end);
    let rest = bytes.get(offset..end).unwrap_or(&[]);
    let took = write_stream(sys, port, rest)?;
    *written = offset + took;
    if *written >= *staged {
        *written = 0;
        *staged = 0;
    }
    Ok(())
}

/// Push records staged back to back in `bytes`, one write each, for a
/// reader that takes each write as a record. `ends[..*count]` is where each
/// record ends and `*sent` how many have left; records leave in order while
/// the port takes them, and once every one has, `count`, `sent` and `staged`
/// all return to zero. `Err` when the port can never take the next.
pub fn push_staged_records(
    sys: &SyscallTable,
    port: i32,
    bytes: &[u8],
    ends: &[usize],
    count: &mut usize,
    sent: &mut usize,
    staged: &mut usize,
) -> Result<(), Refused> {
    if port < 0 {
        return Ok(());
    }
    while *sent < *count {
        let start = match sent.checked_sub(1) {
            Some(previous) => ends.get(previous).copied().unwrap_or(0),
            None => 0,
        };
        let end = ends.get(*sent).copied().unwrap_or(start).min(bytes.len());
        let record = bytes.get(start.min(end)..end).unwrap_or(&[]);
        if record.is_empty() {
            *sent += 1;
            continue;
        }
        if ready(sys, port, crate::POLL_OUT) == 0 || write(sys, port, record)? == 0 {
            return Ok(());
        }
        *sent += 1;
    }
    *count = 0;
    *sent = 0;
    *staged = 0;
    Ok(())
}

/// Push `bytes[written..]` out as a stream, advancing `written` by what the
/// port took: as much as its ring has room for, so a stream larger than the
/// ring leaves in pieces. The answer is `true` once everything has left;
/// nothing is reset. `Err` when the port can never take them.
pub fn push_progress(
    sys: &SyscallTable,
    port: i32,
    bytes: &[u8],
    written: &mut usize,
) -> Result<bool, Refused> {
    if *written >= bytes.len() {
        return Ok(true);
    }
    if port < 0 {
        return Ok(false);
    }
    if ready(sys, port, crate::POLL_OUT) == 0 {
        return Ok(false);
    }
    let offset = (*written).min(bytes.len());
    *written = offset + write_stream(sys, port, bytes.get(offset..).unwrap_or(&[]))?;
    Ok(*written >= bytes.len())
}

/// Write a whole slice in one call, or report that the port did not take it
/// yet. A record that must not be split goes through here. `Err` when the
/// port can never take it.
pub fn push_whole(sys: &SyscallTable, port: i32, bytes: &[u8]) -> Result<bool, Refused> {
    Ok(write(sys, port, bytes)? == bytes.len())
}

/// The exit code every fmod ends with: one little-endian `i32`, zero for
/// success. A port that is not wired counts as written.
pub fn push_exit(sys: &SyscallTable, port: i32, failed: bool) -> Result<bool, Refused> {
    if port < 0 {
        return Ok(true);
    }
    push_whole(sys, port, &i32::from(failed).to_le_bytes())
}

/// Whether an input port has hung up.
pub fn hung_up(sys: &SyscallTable, port: i32) -> bool {
    port >= 0 && ready(sys, port, crate::POLL_HUP) != 0
}

/// Whether an input port has bytes waiting.
pub fn has_input(sys: &SyscallTable, port: i32) -> bool {
    port >= 0 && ready(sys, port, crate::POLL_IN) != 0
}

/// Whether a parameter block is TLV-framed under `magic` and `version`.
///
/// # Safety
/// `params` must be valid for reads of `len` bytes, or null.
pub unsafe fn params_are_tlv(params: *const u8, len: usize, magic: u8, version: u8) -> bool {
    !params.is_null() && len >= 4 && *params == magic && *params.add(1) == version
}

/// The fields of a call's payload, which are length-prefixed rather than
/// separated.
///
/// A separator has to be a byte that cannot occur inside a field, and a call
/// carries both text that may hold U+0000 and bytes that may hold 0x00, so no
/// such byte exists. The frame states every length instead:
///
/// ```text
/// count: u16 LE, then for each field: length: u32 LE, bytes
/// ```
///
/// Answers how many fields were written into `out`, which is none when the
/// frame is malformed — a reader takes what the frame describes or nothing,
/// never a prefix it guessed at.
pub fn fields<'a>(payload: &'a [u8], out: &mut [&'a [u8]]) -> usize {
    let Some(head) = payload.get(..2) else {
        return 0;
    };
    let count = usize::from(u16::from_le_bytes([head[0], head[1]]));
    let mut at = 2usize;
    let mut taken = 0usize;
    while taken < count {
        let Some(header) = payload.get(at..at + 4) else {
            return 0;
        };
        let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        at += 4;
        let Some(bytes) = payload.get(at..at + length) else {
            return 0;
        };
        at += length;
        if let Some(slot) = out.get_mut(taken) {
            *slot = bytes;
        }
        taken += 1;
    }
    taken.min(out.len())
}
