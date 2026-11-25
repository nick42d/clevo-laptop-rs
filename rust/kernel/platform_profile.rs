// SPDX-License-Identifier: GPL-2.0

use crate::{
    bindings,
    device,
    error,
    prelude::*, //
};
use core::{
    marker::PhantomData,
    ptr::NonNull, //
};

#[non_exhaustive]
#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Profile {
    LowPower = bindings::platform_profile_option_PLATFORM_PROFILE_LOW_POWER,
    Cool = bindings::platform_profile_option_PLATFORM_PROFILE_COOL,
    Quiet = bindings::platform_profile_option_PLATFORM_PROFILE_QUIET,
    Balanced = bindings::platform_profile_option_PLATFORM_PROFILE_BALANCED,
    BalancedPerformance = bindings::platform_profile_option_PLATFORM_PROFILE_BALANCED_PERFORMANCE,
    Performance = bindings::platform_profile_option_PLATFORM_PROFILE_PERFORMANCE,
    MaxPower = bindings::platform_profile_option_PLATFORM_PROFILE_MAX_POWER,
    Custom = bindings::platform_profile_option_PLATFORM_PROFILE_CUSTOM,
}

static_assert!(bindings::platform_profile_option_PLATFORM_PROFILE_LAST <= c_ulong::BITS);

impl Profile {
    const fn try_from_raw(raw: bindings::platform_profile_option) -> Option<Self> {
        match raw {
            bindings::platform_profile_option_PLATFORM_PROFILE_LOW_POWER => Some(Self::LowPower),
            bindings::platform_profile_option_PLATFORM_PROFILE_COOL => Some(Self::Cool),
            bindings::platform_profile_option_PLATFORM_PROFILE_QUIET => Some(Self::Quiet),
            bindings::platform_profile_option_PLATFORM_PROFILE_BALANCED => Some(Self::Balanced),
            bindings::platform_profile_option_PLATFORM_PROFILE_BALANCED_PERFORMANCE => {
                Some(Self::BalancedPerformance)
            }
            bindings::platform_profile_option_PLATFORM_PROFILE_PERFORMANCE => {
                Some(Self::Performance)
            }
            bindings::platform_profile_option_PLATFORM_PROFILE_MAX_POWER => Some(Self::MaxPower),
            bindings::platform_profile_option_PLATFORM_PROFILE_CUSTOM => Some(Self::Custom),
            _ => None,
        }
    }

