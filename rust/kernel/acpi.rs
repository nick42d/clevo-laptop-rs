// SPDX-License-Identifier: GPL-2.0

//! Advanced Configuration and Power Interface abstractions.

use crate::{
    bindings,
    device_id::{RawDeviceId, RawDeviceIdIndex},
    prelude::*,
};

/// IdTable type for ACPI drivers.
pub type IdTable<T> = &'static dyn kernel::device_id::IdTable<DeviceId, T>;

/// An ACPI device id.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct DeviceId(bindings::acpi_device_id);

// SAFETY: `DeviceId` is a `#[repr(transparent)]` wrapper of `acpi_device_id` and does not add
// additional invariants, so it's safe to transmute to `RawType`.
unsafe impl RawDeviceId for DeviceId {
    type RawType = bindings::acpi_device_id;
}

// SAFETY: `DRIVER_DATA_OFFSET` is the offset to the `driver_data` field.
unsafe impl RawDeviceIdIndex for DeviceId {
    const DRIVER_DATA_OFFSET: usize = core::mem::offset_of!(bindings::acpi_device_id, driver_data);
}

impl DeviceId {
    const ACPI_ID_LEN: usize = 16;

    /// Create a new device id from an ACPI 'id' string.
    #[inline(always)]
    pub const fn new(id: &'static CStr) -> Self {
        let src = id.to_bytes_with_nul();
        build_assert!(src.len() <= Self::ACPI_ID_LEN, "ID exceeds 16 bytes");
        let mut acpi: bindings::acpi_device_id = pin_init::zeroed();
        let mut i = 0;
        while i < src.len() {
            acpi.id[i] = src[i];
            i += 1;
        }

        Self(acpi)
    }
}

/// Create an ACPI `IdTable` with an "alias" for modpost.
#[macro_export]
macro_rules! acpi_device_table {
    ($($tt:tt)*) => {
        $crate::module_device_table!("acpi", $crate::acpi::DeviceId, $($tt)*);
    };
}

#[cfg(CONFIG_ACPI)]
mod acpi_device {
    use crate::{
        bindings,
        device,
        error::to_result,
        prelude::*,
        sync::aref::{
            ARef,
            AlwaysRefCounted, //
        },
        types::Opaque, //
    };
    use core::{
        marker::PhantomData,
        ptr::NonNull,
        slice, //
    };

    pub struct Guid(bindings::guid_t);

    impl Guid {
        pub fn parse(uuid: &CStr) -> Result<Self> {
            let mut guid = bindings::guid_t::default();
            // SAFETY: Both the null-terminated identifier string and output structure are valid
            // for parsing.
            to_result(unsafe { bindings::guid_parse(uuid.as_char_ptr(), &raw mut guid) })?;
            Ok(Self(guid))
        }
    }

