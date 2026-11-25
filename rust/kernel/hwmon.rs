// SPDX-License-Identifier: GPL-2.0

use crate::{
    bindings,
    device,
    error::{
        self,
        VTABLE_DEFAULT_ERROR, //
    },
    macros::vtable,
    prelude::*, //
};
use core::{
    marker::PhantomData,
    ptr::NonNull, //
};

#[non_exhaustive]
#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SensorType {
    Temp = bindings::hwmon_sensor_types_hwmon_temp,
    Fan = bindings::hwmon_sensor_types_hwmon_fan,
    Pwm = bindings::hwmon_sensor_types_hwmon_pwm,
}

impl SensorType {
    const fn try_from_raw(raw: bindings::hwmon_sensor_types) -> Option<Self> {
        match raw {
            bindings::hwmon_sensor_types_hwmon_temp => Some(Self::Temp),
            bindings::hwmon_sensor_types_hwmon_fan => Some(Self::Fan),
            bindings::hwmon_sensor_types_hwmon_pwm => Some(Self::Pwm),
            _ => None,
        }
    }
}

#[non_exhaustive]
#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TempAttr {
    Input = bindings::hwmon_temp_attributes_hwmon_temp_input,
}

impl TempAttr {
    pub const fn bit(self) -> u32 {
        1u32 << (self as u32)
    }

    pub const fn try_from_raw(raw: u32) -> Option<Self> {
        match raw {
            bindings::hwmon_temp_attributes_hwmon_temp_input => Some(Self::Input),
            _ => None,
        }
    }
}

#[non_exhaustive]
#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PwmAttr {
    Input = bindings::hwmon_pwm_attributes_hwmon_pwm_input,
    Enable = bindings::hwmon_pwm_attributes_hwmon_pwm_enable,
}

impl PwmAttr {
    pub const fn bit(self) -> u32 {
        1u32 << (self as u32)
    }

