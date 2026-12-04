//! The machine's side of host objects: the embedder's natives, the identity
//! map, and the collector's walk over the embedder's edges.
//!
//! The registry is in `crate::host_object`; this file is what the machine
//! does with it. An embedder attaches three things: the registry, a function
//! every native id from `native::HOST_BASE` up is dispatched to, and the
//! function that lists an entry's edges. All three are handed in by value on
//! every bring-up, so no table of function addresses exists anywhere in an
//! image: a module that loads without relocations can attach them.

use super::*;
use crate::host_object::{self, Registry, TraceFn};
use crate::realm::Entry;

/// The embedder's natives: called with its context, the machine, the id less
/// `native::HOST_BASE`, the receiver and the arguments.
///
/// It runs inside one instruction, on the host's stack, with the program
/// paused. It may allocate, read and write properties, open, wrap and hold
/// registry entries, and charge fuel for what it does; it must not run
/// program code (a listener runs as a job, see `enqueue_call`). What it
/// spends is not bounded by the slice: an embedder whose native does work
/// that grows with its own state charges it, so the step yields, and states
/// the bound that work has.
pub type HostFn =
    fn(*mut c_void, &mut Vm<'_, '_, '_, '_>, u32, Value, &[Value]) -> Result<Value, Completion>;

/// What an embedder is told when a function it delivered an event to throws:
/// its context, the machine, and what was thrown. It may read the value --
/// the message a console prints -- and must not run program code.
pub type ReportFn = fn(*mut c_void, &mut Vm<'_, '_, '_, '_>, Value);

/// What a host attaches for host objects.
///
/// The registry is held by value: it is two borrowed slices, so the
/// attachment stays covariant in its lifetime and can be handed to a bring-up
/// that builds the machine over shorter-lived storage of its own.
pub struct HostAttach<'a> {
    pub registry: Registry<'a>,
    /// Handed back to `call` and `trace`, and never read here.
    pub context: *mut c_void,
    pub call: HostFn,
    /// The embedder's edges; `None` for an embedder whose entries keep
    /// nothing alive but themselves.
    pub trace: Option<TraceFn>,
    /// Where an event listener's throw is reported; `None` drops it. Either
    /// way the throw ends that listener's job only.
    pub report: Option<ReportFn>,
}

impl<'a, 'u, 'h, 'atoms> Vm<'a, 'u, 'h, 'atoms> {
    /// Attach a host-object registry and the embedder's natives. A host
    /// attaches it on every bring-up, as it attaches the bindings.
    pub fn attach_host(&mut self, attach: HostAttach<'a>) {
        self.host = Some(attach);
    }

