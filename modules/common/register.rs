//! The capability register, as a table both ends of the seam read.
//!
//! `docs/reference/capability-register.md` names every interface a
//! deployment may grant and every member of each. This file is that page as
//! code: for an interface, its members, each with the name a program calls
//! it by, how it is served, and the method number the adapter that serves
//! the interface knows it as. The shell reads it to build the namespaces a
//! grant admits; the router reads it to turn the binding an isolate called
//! into the method an adapter answers to. Two readers of one table cannot
//! disagree about what a member is called.
//!
//! Names are held inline rather than borrowed: a module image takes no
//! relocations, so a table of static references would not survive loading.
//!
//! Nothing here is borrowed from elsewhere in the tree: this file names no
//! other, so a module mounts it on its own. A member says whether it is a
//! snapshot rather than naming `binding::Class`, and the one reader that
//! builds bindings makes that into a class. The register is a page of facts,
//! and a page of facts should not drag a machine behind it.

/// What separates an interface from its member in the name both ends digest.
/// Excluded from both parts by the grammar `capability.rs` holds, so the
/// join is unambiguous and one entry of a grant list splits exactly once.
pub const SEPARATOR: u8 = b'#';

/// The longest interface and member a name may be built from. A name longer
/// than either is refused rather than truncated: two capabilities sharing a
/// prefix must not share an identity.
///
/// Sixty-four rather than thirty-two because a versioned WASI name reaches
/// the smaller figure exactly -- `wasi:http/outgoing-handler@0.2.0` is
/// thirty-two characters -- and a bound a real name sits on is a bound that
/// refuses the next one for no reason anybody chose.
pub const MAX_INTERFACE: usize = 64;
pub const MAX_MEMBER: usize = 32;

/// Members one interface may have.
pub const MAX_MEMBERS: usize = 8;

/// The longest grant list a deployment can state.
///
/// A module parameter's length is one byte on the wire, so this is every
/// byte that can reach a module however much room it makes for them, and a
/// longer list does not arrive cut short -- the length wraps, and what lands
/// is not what was written. The bound is stated at the true figure so that
/// the isolate and the router hold the same text, which is the whole basis
/// on which one numbers a binding and the other names it.
pub const GRANTS_BYTES: usize = 255;

/// One member of an interface: the name a program calls it by, how it is
/// served, and the method number the adapter knows it as.
/// The longest member name a register entry holds: the fixed table's names
/// and those a deployment declares (`declared`).
pub const MEMBER_NAME: usize = 16;

#[derive(Clone, Copy)]
pub struct Member {
    pub name: [u8; MEMBER_NAME],
    pub name_length: usize,
    /// Whether the host supplies this member's value at the task boundary
    /// rather than answering a call for it. A snapshot is read with no call
    /// and no channel round trip; everything else is a call.
    pub snapshot: bool,
    pub method: u32,
}

impl Member {
    pub const EMPTY: Self = Self {
        name: [0; MEMBER_NAME],
        name_length: 0,
        snapshot: false,
        method: 0,
    };

    /// A member called `name`, which is at most `MEMBER_NAME` bytes: a
    /// longer one is cut to nothing, so it can never match a call.
    const fn new(name: &[u8], snapshot: bool, method: u32) -> Self {
        let mut held = [0u8; MEMBER_NAME];
        let length = if name.len() <= MEMBER_NAME {
            name.len()
        } else {
            0
        };
        let mut at = 0;
        while at < length {
            held[at] = name[at];
            at += 1;
        }
        Self {
            name: held,
            name_length: length,
            snapshot,
            method,
        }
    }

    pub fn name(&self) -> &[u8] {
        self.name.get(..self.name_length).unwrap_or(&[])
    }
}

