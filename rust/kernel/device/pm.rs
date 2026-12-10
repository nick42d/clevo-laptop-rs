// SPDX-License-Identifier: GPL-2.0

//! Rust Device Power Management abstractions.
//!
//! C header: [`include/linux/pm.h`](srctree/include/linux/pm.h)

use crate::{
    bindings,
    const_assert, //
};
use core::marker::PhantomData;

pub mod runtime;
pub mod sleep;

/// Default empty `dev_pm_ops` table.
pub const PMOPS_NONE: bindings::dev_pm_ops =
    // SAFETY: `bindings::dev_pm_ops` is `#[repr(C)]`, all fields are nullable
    // function pointers, there is no padding, and the all-zero bit-pattern is valid.
    unsafe { core::mem::MaybeUninit::<bindings::dev_pm_ops>::zeroed().assume_init() };

/// Typed reference to a driver's PM ops.
///
/// Instances of this type are generated from static [`DeviceOps`]
/// and are used by bus registration code to install the matching
/// C `dev_pm_ops` pointer into the driver object.
/// The `A` parameter identifies the bus adapter that is allowed
/// to install the table.
pub struct AdapterOpsRef<'a, A> {
    #[cfg_attr(not(CONFIG_PM), allow(unused))]
    ops: &'a bindings::dev_pm_ops,
    _p: PhantomData<fn() -> *const A>,
}

// SAFETY: `AdapterOpsRef` only contains a shared reference to an immutable
// `dev_pm_ops` table and a type marker. Sharing it between threads cannot
// introduce mutation or aliasing of Rust-owned state.
unsafe impl<A> Sync for AdapterOpsRef<'_, A> {}

impl<A> AdapterOpsRef<'_, A> {
    #[cfg_attr(not(CONFIG_PM), allow(unused))]
    #[inline]
    pub(crate) const fn as_raw(&self) -> *const bindings::dev_pm_ops {
        self.ops
    }
}

/// Device PM ops table typed by bus adapter `A` and bound device type `D`.
///
/// Intended to be constructed by bus-specific helpers, allowing
/// the bus to ensure that the callback device type matches the device
/// supplied by the C driver core.
pub struct DeviceOps<A, D> {
    raw: bindings::dev_pm_ops,
    _p: PhantomData<fn() -> (*const A, *const D)>,
}

// SAFETY: `DeviceOps` wraps an immutable `dev_pm_ops` table of C function pointers and never
// mutates or aliases Rust-owned state, so sharing references across threads is safe.
unsafe impl<A, D> Sync for DeviceOps<A, D> {}

impl<A, D> DeviceOps<A, D> {
    /// Creates a typed `dev_pm_ops` table.
    ///
    /// # Safety
    ///
    /// The caller must guarantee that `A` is the bus adapter that will install
    /// this table into the C driver object, and that `D` is the bound bus device
    /// type corresponding to that adapter.
    pub(crate) const unsafe fn new_unchecked(raw: bindings::dev_pm_ops) -> Self {
        Self {
            raw,
            _p: PhantomData,
        }
    }

    /// Creates a typed `dev_pm_ops` table for a [`runtime::Ops`] implementation.
    ///
    /// # Safety
    ///
    /// Same preconditions as [`Self::new_unchecked`].
    pub(crate) const unsafe fn new_runtime_unchecked<
        T: runtime::Ops<Adapter = A, DeviceType = D>,
    >(
        raw: bindings::dev_pm_ops,
    ) -> Self {
        const_assert!(
            T::HAS_RUNTIME_RESUME == T::HAS_RUNTIME_SUSPEND,
            "runtime suspend and resume callbacks should be implemented together"
        );
        // SAFETY: Same preconditions as `Self::new_unchecked`.
        unsafe { Self::new_unchecked(raw) }
    }

    /// Adds [`sleep::Ops`] callbacks to this `dev_pm_ops` table.
    pub const fn with_sleep<T>(self) -> Self
    where
        A: crate::driver::DriverLayout + 'static,
        for<'a> A::DriverData<'a>: Sync,
        T: sleep::Ops<Adapter = A, DeviceType = D>,
    {
        Self {
            raw: sleep::fill_ops::<T>(self.raw),
            _p: PhantomData,
        }
    }

    /// Provides a typed reference to this `dev_pm_ops` table.
    ///
    /// Bus registration code uses the returned value to install
    /// the ops into the corresponding C driver object.
    /// The returned reference is tied to `A`.
    pub const fn pm_ops(&'static self) -> AdapterOpsRef<'static, A> {
        AdapterOpsRef {
            ops: &self.raw,
            _p: PhantomData,
        }
    }

    /// Returns the raw C PM operations table.
    #[inline]
    pub const fn as_raw(&'static self) -> *const bindings::dev_pm_ops {
        &self.raw
    }
}
