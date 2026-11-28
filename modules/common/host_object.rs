//! Host objects: script objects whose identity is an embedder's handle.
//!
//! An embedder that keeps state of its own — a document's nodes, say — can
//! hand a program objects that stand for it. Such an object is an ordinary,
//! extensible object to the program; to the engine it carries an index and a
//! generation into this registry, and the registry entry names the
//! embedder's resource by an opaque token.
//!
//! Three rules hold, and are what the registry is for.
//!
//! - **Identity.** One live entry has at most one object. Asking for the
//!   object of a handle answers the same object for as long as that object
//!   lives, so `a === parent.firstChild` holds when it should.
//! - **Reachability.** An entry is alive while the embedder holds it, while
//!   its object is reachable from the program, or while a live entry keeps it
//!   alive by the embedder's own edges (a parent its children, a child its
//!   parent). The embedder states its edges through a trace function the
//!   collector calls once marking has drained; an entry reached that way has
//!   its object shaded, so what the program put on it survives with it.
//! - **Death.** An entry none of those reach dies at the end of marking. Its
//!   object is reclaimed with the rest of the garbage, and the entry waits on
//!   the registry until the embedder drains it, frees its resource, and the
//!   handle goes stale for good.
//!
//! The registry is caller storage, fixed in size, like every other table the
//! engine borrows: a deployment that attaches none pays nothing but the
//! branch that finds none attached. Nothing here holds a pointer; the trace
//! function is the embedder's, handed in each time it is needed.

use core::ffi::c_void;

use crate::heap::Heap;
use crate::value::{Handle, Value};

/// Classes one registry may name: a prototype each.
pub const MAX_CLASSES: usize = 8;

/// Entries one trace call may report before it is called again from where it
/// stopped.
const TRACE_CHUNK: usize = 16;

/// Entries the trace keeps on its own stack before it falls back to another
/// scan of the table.
const TRACE_STACK: usize = 32;

/// The embedder's edges: write into `out` the packed handles of the entries
/// the one whose token is `token` keeps alive, starting at its `from`th, and
/// answer how many were written. A call that fills `out` is made again from
/// where it stopped.
///
/// It runs while a collection is open, so it reads the embedder's state and
/// changes nothing: no entry is opened, held or released from inside it.
pub type TraceFn = fn(*mut c_void, u64, u32, &mut [u64]) -> usize;

/// Bits of an entry's state.
pub mod flag {
    /// The entry names a resource.
    pub const LIVE: u8 = 1 << 0;
    /// The embedder holds the entry: a root, whatever the program holds.
    pub const HELD: u8 = 1 << 1;
    /// A live entry reached this entry by an edge, during this collection.
    pub const REACHED: u8 = 1 << 2;
    /// This entry's own edges have been followed, during this collection.
    pub const TRACED: u8 = 1 << 3;
    /// Nothing reached the entry: it waits for the embedder to drain it.
    pub const DEAD: u8 = 1 << 4;
}

/// Why the registry refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostError {
    /// Every entry is in use.
    Full,
    /// The handle names no live entry, or its generation is stale.
    Stale,
    /// The class is not one the registry has a prototype for.
    Class,
}

/// One entry of the registry.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    /// The embedder's own name for the resource, opaque here.
    pub token: u64,
    /// The object that stands for the entry, while it has one.
    pub wrapper: Handle,
    /// Advances when the entry is freed, skipping zero, so a handle kept past
    /// its resource's life names nothing.
    pub generation: u32,
    pub class: u8,
    pub flags: u8,
}

impl Slot {
    pub const EMPTY: Self = Self {
        token: 0,
        wrapper: Handle::new(Handle::NONE_INDEX, 0),
        generation: 1,
        class: 0,
        flags: 0,
    };

    const fn has_wrapper(&self) -> bool {
        self.wrapper.index != Handle::NONE_INDEX
    }
}

/// A handle as one number: the index above the generation. The generation
/// of a live entry is never zero, so no handle packs to zero.
pub const fn pack(index: u32, generation: u32) -> u64 {
    ((index as u64) << 32) | generation as u64
}

pub const fn unpack(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// The entries and the class prototypes, over caller storage that outlives
/// any one machine.
pub struct Registry<'a> {
    slots: &'a mut [Slot],
    prototypes: &'a mut [Value; MAX_CLASSES],
}

impl<'a> Registry<'a> {
    /// A registry over fresh storage: every entry free, no class defined.
    pub fn new(slots: &'a mut [Slot], prototypes: &'a mut [Value; MAX_CLASSES]) -> Self {
        for slot in slots.iter_mut() {
            *slot = Slot::EMPTY;
        }
        for prototype in prototypes.iter_mut() {
            *prototype = Value::UNDEFINED;
        }
        Self { slots, prototypes }
    }

