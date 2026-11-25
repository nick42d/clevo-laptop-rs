// SPDX-License-Identifier: GPL-2.0

use crate::{
    bindings,
    device,
    error::to_result,
    prelude::*, //
};
use core::{
    marker::PhantomData,
    ptr::NonNull, //
};

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyCode(u16);

impl KeyCode {
    pub const PROG1: Self = Self::from_raw(bindings::KEY_PROG1 as u16);
    pub const F21: Self = Self::from_raw(bindings::KEY_F21 as u16);
    pub const KBDILLUMTOGGLE: Self = Self::from_raw(bindings::KEY_KBDILLUMTOGGLE as u16);
    pub const KBDILLUMDOWN: Self = Self::from_raw(bindings::KEY_KBDILLUMDOWN as u16);
    pub const KBDILLUMUP: Self = Self::from_raw(bindings::KEY_KBDILLUMUP as u16);
    pub const RFKILL: Self = Self::from_raw(bindings::KEY_RFKILL as u16);
    pub const UNKNOWN: Self = Self::from_raw(bindings::KEY_UNKNOWN as u16);

    pub const fn from_raw(code: u16) -> Self {
        Self(code)
    }

    pub const fn raw(self) -> u16 {
        self.0
    }
}

#[cfg(CONFIG_INPUT_SPARSEKMAP)]
mod sparse {
    use super::*;
    use crate::sync::{
        new_spinlock_irq,
        SpinLockIrq, //
    };
    use core::ops::Deref;

    #[repr(transparent)]
    #[derive(Clone, Copy)]
    pub struct KeyEntry(bindings::key_entry);

    impl KeyEntry {
        pub const fn key(code: u32, keycode: KeyCode) -> Self {
            let mut entry: bindings::key_entry = pin_init::zeroed();
            entry.type_ = bindings::KE_KEY as c_int;
            entry.code = code;
            entry.__bindgen_anon_1.keycode = keycode.raw();
            Self(entry)
        }

        pub const fn ignore(code: u32) -> Self {
            let mut entry: bindings::key_entry = pin_init::zeroed();
            entry.type_ = bindings::KE_IGNORE as c_int;
            entry.code = code;
            Self(entry)
        }

        const fn end() -> Self {
            let mut entry: bindings::key_entry = pin_init::zeroed();
            entry.type_ = bindings::KE_END as c_int;
            Self(entry)
        }
    }

    #[repr(C)]
    pub struct Keymap<const N: usize> {
        entries: [KeyEntry; N],
        sentinel: KeyEntry,
    }

    impl<const N: usize> Keymap<N> {
        pub const fn new(entries: [KeyEntry; N]) -> Self {
            Self {
                entries,
                sentinel: KeyEntry::end(),
            }
        }
    }

    pub struct SparseBuilder(pub(super) Builder);

    impl SparseBuilder {
        pub fn register<'bound>(
            self,
            parent: &'bound device::Device<device::Bound>,
        ) -> impl PinInit<SparseInputDevice<'bound>, Error> + 'bound {
            pin_init::pin_init_scope(move || {
                let dev = self.0.register_raw(parent)?;
                Ok(try_pin_init!(SparseInputDevice {
                    dev,
                    lock <- new_spinlock_irq!(()),
                }))
            })
        }
    }

    #[pin_data]
    pub struct SparseInputDevice<'bound> {
        dev: InputDevice<'bound>,
        #[pin]
        lock: SpinLockIrq<()>,
    }

    impl<'bound> Deref for SparseInputDevice<'bound> {
        type Target = InputDevice<'bound>;

        fn deref(&self) -> &Self::Target {
            &self.dev
        }
    }

    impl SparseInputDevice<'_> {
        pub fn report_event<const AUTORELEASE: bool>(&self, code: u32, value: u32) -> bool {
            let _guard = self.lock.lock();
            // SAFETY: This wrapper holds a valid registered input device with a sparse keymap
            // installed at registration, and holding the interrupt-safe spinlock serializes lookup
            // and reporting across concurrent callers.
            let entry = unsafe {
                bindings::sparse_keymap_entry_from_scancode(self.dev.dev.as_ptr(), code)
            };
            if entry.is_null() {
                return false;
            }
            // SAFETY: The entry pointer was returned non-null by the scancode lookup above on this
            // live registered input device while the reporting spinlock remains held for the frame.
            unsafe {
                bindings::sparse_keymap_report_entry(
                    self.dev.dev.as_ptr(),
                    entry,
                    value,
                    AUTORELEASE,
                )
            };
            true
        }
    }
}

#[cfg(CONFIG_INPUT_SPARSEKMAP)]
pub use sparse::{KeyEntry, Keymap, SparseBuilder, SparseInputDevice};