/// The members of an interface, by the identifier the register names it by.
/// An interface the register does not hold has none.
///
/// A clock is a fact supplied at a task boundary, so its `now` is a snapshot
/// and a program reads it with no call. Everything else is a call.
pub fn members(interface: &[u8]) -> ([Member; MAX_MEMBERS], usize) {
    let mut out = [Member::EMPTY; MAX_MEMBERS];
    let count = match interface {
        b"wasi:clocks/wall-clock" => {
            out[0] = Member::new(b"now", true, 0);
            // Waiting is a call: the adapter holds it until the delay has
            // passed, and the promise it answers is what a timer is built on.
            out[1] = Member::new(b"sleep", false, 1);
            2
        }
        b"wasi:random/random" => {
            out[0] = Member::new(b"random", false, 0);
            1
        }
        b"wasi:http/outgoing-handler" => {
            out[0] = Member::new(b"send", false, 0);
            out[1] = Member::new(b"status", false, 1);
            out[2] = Member::new(b"headers", false, 2);
            out[3] = Member::new(b"read", false, 3);
            out[4] = Member::new(b"close", false, 4);
            out[5] = Member::new(b"origins", false, 5);
            6
        }
        b"phasor:net/websocket" => {
            out[0] = Member::new(b"open", false, 0);
            out[1] = Member::new(b"send", false, 1);
            out[2] = Member::new(b"receive", false, 2);
            out[3] = Member::new(b"close", false, 3);
            out[4] = Member::new(b"origin", false, 4);
            5
        }
        b"wasi:sockets/tcp" => {
            out[0] = Member::new(b"connect", false, 0);
            out[1] = Member::new(b"send", false, 1);
            out[2] = Member::new(b"receive", false, 2);
            out[3] = Member::new(b"close", false, 3);
            out[4] = Member::new(b"endpoint", false, 4);
            5
        }
        b"wasi:filesystem/types" => {
            out[0] = Member::new(b"read", false, 0);
            out[1] = Member::new(b"write", false, 1);
            out[2] = Member::new(b"open", false, 4);
            out[3] = Member::new(b"readAt", false, 5);
            out[4] = Member::new(b"close", false, 6);
            out[5] = Member::new(b"size", false, 7);
            6
        }
        b"phasor:store/keyvalue" => {
            out[0] = Member::new(b"read", false, 0);
            out[1] = Member::new(b"write", false, 1);
            out[2] = Member::new(b"list", false, 2);
            out[3] = Member::new(b"delete", false, 3);
            out[4] = Member::new(b"open", false, 4);
            out[5] = Member::new(b"readAt", false, 5);
            6
        }
        _ => 0,
    };
    (out, count)
}

/// Bytes of the longest namespace word below.
pub const NAMESPACE_MAX: usize = 16;

/// The global a host that surfaces grants puts an interface's members under:
/// the word a person grants it by. An interface the register does not hold
/// has none, and is not surfaced.
///
/// Answered by value rather than as a borrowed slice: a `match` returning
/// literals is a table of pointers, which a loaded module has no relocations
/// for.
pub fn namespace(interface: &[u8]) -> ([u8; NAMESPACE_MAX], usize) {
    match interface {
        b"wasi:clocks/wall-clock" => (*b"clock\0\0\0\0\0\0\0\0\0\0\0", 5),
        b"wasi:random/random" => (*b"entropy\0\0\0\0\0\0\0\0\0", 7),
        b"phasor:store/keyvalue" => (*b"store\0\0\0\0\0\0\0\0\0\0\0", 5),
        b"wasi:filesystem/types" => (*b"fs\0\0\0\0\0\0\0\0\0\0\0\0\0\0", 2),
        b"wasi:sockets/tcp" => (*b"net\0\0\0\0\0\0\0\0\0\0\0\0\0", 3),
        b"wasi:http/outgoing-handler" => (*b"http\0\0\0\0\0\0\0\0\0\0\0\0", 4),
        b"phasor:net/websocket" => (*b"websocket\0\0\0\0\0\0\0", 9),
        _ => ([0; NAMESPACE_MAX], 0),
    }
}

/// The member an interface has under `name`, or nothing when the register
/// holds no such interface or the interface has no such member.
pub fn member_of(interface: &[u8], name: &[u8]) -> Option<Member> {
    let (table, count) = members(interface);
    table
        .get(..count)?
        .iter()
        .copied()
        .find(|member| member.name() == name)
}