    #[repr(transparent)]
    pub struct Object<'a>(bindings::acpi_object, PhantomData<&'a ()>);

    impl<'a> Object<'a> {
        pub fn integer(value: u64) -> Self {
            let mut obj: bindings::acpi_object = pin_init::zeroed();
            obj.integer.type_ = bindings::ACPI_TYPE_INTEGER;
            obj.integer.value = value;
            Self(obj, PhantomData)
        }

        pub fn buffer(bytes: &'a [u8]) -> Result<Self> {
            let length = u32::try_from(bytes.len()).map_err(|_| EOVERFLOW)?;
            let mut obj: bindings::acpi_object = pin_init::zeroed();
            obj.buffer.type_ = bindings::ACPI_TYPE_BUFFER;
            obj.buffer.length = length;
            obj.buffer.pointer = bytes.as_ptr().cast_mut();
            Ok(Self(obj, PhantomData))
        }

        pub fn package(elements: &'a [Object<'a>]) -> Result<Self> {
            let count = u32::try_from(elements.len()).map_err(|_| EOVERFLOW)?;
            let mut obj: bindings::acpi_object = pin_init::zeroed();
            obj.package.type_ = bindings::ACPI_TYPE_PACKAGE;
            obj.package.count = count;
            obj.package.elements = elements.as_ptr().cast_mut().cast();
            Ok(Self(obj, PhantomData))
        }

        pub fn as_integer(&self) -> Option<u64> {
            // SAFETY: Reading the tag first ensures only the active integer field is accessed.
            unsafe {
                if self.0.type_ == bindings::ACPI_TYPE_INTEGER {
                    Some(self.0.integer.value)
                } else {
                    None
                }
            }
        }

        pub fn as_buffer(&self) -> Option<&[u8]> {
            // SAFETY: Reading the tag first ensures only the active buffer fields are accessed.
            unsafe {
                if self.0.type_ != bindings::ACPI_TYPE_BUFFER {
                    return None;
                }
                let len = usize::try_from(self.0.buffer.length).ok()?;
                if len == 0 {
                    Some(&[])
                } else {
                    // SAFETY: Firmware buffer objects of nonzero length carry a valid readable
                    // payload pointer covering that many bytes for the duration of this borrow.
                    Some(slice::from_raw_parts(self.0.buffer.pointer, len))
                }
            }
        }
    }

    pub struct OwnedObject(NonNull<bindings::acpi_object>);

    impl OwnedObject {
        pub fn as_object(&self) -> &Object<'_> {
            // SAFETY: The owned pointer addresses a valid firmware object structure of identical
            // layout to the wrapper type for the duration of this borrow.
            unsafe { &*self.0.as_ptr().cast::<Object<'_>>() }
        }
    }

    impl Drop for OwnedObject {
        fn drop(&mut self) {
            // SAFETY: This handle exclusively owns a firmware object allocation returned by the
            // control method evaluator and frees it once when dropped.
            unsafe { bindings::acpi_free(self.0.as_ptr().cast()) };
        }
    }

    #[repr(transparent)]
    pub struct Device(Opaque<bindings::acpi_device>);

    // SAFETY: Instances are never constructed or moved by value in Rust; transferring a reference
    // across threads only moves an atomically reference-counted handle.
    unsafe impl Send for Device {}

    // SAFETY: All operations exposed on a shared reference use atomic reference counting or
    // firmware primitives that synchronize internally.
    unsafe impl Sync for Device {}

    // SAFETY: The underlying firmware device structure is always reference-counted by the device
    // core, so incrementing and decrementing its reference count keeps the allocation alive.
    unsafe impl AlwaysRefCounted for Device {
        fn inc_ref(&self) {
            // SAFETY: The shared reference guarantees a valid firmware device with a nonzero
            // reference count.
            unsafe { bindings::acpi_dev_get(self.as_raw()) };
        }

        unsafe fn dec_ref(obj: NonNull<Self>) {
            // SAFETY: The caller guarantees a valid pointer with a nonzero reference count, and
            // dropping the reference releases the structure when the count reaches zero.
            unsafe { bindings::acpi_dev_put(obj.cast().as_ptr()) };
        }
    }

    impl AsRef<device::Device> for Device {
        fn as_ref(&self) -> &device::Device {
            // SAFETY: The shared reference guarantees a valid firmware device with a nonzero
            // reference count, and the pointer addresses its embedded base device field.
            unsafe { device::Device::from_raw(&raw mut (*self.as_raw()).dev) }
        }
    }

    impl Device {
        fn as_raw(&self) -> *mut bindings::acpi_device {
            self.0.get()
        }

        pub fn companion(dev: &device::Device<device::Bound>) -> Option<ARef<Self>> {
            // SAFETY: The bound generic device reference prevents device removal from unbinding
            // and freeing the companion firmware device while incrementing its reference count.
            let ptr = unsafe {
                let comp = bindings::acpi_companion(dev.as_raw());
                if comp.is_null() {
                    return None;
                }
                bindings::acpi_dev_get(comp)
            };
            let nn = NonNull::new(ptr.cast::<Self>())?;
            // SAFETY: The reference count was just incremented for the newly constructed handle.
            Some(unsafe { ARef::from_raw(nn) })
        }

        pub fn evaluate_dsm(
            &self,
            guid: &Guid,
            rev: u64,
            func: u64,
            argv4: Option<&Object<'_>>,
        ) -> Result<OwnedObject> {
            // SAFETY: The shared device reference guarantees a valid firmware device structure.
            let handle = unsafe { bindings::acpi_device_handle(self.as_raw()) };
            if handle.is_null() {
                return Err(ENODEV);
            }
            let arg_ptr = argv4.map_or(core::ptr::null_mut(), |obj| {
                core::ptr::from_ref(&obj.0).cast_mut()
            });
            // SAFETY: The firmware handle, parsed identifier, and optional argument object are
            // valid for the synchronous call, which returns null or an owned allocation.
            let raw_out = unsafe {
                bindings::acpi_evaluate_dsm(handle, &raw const guid.0, rev, func, arg_ptr)
            };
            let ptr = NonNull::new(raw_out).ok_or(EIO)?;
            Ok(OwnedObject(ptr))
        }
    }

    pub fn dev_present(hid: &CStr) -> bool {
        // SAFETY: The hardware identifier is a valid null-terminated string and checking presence
        // requires no additional preconditions.
        unsafe { bindings::acpi_dev_present(hid.as_char_ptr(), core::ptr::null(), -1) }
    }
}

#[cfg(CONFIG_ACPI)]
pub use acpi_device::{dev_present, Device, Guid, Object, OwnedObject};

#[cfg(not(CONFIG_ACPI))]
pub fn dev_present(_hid: &CStr) -> bool {
    false
}