    /// The registry, for an embedder opening, holding or draining entries.
    pub fn host_registry(&mut self) -> Option<&mut Registry<'a>> {
        self.host.as_mut().map(|host| &mut host.registry)
    }

    /// Make the prototype every object of `class` takes, with `entries` on
    /// it: methods and accessors whose ids are `native::HOST_BASE` and up.
    ///
    /// Not while a collection is open, when nothing may be allocated.
    pub fn host_class(&mut self, class: u8, entries: &[Entry<'_>]) -> Result<Value, Completion> {
        if self.host.is_none() {
            return Err(self.throw_type_error());
        }
        let prototype = object::create(self.heap, Value::object(self.realm.object_prototype))
            .map_err(|_| Completion::HEAP_EXHAUSTED)?;
        crate::realm::install(
            self.heap,
            self.atoms,
            prototype,
            self.realm.function_prototype,
            entries,
        )
        .map_err(|_| Completion::HEAP_EXHAUSTED)?;
        let set = match self.host.as_mut() {
            Some(host) => host
                .registry
                .set_prototype(class, Value::object(prototype))
                .is_ok(),
            None => false,
        };
        if !set {
            return Err(self.throw_type_error());
        }
        Ok(Value::object(prototype))
    }

    /// The object that stands for a live entry: the same object every time
    /// while that object lives, and a new one, made here, when it has none.
    pub fn host_object(&mut self, handle: u64) -> Result<Value, Completion> {
        let found = match self.host.as_ref() {
            Some(host) => host
                .registry
                .wrapper(handle)
                .ok()
                .zip(host.registry.token(handle).ok()),
            None => None,
        };
        let Some(((index, wrapper), (class, _))) = found else {
            return Err(self.throw_type_error());
        };
        if let Some(wrapper) = wrapper {
            return Ok(Value::object(wrapper));
        }
        let prototype = self
            .host
            .as_ref()
            .and_then(|host| host.registry.prototype(class))
            .unwrap_or(Value::object(self.realm.object_prototype));
        let (entry, generation) = host_object::unpack(handle);
        let made = object::create_host(self.heap, prototype, entry, generation)
            .map_err(|_| Completion::HEAP_EXHAUSTED)?;
        if let Some(host) = self.host.as_mut() {
            host.registry.set_wrapper(index, made);
        }
        Ok(Value::object(made))
    }

    /// The handle of the entry `value` stands for, when it is the live
    /// object of one. Anything else — a plain object, an object whose entry
    /// was released, a value that is not an object — answers `None`.
    pub fn host_handle(&self, value: Value) -> Option<u64> {
        if !value.is_object() {
            return None;
        }
        let (index, generation) = object::host_entry(self.heap, value.as_handle()).ok()??;
        let host = self.host.as_ref()?;
        host.registry
            .owns(index, generation, value.as_handle())
            .then_some(host_object::pack(index, generation))
    }

    /// The class and token of the entry `value` stands for.
    pub fn host_token(&self, value: Value) -> Option<(u8, u64)> {
        let handle = self.host_handle(value)?;
        self.host.as_ref()?.registry.token(handle).ok()
    }

    /// The one value an embedder keeps on a host object, traced as the
    /// object's own: a listener, or a list of them.
    pub fn host_value(&self, value: Value) -> Value {
        if !value.is_object() {
            return Value::UNDEFINED;
        }
        object::host_value(self.heap, value.as_handle())
            .ok()
            .flatten()
            .unwrap_or(Value::UNDEFINED)
    }

    pub fn set_host_value(&mut self, object: Value, value: Value) -> Result<(), Completion> {
        if self.host_handle(object).is_none() {
            return Err(self.throw_type_error());
        }
        object::set_host_value(self.heap, object.as_handle(), value)
            .map_err(|_| Completion::MALFORMED)
    }

    /// Charge work a native did on the program's account: `units` comes off
    /// the fuel and off what is left of the slice, so a step that ran a
    /// costly native yields sooner.
    pub fn charge(&mut self, units: u64) {
        self.fuel = self.fuel.saturating_sub(units);
        self.slice = self.slice.saturating_sub(units);
    }

    /// Queue a call of `function` with one argument, to run as a job on this
    /// or a later turn: how an embedder delivers an event without running
    /// program code inside its own step. What the function throws ends that
    /// job only: it goes to the embedder's `report`, and the jobs after it
    /// still run, as a browser reports a listener's exception and goes on.
    pub fn enqueue_call(&mut self, function: Value, argument: Value) -> Result<(), Completion> {
        if !self.is_callable_value(function) {
            return Err(self.throw_type_error());
        }
        let job = Job {
            kind: JobKind::Task,
            target: function,
            argument,
            derived: Value::UNDEFINED,
        };
        let Some(queue) = self.queue.as_deref_mut() else {
            return Err(Completion::Terminated(Termination::NotImplemented));
        };
        queue.push(job).map_err(|_| Completion::QUOTA_EXCEEDED)
    }

    // What an embedder's natives build with.

    /// A plain object.
    pub fn new_object(&mut self) -> Result<Value, Completion> {
        object::create(self.heap, Value::object(self.realm.object_prototype))
            .map(Value::object)
            .map_err(|_| Completion::HEAP_EXHAUSTED)
    }

    /// Define a data property under an ASCII name.
    pub fn put(&mut self, target: Value, name: &[u8], value: Value) -> Result<(), Completion> {
        if !target.is_object() {
            return Err(self.throw_type_error());
        }
        let key = self.ascii_key(name)?;
        object::define_own_property(
            self.heap,
            target.as_handle(),
            key,
            Descriptor::data(value, attribute::DEFAULT),
        )
        .map_err(|_| Completion::HEAP_EXHAUSTED)?;
        Ok(())
    }

    /// A string of bytes, one unit a byte.
    pub fn new_text(&mut self, bytes: &[u8]) -> Result<Value, Completion> {
        self.payload_string(bytes)
    }

    /// The text `value` reads as, one byte a unit, into `out`: answers the
    /// length. A unit above a byte, or text longer than `out`, is a
    /// `RangeError` rather than a silent cut.
    pub fn text_bytes(&mut self, value: Value, out: &mut [u8]) -> Result<usize, Completion> {
        let text = self.coerce_to_string(value)?;
        let handle = text.as_handle();
        let units = string::length(self.heap, handle).map_err(|_| Completion::MALFORMED)?;
        if units as usize > out.len() {
            return Err(self.throw_error_of(ErrorKind::Range));
        }
        let mut index = 0u32;
        while index < units {
            let unit = string::unit_at(self.heap, handle, index)
                .map_err(|_| Completion::MALFORMED)?
                .unwrap_or(0);
            let Ok(byte) = u8::try_from(unit) else {
                return Err(self.throw_error_of(ErrorKind::Range));
            };
            if let Some(slot) = out.get_mut(index as usize) {
                *slot = byte;
            }
            index += 1;
        }
        Ok(units as usize)
    }

    /// An own data property under an ASCII name, or `undefined`: what an
    /// embedder reads back from the objects it built.
    pub fn read(&mut self, target: Value, name: &[u8]) -> Result<Value, Completion> {
        if !target.is_object() {
            return Ok(Value::UNDEFINED);
        }
        let key = self.ascii_key(name)?;
        match object::get_own_property(self.heap, target.as_handle(), key) {
            Ok(Some(descriptor)) if descriptor.kind == object::DescriptorKind::Data => {
                Ok(descriptor.value)
            }
            Ok(_) => Ok(Value::UNDEFINED),
            Err(_) => Err(Completion::HEAP_EXHAUSTED),
        }
    }

    // A list an embedder keeps in an object's host value: entries in the
    // order they were added, each a plain object `{ kind, value, next }`.
    // Event listeners are one: several per object and type, called in the
    // order they were registered. It lives on the object, so it lives
    // exactly as long as the object is reachable, and the collector traces it
    // as it traces any property.

    /// Whether `entry`'s kind reads as `kind`.
    fn entry_kind_is(&mut self, entry: Value, kind: &[u8]) -> Result<bool, Completion> {
        let held = self.read(entry, b"kind")?;
        let mut bytes = [0u8; 32];
        let length = self.text_bytes(held, &mut bytes)?;
        Ok(bytes.get(..length) == Some(kind))
    }

    /// Add `value` under `kind` at the end of `object`'s list, unless the
    /// same value is already there under that kind (as `addEventListener`
    /// ignores a listener added twice). Answers whether it was added.
    pub fn list_append(
        &mut self,
        object: Value,
        kind: &[u8],
        value: Value,
    ) -> Result<bool, Completion> {
        let mut last = Value::UNDEFINED;
        let mut entry = self.host_value(object);
        while entry.is_object() {
            if self.entry_kind_is(entry, kind)?
                && crate::value::same_value(self.read(entry, b"value")?, value)
            {
                return Ok(false);
            }
            last = entry;
            entry = self.read(entry, b"next")?;
        }
        let added = self.new_object()?;
        let text = self.new_text(kind)?;
        self.put(added, b"kind", text)?;
        self.put(added, b"value", value)?;
        if last.is_object() {
            self.put(last, b"next", added)?;
        } else {
            self.set_host_value(object, added)?;
        }
        Ok(true)
    }

    /// Take `value` under `kind` out of `object`'s list. Answers whether it
    /// was there.
    pub fn list_remove(
        &mut self,
        object: Value,
        kind: &[u8],
        value: Value,
    ) -> Result<bool, Completion> {
        let mut previous = Value::UNDEFINED;
        let mut entry = self.host_value(object);
        while entry.is_object() {
            let next = self.read(entry, b"next")?;
            if self.entry_kind_is(entry, kind)?
                && crate::value::same_value(self.read(entry, b"value")?, value)
            {
                if previous.is_object() {
                    self.put(previous, b"next", next)?;
                } else {
                    self.set_host_value(object, next)?;
                }
                return Ok(true);
            }
            previous = entry;
            entry = next;
        }
        Ok(false)
    }

    /// The values under `kind` in `object`'s list, in order, into `out`:
    /// answers how many. Taken before any is called, so a listener added or
    /// removed while an event is delivered changes the next delivery, not
    /// this one.
    pub fn list_matching(
        &mut self,
        object: Value,
        kind: &[u8],
        out: &mut [Value],
    ) -> Result<usize, Completion> {
        let mut count = 0usize;
        let mut entry = self.host_value(object);
        while entry.is_object() && count < out.len() {
            if self.entry_kind_is(entry, kind)? {
                if let Some(slot) = out.get_mut(count) {
                    *slot = self.read(entry, b"value")?;
                    count += 1;
                }
            }
            entry = self.read(entry, b"next")?;
        }
        Ok(count)
    }

    /// A `TypeError`, thrown.
    pub fn type_error(&mut self) -> Completion {
        self.throw_type_error()
    }

    /// Whether a value can be called.
    pub fn callable(&self, value: Value) -> bool {
        self.is_callable_value(value)
    }

    /// Dispatch a native id from `native::HOST_BASE` up to the embedder.
    pub(super) fn host_native(
        &mut self,
        id: u32,
        this: Value,
        arguments: &[Value],
    ) -> Result<Value, Completion> {
        let Some((context, call)) = self.host.as_ref().map(|host| (host.context, host.call)) else {
            return Err(self.throw_type_error());
        };
        call(context, self, id, this, arguments)
    }

    /// Write the registry's roots, its class prototypes, into `out`.
    pub(super) fn host_roots(&self, out: &mut [Handle]) -> usize {
        match &self.host {
            Some(host) => host.registry.roots(out),
            None => 0,
        }
    }

    /// One slice of an open collection.
    ///
    /// Marking that drains walks the registry's edges before compaction
    /// begins: an entry the program or the embedder still reaches has its
    /// object shaded, and marking goes on from it. Once a walk shades
    /// nothing, every entry nothing reached dies, and only then does
    /// compaction begin. Without a registry this is the heap's own slice.
    pub(super) fn collect_one_slice(&mut self, slice: u32) -> crate::heap::Phase {
        use crate::heap::Phase;
        if self.heap.phase() != Phase::Marking {
            return crate::gc::collect_slice(self.heap, slice);
        }
        if !crate::gc::mark_slice(self.heap, slice) {
            return Phase::Marking;
        }
        if let Some(host) = self.host.as_mut() {
            let (visited, shaded) = host.registry.trace(self.heap, host.context, host.trace);
            self.fuel = self.fuel.saturating_sub(u64::from(visited));
            if shaded {
                return Phase::Marking;
            }
            host.registry.sweep();
        }
        self.heap.begin_compaction();
        self.heap.phase()
    }
}