/// The entries of a grant list, in order.
///
/// A deployment states what it grants as text: `<interface>#<member>`
/// entries separated by commas, with whatever space it likes around them.
/// The isolate admits a binding for each and the router maps each back to a
/// method, so both walk the text with this one function: an entry one of
/// them could read and the other could not would be a grant that was
/// admitted and could never be served, or the reverse.
///
/// `visit` is called with the interface and the member of every entry that
/// has both. An entry without the separator is not a grant and is passed
/// over; nothing here checks the grammar, which is the digest's business.
pub fn grants(names: &[u8], mut visit: impl FnMut(&[u8], &[u8])) {
    let mut at = 0usize;
    while at < names.len() {
        let mut end = at;
        while end < names.len() && names.get(end).copied().unwrap_or(b',') != b',' {
            end += 1;
        }
        let entry = trimmed(names.get(at..end).unwrap_or(&[]));
        if !entry.is_empty() {
            let mut cut = 0usize;
            while cut < entry.len() && entry.get(cut).copied().unwrap_or(0) != SEPARATOR {
                cut += 1;
            }
            if cut < entry.len() {
                visit(
                    entry.get(..cut).unwrap_or(&[]),
                    entry.get(cut + 1..).unwrap_or(&[]),
                );
            }
        }
        at = end + 1;
    }
}

/// `entry` without the spaces and tabs around it.
fn trimmed(entry: &[u8]) -> &[u8] {
    let mut start = 0usize;
    while start < entry.len() && matches!(entry.get(start).copied(), Some(b' ') | Some(b'\t')) {
        start += 1;
    }
    let mut end = entry.len();
    while end > start && matches!(entry.get(end - 1).copied(), Some(b' ') | Some(b'\t')) {
        end -= 1;
    }
    entry.get(start..end).unwrap_or(&[])
}

/// The longest table of embedder interfaces a deployment can declare
/// (`interfaces`): several interfaces' members, so more than one parameter
/// entry, and carried chunked.
pub const DECLARED_BYTES: usize = 512;

/// Every member of every interface a deployment declares, in order.
///
/// An embedder -- a document engine, a shell, any host with its own state --
/// serves interfaces this register has no entry for. A deployment states
/// them as text, the same text to the isolate and to the router:
///
/// ```text
/// <interface>[@<word>]=<member>:<method>:<class>,...[;<interface>...]
/// prism:model=state:0:snapshot,commit:1:async,next:2:async
/// ```
///
/// `class` is `async` (a call, answered through the router) or `snapshot` (a
/// value the host supplies at the task boundary, read with no call). `word`
/// is the global a host that surfaces grants puts the members under; without
/// one it is the interface's last segment (`model` above). An interface the
/// register already holds cannot be declared again: its members are the
/// register's. A malformed entry, or a member name longer than
/// `MEMBER_NAME`, is passed over -- `declared_ok` says whether any was.
///
/// `visit` is called with the interface, its word and each member.
pub fn declared(table: &[u8], mut visit: impl FnMut(&[u8], &[u8], Member)) {
    let mut at = 0usize;
    while at < table.len() {
        let mut end = at;
        while end < table.len() && table.get(end).copied() != Some(b';') {
            end += 1;
        }
        let entry = trimmed(table.get(at..end).unwrap_or(&[]));
        if let Some((interface, word, list)) = split_declaration(entry) {
            if members(interface).1 == 0 {
                each_field(list, b',', |field| {
                    if let Some(member) = declared_member(field) {
                        visit(interface, word, member);
                    }
                });
            }
        }
        at = end + 1;
    }
}

/// Whether every entry of a declared table reads: a deployment whose table
/// has a typo learns so rather than finding a member quietly missing.
pub fn declared_ok(table: &[u8]) -> bool {
    let mut ok = true;
    each_field(table, b';', |entry| {
        match split_declaration(trimmed(entry)) {
            Some((interface, _, list)) if members(interface).1 == 0 => {
                each_field(list, b',', |field| {
                    if declared_member(field).is_none() {
                        ok = false;
                    }
                });
            }
            _ => ok = false,
        }
    });
    ok
}

