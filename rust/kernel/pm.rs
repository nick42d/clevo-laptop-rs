// SPDX-License-Identifier: GPL-2.0

#[cfg(CONFIG_PM_SLEEP)]
use crate::{
    bindings,
    error, //
};
use crate::{
    device,
    driver,
    prelude::*, //
};
use core::{
    marker::PhantomData,
    ops::Deref,
    pin::Pin,
};

#[vtable]
pub trait SleepOps<L, D>
where
    L: driver::DriverLayout,
    D: device::AsBusDevice<device::BoundInternal> + Deref,
    for<'a> L::DriverData<'a>: Sync,
{
    fn suspend<'bound>(
        _dev: &'bound D::Target,
        _data: Pin<&L::DriverData<'bound>>,
    ) -> Result {
        Ok(())
    }

    fn resume<'bound>(
        _dev: &'bound D::Target,
        _data: Pin<&L::DriverData<'bound>>,
    ) -> Result {
        Ok(())
    }
}

pub struct SleepTable<L, D> {
    #[cfg(CONFIG_PM_SLEEP)]
    raw: bindings::dev_pm_ops,
    _phantom: PhantomData<fn(&L, &D)>,
}

// SAFETY: The wrapped operations table contains only immutable callback pointers and is never
// mutated after construction, so sharing references across threads cannot race.
unsafe impl<L, D> Sync for SleepTable<L, D> {}

impl<L, D> SleepTable<L, D> {
    #[cfg(CONFIG_PM_SLEEP)]
    pub const fn as_raw(&self) -> *const bindings::dev_pm_ops {
        &self.raw
    }
}

pub struct SleepAdapter<L, D, T>(PhantomData<fn(&L, &D, &T)>);

impl<L, D, T> SleepAdapter<L, D, T>
where
    L: driver::DriverLayout,
    D: device::AsBusDevice<device::BoundInternal> + Deref,
    T: SleepOps<L, D>,
    for<'a> L::DriverData<'a>: Sync,
{
    pub const OPS: SleepTable<L, D> = Self::from_flags(T::HAS_SUSPEND, T::HAS_RESUME);

    pub const fn from_flags(_has_suspend: bool, _has_resume: bool) -> SleepTable<L, D> {
        #[cfg(CONFIG_PM_SLEEP)]
        let raw = {
            let suspend = if _has_suspend {
                Some(Self::suspend_callback as unsafe extern "C" fn(*mut bindings::device) -> c_int)
            } else {
                None
            };
            let resume = if _has_resume {
                Some(Self::resume_callback as unsafe extern "C" fn(*mut bindings::device) -> c_int)
            } else {
                None
            };
            bindings::dev_pm_ops {
                suspend,
                resume,
                freeze: suspend,
                thaw: resume,
                poweroff: suspend,
                restore: resume,
                ..pin_init::zeroed()
            }
        };
        SleepTable {
            #[cfg(CONFIG_PM_SLEEP)]
            raw,
            _phantom: PhantomData,
        }
    }

    /// # Safety
    ///
    /// The caller must pass a valid generic device pointer embedded within a bound bus device
    /// whose driver private data remains initialized and alive for the entire duration of the call,
    /// serialized against device unbinding.
    #[cfg(CONFIG_PM_SLEEP)]
    unsafe fn sleep_callback(dev: *mut bindings::device, is_resume: bool) -> c_int {
        // SAFETY: The caller guarantees that the generic device pointer addresses the embedded
        // generic device field of a bound bus device of the expected layout for the full duration
        // of this callback.
        let dev = unsafe { &*dev.cast::<device::Device<device::BoundInternal>>() };
        // SAFETY: By the bus device trait invariant, subtracting the declared byte offset yields a
        // valid reference to the enclosing bus device that remains bound for this callback.
        let bus_dev = unsafe { D::from_device(dev) };
        // SAFETY: The caller guarantees the device stays bound and serialized against unbinding, so
        // the pinned driver private data initialized during probing remains valid and alive here.
        let data = unsafe { dev.drvdata_borrow::<L::DriverData<'_>>() };
        error::from_result(|| {
            if is_resume {
                T::resume(bus_dev, data)?;
            } else {
                T::suspend(bus_dev, data)?;
            }
            Ok(0)
        })
    }

    /// # Safety
    ///
    /// The caller must pass a valid generic device pointer embedded within a bound bus device
    /// whose driver private data remains initialized and alive for the entire duration of the call,
    /// serialized against device unbinding.
    #[cfg(CONFIG_PM_SLEEP)]
    unsafe extern "C" fn suspend_callback(dev: *mut bindings::device) -> c_int {
        // SAFETY: The caller guarantees the same preconditions required by the shared sleep
        // callback helper.
        unsafe { Self::sleep_callback(dev, false) }
    }

    /// # Safety
    ///
    /// The caller must pass a valid generic device pointer embedded within a bound bus device
    /// whose driver private data remains initialized and alive for the entire duration of the call,
    /// serialized against device unbinding.
    #[cfg(CONFIG_PM_SLEEP)]
    unsafe extern "C" fn resume_callback(dev: *mut bindings::device) -> c_int {
        // SAFETY: The caller guarantees the same preconditions required by the shared sleep
        // callback helper.
        unsafe { Self::sleep_callback(dev, true) }
    }
}
