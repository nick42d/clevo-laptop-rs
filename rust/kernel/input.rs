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