    /// Take up storage a registry was already using, with its entries and
    /// prototypes as they were left: a node opened on one step is the same
    /// node on the next.
    pub fn adopt(slots: &'a mut [Slot], prototypes: &'a mut [Value; MAX_CLASSES]) -> Self {
        Self { slots, prototypes }
    }

    /// Open an entry for a resource of `class` the embedder names `token`,
    /// answering its handle. The entry has no object yet; the embedder holds
    /// it or wraps it before the next collection, or it dies there.
    pub fn open(&mut self, class: u8, token: u64) -> Result<u64, HostError> {
        if usize::from(class) >= MAX_CLASSES {
            return Err(HostError::Class);
        }
        let mut index = 0usize;
        while index < self.slots.len() {
            if let Some(slot) = self.slots.get_mut(index) {
                if slot.flags == 0 {
                    slot.token = token;
                    slot.class = class;
                    slot.wrapper = Slot::EMPTY.wrapper;
                    slot.flags = flag::LIVE;
                    let index = u32::try_from(index).map_err(|_| HostError::Full)?;
                    return Ok(pack(index, slot.generation));
                }
            }
            index += 1;
        }
        Err(HostError::Full)
    }

    /// The live entry a handle names. A dead entry is not live: nothing the
    /// program holds reaches it, and it is waiting to be drained.
    fn live(&self, handle: u64) -> Result<usize, HostError> {
        let (index, generation) = unpack(handle);
        let slot = self.slots.get(index as usize).ok_or(HostError::Stale)?;
        if slot.generation != generation || slot.flags & flag::LIVE == 0 {
            return Err(HostError::Stale);
        }
        if slot.flags & flag::DEAD != 0 {
            return Err(HostError::Stale);
        }
        Ok(index as usize)
    }

    /// The class and token of a live entry.
    pub fn token(&self, handle: u64) -> Result<(u8, u64), HostError> {
        let index = self.live(handle)?;
        let slot = self.slots.get(index).ok_or(HostError::Stale)?;
        Ok((slot.class, slot.token))
    }

    /// Hold an entry, or let it go: a held entry is a root.
    ///
    /// Not while a collection is open: what reaches what is fixed for its
    /// length, for the embedder as for the program.
    pub fn hold(&mut self, handle: u64, held: bool) -> Result<(), HostError> {
        let index = self.live(handle)?;
        let slot = self.slots.get_mut(index).ok_or(HostError::Stale)?;
        if held {
            slot.flags |= flag::HELD;
        } else {
            slot.flags &= !flag::HELD;
        }
        Ok(())
    }