#[repr(u16)]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusType {
    Host = bindings::BUS_HOST as u16,
}

#[repr(u32)]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventType {
    Key = bindings::EV_KEY,
}

pub struct Builder {
    dev: NonNull<bindings::input_dev>,
    name: Option<&'static CStr>,
    phys: Option<&'static CStr>,
    bustype: BusType,
}

impl Builder {
    pub fn new() -> Result<Self> {
        // SAFETY: Allocating an input device requires no preconditions and returns either null on
        // failure or a valid, exclusively owned, unregistered input device structure.
        let ptr = unsafe { bindings::input_allocate_device() };
        let dev = NonNull::new(ptr).ok_or(ENOMEM)?;
        Ok(Self {
            dev,
            name: None,
            phys: None,
            bustype: BusType::Host,
        })
    }

    pub fn name(mut self, name: &'static CStr) -> Self {
        self.name = Some(name);
        self
    }

    pub fn phys(mut self, phys: &'static CStr) -> Self {
        self.phys = Some(phys);
        self
    }

    pub fn bustype(mut self, bustype: BusType) -> Self {
        self.bustype = bustype;
        self
    }

    pub fn set_capability(&mut self, ev_type: EventType, code: u32) {
        // SAFETY: The input device pointer is valid and exclusively owned by this builder.
        unsafe { bindings::input_set_capability(self.dev.as_ptr(), ev_type as u32, code) };
    }

    #[cfg(CONFIG_INPUT_SPARSEKMAP)]
    pub fn setup_sparse_keymap<const N: usize>(self, map: &Keymap<N>) -> Result<SparseBuilder> {
        // SAFETY: The input device pointer is valid and exclusively owned by this builder, and the
        // compile-time keymap wrapper guarantees a terminating sentinel entry at the end.
        to_result(unsafe {
            bindings::sparse_keymap_setup(self.dev.as_ptr(), (&raw const *map).cast(), None)
        })?;
        Ok(SparseBuilder(self))
    }

    pub fn register<'bound>(
        self,
        parent: &'bound device::Device<device::Bound>,
    ) -> Result<InputDevice<'bound>> {
        self.register_raw(parent)
    }

    fn register_raw<'bound>(
        self,
        parent: &'bound device::Device<device::Bound>,
    ) -> Result<InputDevice<'bound>> {
        let dev = self.dev;
        // SAFETY: The input device pointer is exclusively owned and not yet registered, any name
        // and physical path strings have static lifetime, and the bound parent device remains valid
        // while registration increments its reference count.
        unsafe {
            let raw = dev.as_ptr();
            if let Some(name) = self.name {
                (*raw).name = name.as_char_ptr();
            }
            if let Some(phys) = self.phys {
                (*raw).phys = phys.as_char_ptr();
            }
            (*raw).id.bustype = self.bustype as u16;
            (*raw).dev.parent = parent.as_raw();
        }
        // SAFETY: The input device pointer is valid, initialized, and exclusively owned by this
        // builder; ownership is transferred on success so it will not be freed as unregistered.
        to_result(unsafe { bindings::input_register_device(dev.as_ptr()) })?;
        core::mem::forget(self);
        Ok(InputDevice {
            dev,
            _p: PhantomData,
        })
    }
}

impl Drop for Builder {
    fn drop(&mut self) {
        // SAFETY: The builder still owns an allocated, unregistered input device structure.
        unsafe { bindings::input_free_device(self.dev.as_ptr()) };
    }
}

pub struct InputDevice<'bound> {
    dev: NonNull<bindings::input_dev>,
    _p: PhantomData<&'bound ()>,
}

// SAFETY: Ownership of the registered input device handle can safely cross threads because all
// input core operations and unregistration synchronize internally.
unsafe impl Send for InputDevice<'_> {}

// SAFETY: Shared references only report input events and sync frames, which serialize internally
// under the input core's own spinlock.
unsafe impl Sync for InputDevice<'_> {}

impl InputDevice<'_> {
    pub fn report_key(&self, code: u32, value: i32) {
        // SAFETY: The input device pointer is valid and registered, and the input core serializes
        // event reporting internally.
        unsafe { bindings::input_report_key(self.dev.as_ptr(), code, value) };
    }

    pub fn sync(&self) {
        // SAFETY: The input device pointer is valid and registered, and the input core serializes
        // event reporting internally.
        unsafe { bindings::input_sync(self.dev.as_ptr()) };
    }
}

impl Drop for InputDevice<'_> {
    fn drop(&mut self) {
        // SAFETY: This handle exclusively owns a registered input device that has not yet been
        // unregistered and must be unregistered once when dropped.
        unsafe { bindings::input_unregister_device(self.dev.as_ptr()) };
    }
}
