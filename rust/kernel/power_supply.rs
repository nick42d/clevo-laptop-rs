// SPDX-License-Identifier: GPL-2.0

use crate::{
    bindings,
    device,
    error,
    prelude::*,
    sync::aref::{
        ARef,
        AlwaysRefCounted, //
    },
    types::Opaque,
};
use core::{
    mem::{
        align_of,
        size_of,
    },
    pin::Pin,
    ptr::NonNull,
};

#[repr(transparent)]
pub struct PowerSupply(Opaque<bindings::power_supply>);

// SAFETY: A power supply instance is reference-counted and backed by a kernel device, so moving a
// shared handle across threads does not access unsynchronized per-thread state.
unsafe impl Send for PowerSupply {}

// SAFETY: All operations exposed on a shared power supply handle use internal kernel reference
// counting or device-level locking that is safe to invoke concurrently from multiple threads.
unsafe impl Sync for PowerSupply {}

// SAFETY: Every power supply embeds a reference-counted device structure at its device field, so
// incrementing and decrementing that embedded device keeps the power supply allocation alive until
// its last reference drops.
unsafe impl AlwaysRefCounted for PowerSupply {
    fn inc_ref(&self) {
        // SAFETY: A shared reference guarantees that the underlying power supply has a nonzero
        // reference count and its embedded device field is valid to retain.
        unsafe { bindings::get_device(&raw mut (*self.as_raw()).dev) };
    }

    unsafe fn dec_ref(obj: NonNull<Self>) {
        // SAFETY: The caller guarantees a valid power supply pointer with a nonzero reference
        // count, and releasing its embedded device frees it when the final reference drops.
        unsafe {
            bindings::put_device(&raw mut (*obj.as_ptr().cast::<bindings::power_supply>()).dev);
        }
    }
}

impl PowerSupply {
    /// # Safety
    ///
    /// The caller must pass a valid pointer to a registered power supply structure that remains
    /// alive and valid for the entire lifetime returned.
    #[cfg(all(CONFIG_ACPI, CONFIG_ACPI_BATTERY))]
    pub(crate) unsafe fn from_raw<'a>(ptr: *mut bindings::power_supply) -> &'a Self {
        // SAFETY: The caller guarantees a valid live power supply pointer, and this wrapper is
        // layout-compatible because it is transparent over that structure.
        unsafe { &*ptr.cast::<Self>() }
    }

    pub(crate) fn as_raw(&self) -> *mut bindings::power_supply {
        self.0.get()
    }
}

#[non_exhaustive]
#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Property {
    ChargeType = bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_TYPE,
    ChargeTypes = bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_TYPES,
    ChargeControlStartThreshold =
        bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_CONTROL_START_THRESHOLD,
    ChargeControlEndThreshold =
        bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_CONTROL_END_THRESHOLD,
}

const _: () = assert!(
    size_of::<Property>() == size_of::<bindings::power_supply_property>()
        && align_of::<Property>() == align_of::<bindings::power_supply_property>()
);

impl Property {
    const fn try_from_raw(raw: bindings::power_supply_property) -> Option<Self> {
        match raw {
            bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_TYPE => {
                Some(Self::ChargeType)
            }
            bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_TYPES => {
                Some(Self::ChargeTypes)
            }
            bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_CONTROL_START_THRESHOLD => {
                Some(Self::ChargeControlStartThreshold)
            }
            bindings::power_supply_property_POWER_SUPPLY_PROP_CHARGE_CONTROL_END_THRESHOLD => {
                Some(Self::ChargeControlEndThreshold)
            }
            _ => None,
        }
    }
}

#[non_exhaustive]
#[repr(i32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChargeType {
    Standard = bindings::power_supply_charge_type_POWER_SUPPLY_CHARGE_TYPE_STANDARD as i32,
    Custom = bindings::power_supply_charge_type_POWER_SUPPLY_CHARGE_TYPE_CUSTOM as i32,
}

impl ChargeType {
    pub const fn bit(self) -> u32 {
        1u32 << (self as u32)
    }

    pub const fn try_from_raw(val: i32) -> Option<Self> {
        match val {
            v if v == Self::Standard as i32 => Some(Self::Standard),
            v if v == Self::Custom as i32 => Some(Self::Custom),
            _ => None,
        }
    }
}

pub trait ExtensionOps: Send + Sync {
    const NAME: &'static CStr;
    const PROPERTIES: &'static [Property];
    const CHARGE_TYPES: u32 = 0;

    fn get_property(&self, psy: &PowerSupply, prop: Property) -> Result<i32>;

    fn set_property(&self, psy: &PowerSupply, prop: Property, val: i32) -> Result {
        let _ = (psy, prop, val);
        Err(EINVAL)
    }

    fn property_is_writeable(&self, psy: &PowerSupply, prop: Property) -> bool {
        let _ = (psy, prop);
        false
    }
}

#[repr(C)]
struct ExtensionInner<T: ExtensionOps> {
    ext: bindings::power_supply_ext,
    data: T,
}