    /// Entries in use, dead ones waiting to be drained among them.
    pub fn in_use(&self) -> usize {
        self.slots.iter().filter(|slot| slot.flags != 0).count()
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Hand the embedder the entries that died, as `(handle, token)`, and
    /// free them: each handle is stale from here on. Answers how many were
    /// written; a call that fills `out` leaves the rest for the next.
    pub fn drain_dead(&mut self, out: &mut [(u64, u64)]) -> usize {
        let mut written = 0usize;
        let mut index = 0usize;
        while index < self.slots.len() && written < out.len() {
            if let Some(slot) = self.slots.get_mut(index) {
                if slot.flags & flag::DEAD != 0 {
                    if let Some(entry) = out.get_mut(written) {
                        *entry = (
                            pack(u32::try_from(index).unwrap_or(0), slot.generation),
                            slot.token,
                        );
                        written += 1;
                    }
                    free(slot);
                }
            }
            index += 1;
        }
        written
    }

    /// Free a live entry the embedder is done with, whatever reaches it. Its
    /// object, if it has one, stays an ordinary object that no longer names
    /// anything: every native refuses it as stale.
    pub fn release(&mut self, handle: u64) -> Result<u64, HostError> {
        let index = self.live(handle)?;
        let slot = self.slots.get_mut(index).ok_or(HostError::Stale)?;
        let token = slot.token;
        free(slot);
        Ok(token)
    }

    // The machine's side: identity, roots and collection.

    pub(crate) fn prototype(&self, class: u8) -> Option<Value> {
        let prototype = *self.prototypes.get(usize::from(class))?;
        prototype.is_object().then_some(prototype)
    }

    pub(crate) fn set_prototype(&mut self, class: u8, prototype: Value) -> Result<(), HostError> {
        let slot = self
            .prototypes
            .get_mut(usize::from(class))
            .ok_or(HostError::Class)?;
        *slot = prototype;
        Ok(())
    }

    /// The prototypes are the registry's only strong references.
    pub(crate) fn roots(&self, out: &mut [Handle]) -> usize {
        let mut written = 0usize;
        for prototype in self.prototypes.iter() {
            if prototype.is_object() {
                if let Some(slot) = out.get_mut(written) {
                    *slot = prototype.as_handle();
                }
                written += 1;
            }
        }
        written
    }

    /// The object a live entry has, and where it is in the table.
    pub(crate) fn wrapper(&self, handle: u64) -> Result<(usize, Option<Handle>), HostError> {
        let index = self.live(handle)?;
        let slot = self.slots.get(index).ok_or(HostError::Stale)?;
        Ok((index, slot.has_wrapper().then_some(slot.wrapper)))
    }

    pub(crate) fn set_wrapper(&mut self, index: usize, wrapper: Handle) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.wrapper = wrapper;
        }
    }

    /// Whether `object`, carrying `index` and `generation`, is the object of
    /// a live entry: a copy of the bits on another object is not.
    pub(crate) fn owns(&self, index: u32, generation: u32, object: Handle) -> bool {
        self.slots.get(index as usize).is_some_and(|slot| {
            slot.generation == generation
                && slot.flags & flag::LIVE != 0
                && slot.flags & flag::DEAD == 0
                && slot.wrapper == object
        })
    }

    /// Follow the embedder's edges once the heap's grey cells have drained.
    ///
    /// Every live entry that is held, reached by an edge, or whose object
    /// the heap marked has its own edges followed once, and every entry those
    /// reach has its object shaded. Answers the entries visited and whether
    /// anything was shaded: marking goes on while it was, and this runs again
    /// when it drains, until a pass shades nothing.
    ///
    /// The work is the live entries and their edges, once each per
    /// collection, plus one scan of the table per pass.
    pub(crate) fn trace(
        &mut self,
        heap: &mut Heap<'_>,
        context: *mut c_void,
        trace: Option<TraceFn>,
    ) -> (u32, bool) {
        let mut visited = 0u32;
        let mut shaded = false;
        loop {
            let mut progressed = false;
            let mut index = 0usize;
            while index < self.slots.len() {
                let start = self.slots.get(index).is_some_and(|slot| {
                    slot.flags & flag::LIVE != 0
                        && slot.flags & (flag::TRACED | flag::DEAD) == 0
                        && (slot.flags & (flag::HELD | flag::REACHED) != 0
                            || (slot.has_wrapper() && heap.marked(slot.wrapper)))
                });
                if start {
                    let mut stack = [0u32; TRACE_STACK];
                    stack[0] = u32::try_from(index).unwrap_or(0);
                    let mut depth = 1usize;
                    while depth > 0 {
                        depth -= 1;
                        let at = stack.get(depth).copied().unwrap_or(0) as usize;
                        let Some(slot) = self.slots.get_mut(at) else {
                            continue;
                        };
                        if slot.flags & flag::TRACED != 0 {
                            continue;
                        }
                        slot.flags |= flag::TRACED | flag::REACHED;
                        visited = visited.saturating_add(1);
                        progressed = true;
                        if slot.has_wrapper() && !heap.marked(slot.wrapper) {
                            heap.shade(slot.wrapper);
                            shaded = true;
                        }
                        let token = slot.token;
                        let Some(trace) = trace else {
                            continue;
                        };
                        let mut from = 0u32;
                        loop {
                            let mut edges = [0u64; TRACE_CHUNK];
                            let count = trace(context, token, from, &mut edges).min(TRACE_CHUNK);
                            for &edge in edges.get(..count).unwrap_or(&[]) {
                                let Ok(child) = self.live(edge) else {
                                    continue;
                                };
                                let Some(target) = self.slots.get_mut(child) else {
                                    continue;
                                };
                                if target.flags & flag::TRACED != 0 {
                                    continue;
                                }
                                target.flags |= flag::REACHED;
                                visited = visited.saturating_add(1);
                                if let Some(entry) = stack.get_mut(depth) {
                                    *entry = u32::try_from(child).unwrap_or(0);
                                    depth += 1;
                                }
                                // A full stack leaves the entry marked
                                // reached, and the next scan starts there.
                            }
                            if count < TRACE_CHUNK {
                                break;
                            }
                            from = from.saturating_add(u32::try_from(count).unwrap_or(0));
                        }
                    }
                }
                index += 1;
            }
            if !progressed {
                break;
            }
        }
        (visited, shaded)
    }

    /// Settle the collection's verdict, once tracing has shaded nothing more:
    /// every live entry nothing reached dies, and its object goes with the
    /// rest of the garbage. The others start the next collection unmarked.
    pub(crate) fn sweep(&mut self) -> u32 {
        let mut died = 0u32;
        for slot in self.slots.iter_mut() {
            if slot.flags & flag::LIVE == 0 || slot.flags & flag::DEAD != 0 {
                continue;
            }
            if slot.flags & flag::TRACED == 0 {
                slot.flags |= flag::DEAD;
                slot.wrapper = Slot::EMPTY.wrapper;
                died += 1;
            }
            slot.flags &= !(flag::TRACED | flag::REACHED);
        }
        died
    }
}

fn free(slot: &mut Slot) {
    let generation = match slot.generation.wrapping_add(1) {
        0 => 1,
        next => next,
    };
    *slot = Slot {
        generation,
        ..Slot::EMPTY
    };
}