    const fn into_raw(self) -> bindings::platform_profile_option {
        match self {
            Self::LowPower => bindings::platform_profile_option_PLATFORM_PROFILE_LOW_POWER,
            Self::Cool => bindings::platform_profile_option_PLATFORM_PROFILE_COOL,
            Self::Quiet => bindings::platform_profile_option_PLATFORM_PROFILE_QUIET,
            Self::Balanced => bindings::platform_profile_option_PLATFORM_PROFILE_BALANCED,
            Self::BalancedPerformance => {
                bindings::platform_profile_option_PLATFORM_PROFILE_BALANCED_PERFORMANCE
            }
            Self::Performance => bindings::platform_profile_option_PLATFORM_PROFILE_PERFORMANCE,
            Self::MaxPower => bindings::platform_profile_option_PLATFORM_PROFILE_MAX_POWER,
            Self::Custom => bindings::platform_profile_option_PLATFORM_PROFILE_CUSTOM,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ProfileChoices(c_ulong);

impl ProfileChoices {
    pub const EMPTY: Self = Self(0);

    pub const fn with(self, profile: Profile) -> Self {
        const ONE: c_ulong = 1;
        Self(self.0 | (ONE << (profile as u32)))
    }
}

pub trait ProfileOps: Send + Sync {
    const NAME: &'static CStr;
    const CHOICES: ProfileChoices;

    fn profile_get(&self) -> Result<Profile>;

    fn profile_set(&self, profile: Profile) -> Result;
}

struct Adapter<T: ProfileOps>(PhantomData<T>);

impl<T: ProfileOps> Adapter<T> {
    const OPS: bindings::platform_profile_ops = bindings::platform_profile_ops {
        probe: Some(Self::probe_callback),
        hidden_choices: None,
        profile_get: Some(Self::profile_get_callback),
        profile_set: Some(Self::profile_set_callback),
    };

    /// # Safety
    ///
    /// The caller must pass a valid writable choices bitmap word pointer sized for at least one
    /// unsigned long during handler registration.
    unsafe extern "C" fn probe_callback(_drvdata: *mut c_void, choices: *mut c_ulong) -> c_int {
        // SAFETY: Registration passes a writable pointer to the single-word zero-initialized
        // choices bitmap array in the handler allocation.
        unsafe { *choices = T::CHOICES.0 };
        0
    }

    /// # Safety
    ///
    /// The caller must pass a registered profile handler device whose driver private data points
    /// to a live pinned context and a valid writable profile output slot.
    unsafe extern "C" fn profile_get_callback(
        dev: *mut bindings::device,
        profile: *mut bindings::platform_profile_option,
    ) -> c_int {
        // SAFETY: Registration attached the pinned heap context as device driver data, and removal
        // drains active attribute reads and profile queries before freeing the context.
        let data = unsafe { &*bindings::dev_get_drvdata(dev).cast::<T>() };
        error::from_result(|| {
            let out = data.profile_get()?;
            // SAFETY: The caller passes a valid writable profile output pointer for this call.
            unsafe { *profile = out.into_raw() };
            Ok(0)
        })
    }

    /// # Safety
    ///
    /// The caller must pass a registered profile handler device whose driver private data points
    /// to a live pinned context.
    unsafe extern "C" fn profile_set_callback(
        dev: *mut bindings::device,
        profile: bindings::platform_profile_option,
    ) -> c_int {
        let Some(p) = Profile::try_from_raw(profile) else {
            return EINVAL.to_errno();
        };
        // SAFETY: Registration attached the pinned heap context as device driver data, and removal
        // drains active attribute writes and profile updates before freeing the context.
        let data = unsafe { &*bindings::dev_get_drvdata(dev).cast::<T>() };
        error::from_result(|| {
            data.profile_set(p)?;
            Ok(0)
        })
    }
}

pub struct Device<'bound, T: ProfileOps + 'bound> {
    ppdev: NonNull<bindings::device>,
    _data: Pin<KBox<T>>,
    _p: PhantomData<&'bound ()>,
}

// SAFETY: Owning a registered profile device transfers exclusive ownership of the handler device
// handle and pinned driver context, and removal synchronizes under subsystem locks.
unsafe impl<T: ProfileOps> Send for Device<'_, T> {}

// SAFETY: Shared references expose no interior mutability on the handler device handle or pinned
// context outside synchronized driver state.
unsafe impl<T: ProfileOps> Sync for Device<'_, T> {}

impl<'bound, T: ProfileOps + 'bound> Device<'bound, T> {
    pub fn register(
        dev: &'bound device::Device<device::Bound>,
        data: impl PinInit<T, Error>,
    ) -> Result<Self> {
        let data = KBox::pin_init(data, GFP_KERNEL)?;
        let raw_data: *mut c_void = (&raw const *data).cast_mut().cast();
        // SAFETY: Registration receives a live bound parent device, a static null-terminated handler
        // name stored by pointer for the registration lifetime, the pinned heap driver context, and
        // a static operations table whose callbacks stay valid until destructor removal completes.
        let ppdev = error::from_err_ptr(unsafe {
            bindings::platform_profile_register(
                dev.as_raw(),
                T::NAME.as_char_ptr(),
                raw_data,
                &Adapter::<T>::OPS,
            )
        })?;
        let ppdev = NonNull::new(ppdev).ok_or(ENOMEM)?;
        Ok(Self {
            ppdev,
            _data: data,
            _p: PhantomData,
        })
    }
}

impl<T: ProfileOps> Drop for Device<'_, T> {
    fn drop(&mut self) {
        // SAFETY: The stored pointer addresses a live handler class device created by registration,
        // and removing it drains all active subsystem callbacks before the pinned context drops.
        unsafe { bindings::platform_profile_remove(self.ppdev.as_ptr()) };
    }
}
