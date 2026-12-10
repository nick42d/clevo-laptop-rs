// SPDX-License-Identifier: GPL-2.0

//! Rust System Sleep Power Management abstractions.
//!
//! C header: [`include/linux/pm.h`](srctree/include/linux/pm.h)

use super::PMOPS_NONE;
#[cfg(CONFIG_PM_SLEEP)]
use crate::error::from_result;
#[cfg(CONFIG_PM_SLEEP)]
use crate::device::BoundInternal;
use crate::{
    bindings,
    device::{
        AsBusDevice,
        Bound,
        Device, //
    },
    driver,
    prelude::*,
};

/// System sleep callbacks (`suspend`, `resume`, `freeze`, `thaw`, `poweroff`, `restore`)
/// implemented by a driver.
#[vtable]
pub trait Ops: Sized
where
    for<'a> <Self::Adapter as driver::DriverLayout>::DriverData<'a>: Sync,
{
    /// The bus adapter that installs the generated PM ops.
    type Adapter: driver::DriverLayout + 'static;

    /// Type of the bound bus device passed to system sleep callbacks.
    type DeviceType: AsBusDevice<Bound>;

    /// System sleep suspend callback (`suspend`, `freeze`, `poweroff`).
    ///
    /// Compiled to `NULL` in `dev_pm_ops` when `CONFIG_PM_SLEEP` is disabled.
    #[optional]
    fn suspend<'bound>(
        _dev: &'bound Self::DeviceType,
        _data: Pin<&<Self::Adapter as driver::DriverLayout>::DriverData<'bound>>,
    ) -> Result;

    /// System sleep resume callback (`resume`, `thaw`, `restore`).
    ///
    /// Compiled to `NULL` in `dev_pm_ops` when `CONFIG_PM_SLEEP` is disabled.
    #[optional]
    fn resume<'bound>(
        _dev: &'bound Self::DeviceType,
        _data: Pin<&<Self::Adapter as driver::DriverLayout>::DriverData<'bound>>,
    ) -> Result;
}

/// System sleep callback entry point.
///
/// # Safety
///
/// `dev` must be a valid `struct device *` embedded in a bound bus device of type `T::DeviceType`
/// whose driver private data (`<T::Adapter as driver::DriverLayout>::DriverData`) remains
/// initialized and alive for the duration of the call, serialized against device unbinding.
#[cfg(CONFIG_PM_SLEEP)]
unsafe fn sleep_callback<T: Ops>(dev: *mut bindings::device, is_resume: bool) -> c_int {
    // SAFETY: The caller guarantees `dev` points to a valid `struct device` for this call.
    let dev: &Device = unsafe { Device::from_raw(dev) };
    // SAFETY: Sleep callbacks are only invoked for bound devices.
    let bound_dev: &Device<Bound> = unsafe { dev.as_bound() };
    // SAFETY: `T::Adapter` and `T::DeviceType` are tied by the bus-specific `sleep_pm_ops` / `with_sleep` constructor.
    let pm_dev: &T::DeviceType = unsafe { T::DeviceType::from_device(bound_dev) };
    // SAFETY: `Device<BoundInternal>` has the same layout as `Device<Bound>`.
    let internal_dev: &Device<BoundInternal> =
        unsafe { &*bound_dev.as_raw().cast::<Device<BoundInternal>>() };
    // SAFETY: The PM core serializes sleep callbacks against unbinding, so driver private data
    // initialized during probe remains valid and alive for this call.
    let data = unsafe {
        internal_dev.drvdata_borrow::<<T::Adapter as driver::DriverLayout>::DriverData<'_>>()
    };
    from_result(|| {
        if is_resume {
            T::resume(pm_dev, data)?;
        } else {
            T::suspend(pm_dev, data)?;
        }
        Ok(0)
    })
}

/// System sleep suspend/freeze/poweroff callback.
///
/// # Safety
///
/// Same preconditions as [`sleep_callback`].
#[cfg(CONFIG_PM_SLEEP)]
unsafe extern "C" fn suspend_callback<T: Ops>(dev: *mut bindings::device) -> c_int {
    // SAFETY: The caller guarantees the preconditions required by `sleep_callback`.
    unsafe { sleep_callback::<T>(dev, false) }
}

/// System sleep resume/thaw/restore callback.
///
/// # Safety
///
/// Same preconditions as [`sleep_callback`].
#[cfg(CONFIG_PM_SLEEP)]
unsafe extern "C" fn resume_callback<T: Ops>(dev: *mut bindings::device) -> c_int {
    // SAFETY: The caller guarantees the preconditions required by `sleep_callback`.
    unsafe { sleep_callback::<T>(dev, true) }
}

/// Populates system sleep callbacks in `base`.
pub(crate) const fn fill_ops<T: Ops>(base: bindings::dev_pm_ops) -> bindings::dev_pm_ops {
    #[cfg(not(CONFIG_PM_SLEEP))]
    {
        base
    }

    #[cfg(CONFIG_PM_SLEEP)]
    {
        let suspend = if T::HAS_SUSPEND {
            Some(suspend_callback::<T> as unsafe extern "C" fn(*mut bindings::device) -> c_int)
        } else {
            None
        };
        let resume = if T::HAS_RESUME {
            Some(resume_callback::<T> as unsafe extern "C" fn(*mut bindings::device) -> c_int)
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
            ..base
        }
    }
}

/// Builds a sleep-only `bindings::dev_pm_ops` table for `T`.
pub(crate) const fn as_c<T: Ops>() -> bindings::dev_pm_ops {
    fill_ops::<T>(PMOPS_NONE)
}
