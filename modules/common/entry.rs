//! The entry points every fmod exports, written once.
//!
//! The loader calls three functions by name: an init hook, a constructor that
//! lays the module's `State` over the arena it was given, and the step; the
//! state size is a manifest fact. The first two, and the facts, are the same
//! in every module but for the
//! `State` type, the names of the two primary port fields, the extra ports
//! `dev_channel_port` resolves, and whether a parameter block is applied.
//! `entry!` writes them from exactly that list; `module_step` stays the
//! module's own, because it is the module.
//!
//! The attribute forms are the ones the Fluxor modules standard prescribes:
//! the symbol is exported only outside a host-test build. Phasor has no such
//! build, so the gate is never taken, and costs nothing here.
//!
//! This is one of the few common files that names the Fluxor ABI. It is a
//! textual macro, consumed through `#[macro_use] mod entry;` in the entry
//! file, never `#[macro_export]`.

/// Emit `module_facts!` and `module_new` for `$state`.
///
/// ```ignore
/// entry! {
///     State;
///     primary { image_in, result_out }
///     inputs { completion_in = 1, control_in = 2 }
///     outputs { call_out = 1, diagnostic_out = 2, exit_out = 3 }
///     params apply_params
/// }
/// ```
///
/// `primary` names the fields that take the loader's `in_chan` and
/// `out_chan`; `inputs` and `outputs` name the fields resolved by port
/// index; `params` names an `unsafe fn(&mut State, *const u8, usize)`, or is
/// omitted; `stack` states a stack depth the build cannot measure, or is
/// omitted. Every field not named is zero.
#[allow(
    unused_macros,
    reason = "entry! is defined for the fmods that mount entry.rs; a crate that mounts entry.rs without expanding entry! would otherwise warn"
)]
macro_rules! entry {
    (
        $state:ty;
        primary { $in_field:ident, $out_field:ident }
        inputs { $($in_port:ident = $in_index:expr),* $(,)? }
        outputs { $($out_port:ident = $out_index:expr),* $(,)? }
        $(params $apply:ident)?
        $(stack $stack:expr)?
    ) => {
        // The module's facts, as data the packer writes into the manifest:
        // its state, and a stack the build cannot measure where one is named.
        fluxor_rt::module_facts! { state: $state $(, stack: $stack)? }

        // Not `expect`: this macro is expanded by every module, and a module
        // whose `module_new` keeps no parameters never derefs the pointer, so
        // the lint fires in some crates and not others.
        #[allow(
            clippy::not_unsafe_ptr_arg_deref,
            reason = "entry!'s primary-pair module_new: the ABI fixes this signature and the loader hands the parameter block as a pointer and length; a module that declares params derefs it, one that declares none does not, so expect would fail in half the expansions"
        )]
        #[cfg_attr(not(feature = "host-test"), unsafe(no_mangle))]
        #[link_section = ".text.module_new"]
        pub extern "C" fn module_new(
            in_chan: i32,
            out_chan: i32,
            _ctrl_chan: i32,
            params: *const u8,
            params_len: usize,
            state: *mut u8,
            state_size: usize,
            syscalls: *const core::ffi::c_void,
        ) -> i32 {
            if state.is_null() || syscalls.is_null() {
                return -1;
            }
            if state_size < core::mem::size_of::<$state>() {
                return -2;
            }
            // SAFETY: the loader hands this module an arena of at least
            // `state_size` bytes, aligned for its state, that it owns for the
            // module's lifetime, and a syscall table that outlives it; the
            // parameter block is valid for `params_len` bytes or null.
            unsafe {
                let table = syscalls.cast::<$crate::abi::SyscallTable>();
                let state = state.cast::<$state>();
                core::ptr::write_bytes(state.cast::<u8>(), 0, core::mem::size_of::<$state>());
                core::ptr::addr_of_mut!((*state).syscalls).write(table);
                core::ptr::addr_of_mut!((*state).$in_field).write(in_chan);
                core::ptr::addr_of_mut!((*state).$out_field).write(out_chan);
                $(
                    core::ptr::addr_of_mut!((*state).$in_port)
                        .write(dev_channel_port(&*table, 0, $in_index));
                )*
                $(
                    core::ptr::addr_of_mut!((*state).$out_port)
                        .write(dev_channel_port(&*table, 1, $out_index));
                )*
                let _ = (params, params_len);
                $( $apply(&mut *state, params, params_len); )?
            }
            0
        }
    };
    (
        $state:ty;
        primary { $out_field:ident }
        inputs { $($in_port:ident = $in_index:expr),* $(,)? }
        outputs { $($out_port:ident = $out_index:expr),* $(,)? }
        $(params $apply:ident)?
        $(stack $stack:expr)?
    ) => {
        // The module's facts, as data the packer writes into the manifest:
        // its state, and a stack the build cannot measure where one is named.
        fluxor_rt::module_facts! { state: $state $(, stack: $stack)? }

        // Not `expect`: this macro is expanded by every module, and a module
        // whose `module_new` keeps no parameters never derefs the pointer, so
        // the lint fires in some crates and not others.
        #[allow(
            clippy::not_unsafe_ptr_arg_deref,
            reason = "entry!'s output-only module_new, the same fixed ABI signature as the primary-pair arm: the pointer is dereferenced only when the module declares params"
        )]
        #[cfg_attr(not(feature = "host-test"), unsafe(no_mangle))]
        #[link_section = ".text.module_new"]
        pub extern "C" fn module_new(
            in_chan: i32,
            out_chan: i32,
            _ctrl_chan: i32,
            params: *const u8,
            params_len: usize,
            state: *mut u8,
            state_size: usize,
            syscalls: *const core::ffi::c_void,
        ) -> i32 {
            if state.is_null() || syscalls.is_null() {
                return -1;
            }
            if state_size < core::mem::size_of::<$state>() {
                return -2;
            }
            // SAFETY: the loader hands this module an arena of at least
            // `state_size` bytes, aligned for its state, that it owns for the
            // module's lifetime, and a syscall table that outlives it; the
            // parameter block is valid for `params_len` bytes or null.
            unsafe {
                let table = syscalls.cast::<$crate::abi::SyscallTable>();
                let state = state.cast::<$state>();
                core::ptr::write_bytes(state.cast::<u8>(), 0, core::mem::size_of::<$state>());
                core::ptr::addr_of_mut!((*state).syscalls).write(table);
                let _ = in_chan;
                core::ptr::addr_of_mut!((*state).$out_field).write(out_chan);
                $(
                    core::ptr::addr_of_mut!((*state).$in_port)
                        .write(dev_channel_port(&*table, 0, $in_index));
                )*
                $(
                    core::ptr::addr_of_mut!((*state).$out_port)
                        .write(dev_channel_port(&*table, 1, $out_index));
                )*
                let _ = (params, params_len);
                $( $apply(&mut *state, params, params_len); )?
            }
            0
        }
    };
}

/// Signal `StepOutcome::Ready` once, on the first step, and return.
///
/// Told once, before any work: from here the module's outputs mean something.
/// Fluxor gates a module until every one of its forward upstreams has
/// signalled Ready, so a module that never signals holds everything
/// downstream of it dark for the life of the graph — on a real board that
/// looks like an engine that never runs, not like a missing signal. The
/// flag is a `bool` field named `announced` on the module's state, which
/// `module_new` zeroes with the rest of the block.
///
/// A `Ready` step arms no wake of its own, and input that arrived before it
/// woke the step that announced, so the module asks for the next pass: its
/// work starts there.
///
/// This belongs at the top of `module_step`, after the null and port checks
/// and before any work.
#[allow(
    unused_macros,
    reason = "announce_ready! is defined for the fmods that mount entry.rs; a crate that mounts entry.rs without expanding announce_ready! would otherwise warn"
)]
macro_rules! announce_ready {
    ($state:expr, $syscalls:expr) => {
        if !$state.announced {
            $state.announced = true;
            // SAFETY: the table is the one the loader handed this module,
            // live for the module's lifetime.
            unsafe { fluxor_rt::dev_wake_self($syscalls) };
            return fluxor_rt::StepReturn::Ready;
        }
    };
}