    pub const fn try_from_raw(raw: u32) -> Option<Self> {
        match raw {
            bindings::hwmon_pwm_attributes_hwmon_pwm_input => Some(Self::Input),
            bindings::hwmon_pwm_attributes_hwmon_pwm_enable => Some(Self::Enable),
            _ => None,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Mode(bindings::umode_t);

impl Mode {
    pub const NONE: Self = Self(0);
    pub const RO: Self = Self(0o444);
    pub const WO: Self = Self(0o200);
    pub const RW: Self = Self(0o644);
}

#[repr(C)]
pub struct ChannelConfig<const N: usize> {
    attrs: [u32; N],
    sentinel: u32,
}

impl<const N: usize> ChannelConfig<N> {
    pub const fn new(attrs: [u32; N]) -> Self {
        Self { attrs, sentinel: 0 }
    }
}

#[repr(transparent)]
pub struct ChannelInfo(bindings::hwmon_channel_info);

// SAFETY: The wrapped channel info descriptor contains only an integer sensor type and an
// immutable pointer to static attribute masks, so sharing it across threads cannot race.
unsafe impl Sync for ChannelInfo {}

impl ChannelInfo {
    pub const fn new<const N: usize>(
        sensor_type: SensorType,
        config: &'static ChannelConfig<N>,
    ) -> Self {
        Self(bindings::hwmon_channel_info {
            type_: sensor_type as bindings::hwmon_sensor_types,
            config: core::ptr::from_ref(config).cast::<u32>(),
        })
    }
}

#[repr(C)]
pub struct ChannelList<const N: usize> {
    entries: [*const bindings::hwmon_channel_info; N],
    sentinel: *const bindings::hwmon_channel_info,
}

// SAFETY: Channel list entries and the terminating null sentinel contain only immutable static
// pointers to read-only channel metadata and can be safely shared across threads.
unsafe impl<const N: usize> Sync for ChannelList<N> {}

impl<const N: usize> ChannelList<N> {
    pub const fn new(entries: [&'static ChannelInfo; N]) -> Self {
        let mut raw = [core::ptr::null(); N];
        let mut i = 0;
        while i < N {
            raw[i] = &entries[i].0;
            i += 1;
        }
        Self {
            entries: raw,
            sentinel: core::ptr::null(),
        }
    }

    pub const fn as_list(&'static self) -> ChannelInfoList {
        ChannelInfoList(core::ptr::from_ref(self).cast())
    }
}

#[derive(Copy, Clone)]
pub struct ChannelInfoList(*const *const bindings::hwmon_channel_info);

// SAFETY: A channel info list pointer always targets a static null-terminated array of static
// channel descriptors, so sharing it across threads cannot race.
unsafe impl Sync for ChannelInfoList {}

#[vtable]
pub trait ChipOps: Send + Sync {
    const NAME: &'static CStr;
    const CHANNELS: ChannelInfoList;

    fn is_visible(&self, sensor: SensorType, attr: u32, channel: usize) -> Mode;

    fn read(&self, sensor: SensorType, attr: u32, channel: usize) -> Result<c_long> {
        let _ = (sensor, attr, channel);
        build_error!(VTABLE_DEFAULT_ERROR)
    }

    fn write(&self, sensor: SensorType, attr: u32, channel: usize, val: c_long) -> Result {
        let _ = (sensor, attr, channel, val);
        build_error!(VTABLE_DEFAULT_ERROR)
    }
}

struct Adapter<T: ChipOps>(PhantomData<T>);

impl<T: ChipOps> Adapter<T> {
    const OPS: bindings::hwmon_ops = bindings::hwmon_ops {
        visible: 0,
        is_visible: Some(Self::is_visible_callback),
        read: if T::HAS_READ {
            Some(Self::read_callback)
        } else {
            None
        },
        read_string: None,
        write: if T::HAS_WRITE {
            Some(Self::write_callback)
        } else {
            None
        },
    };

    const CHIP_INFO: bindings::hwmon_chip_info = bindings::hwmon_chip_info {
        ops: &Self::OPS,
        info: T::CHANNELS.0,
    };

    /// # Safety
    ///
    /// The caller must pass the exact pinned heap driver data pointer supplied at chip
    /// registration while the registered chip device remains live and sysfs removal has not
    /// completed.
    unsafe extern "C" fn is_visible_callback(
        drvdata: *const c_void,
        sensor_type: bindings::hwmon_sensor_types,
        attr: u32,
        channel: c_int,
    ) -> bindings::umode_t {
        let Some(sensor) = SensorType::try_from_raw(sensor_type) else {
            return 0;
        };
        let Ok(ch) = usize::try_from(channel) else {
            return 0;
        };
        // SAFETY: Attribute creation only invokes visibility checks while registration owns the
        // pinned heap context at that pointer.
        let data = unsafe { &*drvdata.cast::<T>() };
        data.is_visible(sensor, attr, ch).0
    }

    /// # Safety
    ///
    /// The caller must pass a registered monitoring device whose driver private data points to a
    /// live pinned context and a valid writable output integer pointer.
    unsafe extern "C" fn read_callback(
        dev: *mut bindings::device,
        sensor_type: bindings::hwmon_sensor_types,
        attr: u32,
        channel: c_int,
        val: *mut c_long,
    ) -> c_int {
        let Some(sensor) = SensorType::try_from_raw(sensor_type) else {
            return EINVAL.to_errno();
        };
        let Ok(ch) = usize::try_from(channel) else {
            return EINVAL.to_errno();
        };
        // SAFETY: Registration attached the pinned heap context as device driver data, and the
        // monitoring core serializes attribute unregistration against active sysfs reads.
        let data = unsafe { &*bindings::dev_get_drvdata(dev).cast::<T>() };
        error::from_result(|| {
            let out = data.read(sensor, attr, ch)?;
            // SAFETY: The monitoring core passes a writable stack slot for the read integer output.
            unsafe { *val = out };
            Ok(0)
        })
    }

    /// # Safety
    ///
    /// The caller must pass a registered monitoring device whose driver private data points to a
    /// live pinned context.
    unsafe extern "C" fn write_callback(
        dev: *mut bindings::device,
        sensor_type: bindings::hwmon_sensor_types,
        attr: u32,
        channel: c_int,
        val: c_long,
    ) -> c_int {
        let Some(sensor) = SensorType::try_from_raw(sensor_type) else {
            return EINVAL.to_errno();
        };
        let Ok(ch) = usize::try_from(channel) else {
            return EINVAL.to_errno();
        };
        // SAFETY: Registration attached the pinned heap context as device driver data, and the
        // monitoring core serializes attribute unregistration against active sysfs writes.
        let data = unsafe { &*bindings::dev_get_drvdata(dev).cast::<T>() };
        error::from_result(|| {
            data.write(sensor, attr, ch, val)?;
            Ok(0)
        })
    }
}

pub struct Device<'bound, T: ChipOps + 'bound> {
    hdev: NonNull<bindings::device>,
    _data: Pin<KBox<T>>,
    _p: PhantomData<&'bound ()>,
}

// SAFETY: Owning a registered monitoring device transfers exclusive ownership of the device handle
// and pinned driver context, and unregistration synchronizes with the device model core.
unsafe impl<T: ChipOps> Send for Device<'_, T> {}

// SAFETY: Shared references expose no interior mutability on the device handle or pinned context
// outside synchronized driver state.
unsafe impl<T: ChipOps> Sync for Device<'_, T> {}

impl<'bound, T: ChipOps + 'bound> Device<'bound, T> {
    pub fn register(
        dev: &'bound device::Device<device::Bound>,
        data: impl PinInit<T, Error>,
    ) -> Result<Self> {
        let name_bytes = T::NAME.to_bytes();
        if name_bytes.is_empty()
            || name_bytes
                .iter()
                .any(|b| matches!(b, b'-' | b'*' | b' ' | b'\t' | b'\n'))
        {
            return Err(EINVAL);
        }
        let data = KBox::pin_init(data, GFP_KERNEL)?;
        let raw_data: *mut c_void = (&raw const *data).cast_mut().cast();
        // SAFETY: All pointers target a live bound parent device, a valid non-empty static name,
        // the live pinned heap context, and a static descriptor table whose lifetime exceeds the
        // registration until destructor unregistration drains callbacks.
        let hdev = error::from_err_ptr(unsafe {
            bindings::hwmon_device_register_with_info(
                dev.as_raw(),
                T::NAME.as_char_ptr(),
                raw_data,
                &Adapter::<T>::CHIP_INFO,
                core::ptr::null_mut(),
            )
        })?;
        let hdev = NonNull::new(hdev).ok_or(ENOMEM)?;
        Ok(Self {
            hdev,
            _data: data,
            _p: PhantomData,
        })
    }
}

impl<T: ChipOps> Drop for Device<'_, T> {
    fn drop(&mut self) {
        // SAFETY: The stored pointer addresses a live registered monitoring device created by
        // registration, and unregistering it drains all active sysfs callbacks before freeing the
        // pinned driver context.
        unsafe { bindings::hwmon_device_unregister(self.hdev.as_ptr()) };
    }
}