/// A member, from the register or else from what the deployment declared.
pub fn lookup(table: &[u8], interface: &[u8], name: &[u8]) -> Option<Member> {
    if members(interface).1 != 0 {
        return member_of(interface, name);
    }
    let mut found = None;
    declared(table, |declared_interface, _, member| {
        if found.is_none() && declared_interface == interface && member.name() == name {
            found = Some(member);
        }
    });
    found
}

/// Whether `interface` is one the deployment declared, not the register's.
pub fn is_declared(table: &[u8], interface: &[u8]) -> bool {
    let mut seen = false;
    declared(table, |declared_interface, _, _| {
        seen |= declared_interface == interface
    });
    seen
}

/// The global an interface's members are surfaced under: the register's
/// word, else the one the deployment declared.
pub fn word(table: &[u8], interface: &[u8]) -> ([u8; NAMESPACE_MAX], usize) {
    let fixed = namespace(interface);
    if fixed.1 != 0 {
        return fixed;
    }
    let mut out = ([0u8; NAMESPACE_MAX], 0usize);
    declared(table, |declared_interface, word, _| {
        if out.1 == 0 && declared_interface == interface && word.len() <= NAMESPACE_MAX {
            if let Some(room) = out.0.get_mut(..word.len()) {
                room.copy_from_slice(word);
                out.1 = word.len();
            }
        }
    });
    out
}

/// `<interface>[@<word>]=<members>` as its three parts.
fn split_declaration(entry: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let equals = entry.iter().position(|&b| b == b'=')?;
    let head = trimmed(entry.get(..equals)?);
    let list = entry.get(equals + 1..)?;
    let (interface, word) = match head.iter().position(|&b| b == b'@') {
        Some(at) => (trimmed(head.get(..at)?), trimmed(head.get(at + 1..)?)),
        None => {
            let last = head
                .iter()
                .rposition(|&b| b == b':' || b == b'/')
                .map_or(0, |at| at + 1);
            (head, head.get(last..)?)
        }
    };
    let word_ok = !word.is_empty()
        && word.len() <= NAMESPACE_MAX
        && word.first().is_some_and(u8::is_ascii_alphabetic)
        && word.iter().all(u8::is_ascii_alphanumeric);
    if interface.is_empty() || interface.len() > MAX_INTERFACE || !word_ok {
        return None;
    }
    Some((interface, word, list))
}

/// `<member>:<method>:<class>` as a member.
fn declared_member(field: &[u8]) -> Option<Member> {
    let field = trimmed(field);
    let first = field.iter().position(|&b| b == b':')?;
    let rest = field.get(first + 1..)?;
    let second = rest.iter().position(|&b| b == b':')?;
    let name = trimmed(field.get(..first)?);
    let method = trimmed(rest.get(..second)?);
    let class = trimmed(rest.get(second + 1..)?);
    if name.is_empty()
        || name.len() > MEMBER_NAME
        || !name.first().is_some_and(u8::is_ascii_alphabetic)
        || !name.iter().all(u8::is_ascii_alphanumeric)
        || method.is_empty()
        || method.len() > 9
        || !method.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let mut number = 0u32;
    for &digit in method {
        number = number * 10 + u32::from(digit - b'0');
    }
    let snapshot = match class {
        b"snapshot" => true,
        b"async" => false,
        _ => return None,
    };
    Some(Member::new(name, snapshot, number))
}

/// Each `separator`-delimited field of `text`, untrimmed; empty fields are
/// passed over.
fn each_field(text: &[u8], separator: u8, mut visit: impl FnMut(&[u8])) {
    let mut at = 0usize;
    while at < text.len() {
        let mut end = at;
        while end < text.len() && text.get(end).copied() != Some(separator) {
            end += 1;
        }
        let field = text.get(at..end).unwrap_or(&[]);
        if !trimmed(field).is_empty() {
            visit(field);
        }
        at = end + 1;
    }
}