impl<T: ExtensionOps> ExtensionInner<T> {
    /// # Safety
    ///
    /// The caller must pass valid pointers to an active power supply, our registered extension
    /// descriptor, our heap-allocated extension context, and a writable output union slot while
    /// registration remains active.
    unsafe extern "C" fn get_property_callback(
        psy: *mut bindings::power_supply,
        _ext: *const bindings::power_supply_ext,
        data: *mut c_void,
        psp: bindings::power_supply_property,
        val: *mut bindings::power_supply_propval,
    ) -> c_int {
        // SAFETY: The power supply core holds a live supply device and serializes unregistration so
        // the pointer remains valid for the entire callback, and the wrapper type is transparent.
        let psy = unsafe { &*psy.cast::<PowerSupply>() };
        // SAFETY: Registration passes the pinned heap pointer to our context, which stays alive
        // and unmodified until unregistration finishes and waits for all callbacks to drain.
        let ops = unsafe { &*data.cast::<T>() };
        let Some(prop) = Property::try_from_raw(psp) else {
            return EINVAL.to_errno();
        };
        error::from_result(|| {
            let value = ops.get_property(psy, prop)?;
            // SAFETY: The caller passes a valid writable property value output slot for this call.
            unsafe { (*val).intval = value };
            Ok(0)
        })
    }

    /// # Safety
    ///
    /// The caller must pass valid pointers to an active power supply, our registered extension
    /// descriptor, our heap-allocated extension context, and a readable input union value while
    /// registration remains active.
    unsafe extern "C" fn set_property_callback(
        psy: *mut bindings::power_supply,
        _ext: *const bindings::power_supply_ext,
        data: *mut c_void,
        psp: bindings::power_supply_property,
        val: *const bindings::power_supply_propval,
    ) -> c_int {
        // SAFETY: The power supply core holds a live supply device and serializes unregistration so
        // the pointer remains valid for the entire callback, and the wrapper type is transparent.
        let psy = unsafe { &*psy.cast::<PowerSupply>() };
        // SAFETY: Registration passes the pinned heap pointer to our context, which stays alive
        // and unmodified until unregistration finishes and waits for all callbacks to drain.
        let ops = unsafe { &*data.cast::<T>() };
        let Some(prop) = Property::try_from_raw(psp) else {
            return EINVAL.to_errno();
        };
        // SAFETY: The caller passes a valid readable integer property value for this call.
        let raw_val = unsafe { (*val).intval };
        error::from_result(|| {
            ops.set_property(psy, prop, raw_val)?;
            Ok(0)
        })
    }

    /// # Safety
    ///
    /// The caller must pass valid pointers to an active power supply, our registered extension
    /// descriptor, and our heap-allocated extension context while registration remains active.
    unsafe extern "C" fn property_is_writeable_callback(
        psy: *mut bindings::power_supply,
        _ext: *const bindings::power_supply_ext,
        data: *mut c_void,
        psp: bindings::power_supply_property,
    ) -> c_int {
        // SAFETY: The power supply core holds a live supply device and serializes unregistration so
        // the pointer remains valid for the entire callback, and the wrapper type is transparent.
        let psy = unsafe { &*psy.cast::<PowerSupply>() };
        // SAFETY: Registration passes the pinned heap pointer to our context, which stays alive
        // and unmodified until unregistration finishes and waits for all callbacks to drain.
        let ops = unsafe { &*data.cast::<T>() };
        let Some(prop) = Property::try_from_raw(psp) else {
            return 0;
        };
        c_int::from(ops.property_is_writeable(psy, prop))
    }
}

pub struct ExtensionRegistration<T: ExtensionOps> {
    psy: ARef<PowerSupply>,
    _dev: ARef<device::Device>,
    inner: Pin<KBox<ExtensionInner<T>>>,
}

// SAFETY: Owning a registered extension transfers exclusive ownership of the registration state and
// retained kernel references, which can be safely unregistered and dropped from any thread.
unsafe impl<T: ExtensionOps> Send for ExtensionRegistration<T> {}

// SAFETY: Shared references only read the immutable retained power supply handle.
unsafe impl<T: ExtensionOps> Sync for ExtensionRegistration<T> {}

impl<T: ExtensionOps> ExtensionRegistration<T> {
    /// # Safety
    ///
    /// The caller must guarantee that the target power supply remains registered for the entire
    /// lifetime of the returned registration and that the returned registration is dropped before
    /// the power supply is unregistered.
    pub unsafe fn register(psy: &PowerSupply, dev: &device::Device, data: T) -> Result<Self> {
        let ext = bindings::power_supply_ext {
            name: T::NAME.as_char_ptr(),
            charge_behaviours: 0,
            charge_types: T::CHARGE_TYPES,
            properties: T::PROPERTIES.as_ptr().cast(),
            num_properties: T::PROPERTIES.len(),
            get_property: Some(ExtensionInner::<T>::get_property_callback),
            set_property: Some(ExtensionInner::<T>::set_property_callback),
            property_is_writeable: Some(ExtensionInner::<T>::property_is_writeable_callback),
        };
        let inner = KBox::pin(ExtensionInner { ext, data }, GFP_KERNEL)?;
        // SAFETY: All pointers in the extension descriptor target static strings, static property
        // arrays, or pinned heap memory within this registration, and both the power supply and
        // owner device references are live for the duration of registration.
        error::to_result(unsafe {
            bindings::power_supply_register_extension(
                psy.as_raw(),
                &inner.ext,
                dev.as_raw(),
                (&raw const inner.data).cast_mut().cast(),
            )
        })?;
        Ok(Self {
            psy: psy.into(),
            _dev: dev.into(),
            inner,
        })
    }

    pub fn power_supply(&self) -> &PowerSupply {
        &self.psy
    }
}

impl<T: ExtensionOps> Drop for ExtensionRegistration<T> {
    fn drop(&mut self) {
        // SAFETY: The extension descriptor pointer matches the exact pinned descriptor registered
        // for this power supply, and unregistration waits under the core write lock for active
        // callbacks to complete before the pinned heap allocation and retained references drop.
        unsafe {
            bindings::power_supply_unregister_extension(self.psy.as_raw(), &self.inner.ext);
        }
    }
}
