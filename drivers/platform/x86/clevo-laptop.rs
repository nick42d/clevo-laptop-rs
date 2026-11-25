// SPDX-License-Identifier: GPL-2.0

//! Clevo Laptop Driver.
//!
//! Currently supports only the 5-step white keyboard backlight on Clevo
//! NLx0AU boards (e.g., Metabox Edge NL57AU).
//!
//! Copyright (C) 2026 Nick Dowsett <nick42d@gmail.com>.
//!
//! Inspired by Tuxedo Computers' drivers.

use core::f32::MAX_10_EXP;

use kernel::{
    self,
    acpi,
    device,
    dmi,
    driver,
    input,
    led::{
        self,
        LedOps,
        Normal, //
    },
    notifier::{
        self,
        BlockingNotifierHandler,
        NotifyResult, //
    },
    platform,
    prelude::*,
    sync::{
        aref::ARef,
        atomic::{
            Atomic,
            AtomicType,
            Relaxed, //
        },
        Arc, //
    },
    time::{
        delay::fsleep,
        Delta, //
    },
    wmi, //
};

/// # Note
///
/// This GUID is non-unique (shared by Uniwill for example) and cannot be trusted
/// to uniquely identify a Clevo device.
const CLEVO_WMI_EVENT_GUID: &CStr = c"ABBC0F6B-8EA1-11D1-00A0-C90629100000";
const CLEVO_WMI_METHOD_GUID: &CStr = c"ABBC0F6D-8EA1-11D1-00A0-C90629100000";
const CLEVO_ACPI_HID: &CStr = c"CLV0001";
const CLEVO_ACPI_DSM_UUID: &CStr = c"93f224e4-fbdc-4bbf-add6-db71bdc0afad";
/// DMI board name allowlist, restricted to tested boards since the WMI GUID is not
/// unique.
const SUPPORTED_BOARDS: &[&CStr] = &[c"NLx0AU"];
const CLEVO_EC_CMD_GET_EVENT: u8 = 0x01;
const CLEVO_EC_CMD_GET_SPECS: u8 = 0x0D;
const CLEVO_EC_CMD_GET_BIOS_FEATURES_1: u8 = 0x52;
const CLEVO_EC_CMD_GET_BIOS_FEATURES_2: u8 = 0x7A;
const CLEVO_EC_CMD_SET_KB_WHITE_LEDS: u8 = 0x27;
const CLEVO_EC_CMD_GET_KB_WHITE_LEDS: u8 = 0x3D;
const CLEVO_EC_CMD_SET_EVENTS_ENABLED: u8 = 0x46;
const CLEVO_BIOS_FEATURE_CODE_WHITE_ONLY_KB: u32 = 0x4000_0000;
const CLEVO_BIOS_FEATURE_CODE_3_ZONE_RGB_KB: u32 = 0x0040_0000;
const CLEVO_BIOS_FEATURE_CODE_WHITE_ONLY_KB_MAX_5: u32 = 0x4000;
const CLEVO_EC_WMI_INSTANCE: u8 = 0;

const CLEVO_KEYMAP: input::Keymap<10> = input::Keymap::new([
    input::KeyEntry::key(0x81, input::KeyCode::KBDILLUMDOWN),
    input::KeyEntry::key(0x82, input::KeyCode::KBDILLUMUP),
    input::KeyEntry::key(0x9F, input::KeyCode::KBDILLUMTOGGLE),
    input::KeyEntry::key(0x20, input::KeyCode::KBDILLUMDOWN),
    input::KeyEntry::key(0x21, input::KeyCode::KBDILLUMUP),
    input::KeyEntry::key(0x3F, input::KeyCode::KBDILLUMTOGGLE),
    input::KeyEntry::key(0x5D, input::KeyCode::F21),
    input::KeyEntry::key(0x85, input::KeyCode::RFKILL),
    input::KeyEntry::ignore(0xFA),
    input::KeyEntry::ignore(0xFB),
]);

module! {
    type: ClevoLaptopModule,
    name: "clevo-laptop",
    authors: ["Nick Dowsett <nick42d@gmail.com>"],
    description: "Clevo Laptop Driver (Keyboard Backlight)",
    license: "GPL",
}

/// Represents a query that can run on the Clevo Embedded Controller (EC).
///
/// # Endianness note
/// Clevo EC sends and receives little endian data.
/// As this is a `platform/x86` driver, no conversion is required.
trait EcQuery {
    type Output;
    /// EC method code.
    fn cmd(&self) -> u8;
    /// EC method args.
    fn args(&self) -> EcMethodArgs;
    fn expects_buffer() -> bool {
        false
    }
    /// Each command must know how to deserialize itself from the raw EC output.
    fn deserialize_output(output: &[u8]) -> Result<Self::Output>;
}

struct ClevoEc<'bound> {
    backend: EcInterface<'bound>,
    brightness: Atomic<Brightness>,
}

impl ClevoEc<'_> {
    fn restore(&self) {
        let dev = self.backend.as_dev();
        if let Err(e) = self.backend.query(SetEventsEnabled) {
            dev_warn!(dev, "Error {e:?} enabling EC events on resume.\n");
        }
        let brightness = self.brightness.load(Relaxed);
        if let Err(e) = self.backend.query(SetWhiteBrightness(brightness)) {
            dev_warn!(dev, "Error {e:?} restoring keyboard brightness on resume.\n");
        }
    }
}

struct WmiEventHandler<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    input: Arc<input::SparseInputDevice<'bound>>,
}

impl BlockingNotifierHandler for WmiEventHandler<'_> {
    fn notify(&self, _action: usize, _data: &()) -> NotifyResult {
        match self.ec.backend.query(GetEvent) {
            Ok(event) => handle_ec_event(self.ec.backend.as_dev(), &self.input, event),
            Err(e) => dev_dbg!(self.ec.backend.as_dev(), "Error {e:?} reading EC event.\n"),
        }
        NotifyResult::Ok
    }
}

static WMI_EVENT_NOTIFIER: notifier::BlockingNotifierHead<()> =
    // SAFETY: Initialized once during module initialization before any driver is registered and
    // never uninitialized while the module remains loaded.
    unsafe { notifier::BlockingNotifierHead::new_uninit() };

fn handle_ec_event(dev: &device::Device, input: &input::SparseInputDevice<'_>, event: u32) {
    if !input.report_event::<true>(event, 1) {
        dev_dbg!(dev, "Unknown Clevo EC event: 0x{event:02x}\n");
    }
}

fn restore_wmi_state(dev: &wmi::Device<device::Bound>, brightness: Brightness) {
    if let Err(e) = EcInterface::query_wmi_bound(dev, SetEventsEnabled) {
        dev_warn!(dev.as_ref(), "Error {e:?} enabling EC events on resume.\n");
    }
    if let Err(e) = EcInterface::query_wmi_bound(dev, SetWhiteBrightness(brightness)) {
        dev_warn!(
            dev.as_ref(),
            "Error {e:?} restoring keyboard brightness on resume.\n"
        );
    }
}

/// RAII guard for Clevo Laptop Module holding all subsystem drivers e.g WMI.
enum ClevoLaptopModule {
    Acpi {
        _acpi_driver: Pin<KBox<driver::Registration<platform::Adapter<AcpiDriver>>>>,
    },
    Wmi {
        _wmi_event_driver: Pin<KBox<wmi::Registration<WmiEventDriver>>>,
        _wmi_driver: Pin<KBox<wmi::Registration<WmiDriver>>>,
    },
}

impl kernel::InPlaceModule for ClevoLaptopModule {
    fn init(module: &'static ThisModule) -> impl PinInit<Self, Error> {
        if dmi::get_system_info(dmi::Field::BoardName)
            .is_none_or(|board| !SUPPORTED_BOARDS.contains(&board))
        {
            return Err(ENODEV);
        }
        if acpi::dev_present(CLEVO_ACPI_HID) {
            let acpi_driver = KBox::pin_init(
                driver::Registration::new(c"clevo-laptop-acpi", module),
                GFP_KERNEL,
            )?;
            return Ok(Self::Acpi {
                _acpi_driver: acpi_driver,
            });
        }
        // SAFETY: Called once during module initialization before any driver registration or
        // callback can access the shared event notifier.
        unsafe { WMI_EVENT_NOTIFIER.init(c"WMI_EVENT_NOTIFIER", kernel::static_lock_class!()) };
        let wmi_event_driver = KBox::pin_init(
            wmi::Registration::new(c"clevo-laptop-events", module),
            GFP_KERNEL,
        )?;
        let wmi_driver = KBox::pin_init(
            wmi::Registration::new(c"clevo-laptop", module),
            GFP_KERNEL,
        )?;
        Ok(Self::Wmi {
            _wmi_event_driver: wmi_event_driver,
            _wmi_driver: wmi_driver,
        })
    }
}

struct ClevoDevice<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    _led: LedRegistration<'bound>,
    input: Arc<input::SparseInputDevice<'bound>>,
}

fn enable_ec_events(dev: &device::Device, ec: &ClevoEc<'_>) {
    if let Err(e) = ec.backend.query(SetEventsEnabled) {
        dev_warn!(dev, "Error {e:?} enabling EC events.\n");
    }
}

fn probe_device<'bound>(
    dev: &'bound device::Device<device::Bound>,
    backend: EcInterface<'bound>,
) -> Result<ClevoDevice<'bound>> {
    backend.query(GetBiosFeatures1).map_err(|_| ENODEV)?;

    // MVP: Only the NL57AU 5-step white backlight is supported.
    if backend.detect_backlight_type()? != Some(KbBacklightType::FixedColor) {
        return Err(ENODEV);
    }
    let has_white_5 = backend
        .query(GetBiosFeatures2)
        .is_ok_and(|feat2| feat2.has_white_only_kb_max_5());
    if !has_white_5 {
        return Err(ENODEV);
    }

    let initial_brightness = backend
        .query(GetWhiteBrightness)
        .and_then(|b| (b <= Brightness::MAX_WHITE_5).then_some(b).ok_or(ERANGE))
        .unwrap_or_else(|e| {
            dev_warn!(
                dev,
                "Error {e:?} reading keyboard brightness on initialization.\n"
            );
            if let Err(err) = backend.query(SetWhiteBrightness(Brightness::OFF)) {
                dev_dbg!(dev, "Error {err:?} resetting keyboard brightness.\n");
            }
            Brightness::OFF
        });

    let ec = Arc::new(
        ClevoEc {
            backend,
            brightness: Atomic::new(initial_brightness),
        },
        GFP_KERNEL,
    )?;

    let led_dev = KBox::pin_init(
        led::DeviceBuilder::new()
            .name(c"white:kbd_backlight")
            .color(led::Color::White)
            .initial_brightness(initial_brightness.raw().into())
            .build(dev, Ok::<_, Error>(FixedColorLedOperations { ec: ec.clone() })),
        GFP_KERNEL,
    )?;

    let input = Arc::pin_init(
        input::Builder::new()?
            .name(c"Clevo Keyboard")
            .phys(c"clevo-laptop/input0")
            .setup_sparse_keymap(&CLEVO_KEYMAP)?
            .register(dev),
        GFP_KERNEL,
    )?;

    Ok(ClevoDevice {
        ec,
        _led: LedRegistration::White5Step { _dev: led_dev },
        input,
    })
}

#[pin_data]
struct WmiDeviceData<'bound> {
    // Dropped first so in-flight WMI event callbacks are drained before `device` tears down.
    #[pin]
    _notifier: notifier::BlockingNotifierRegistration<'static, WmiEventHandler<'bound>>,
    device: ClevoDevice<'bound>,
}

struct WmiDriver;

kernel::wmi_device_table!(WMI_TABLE, [wmi::DeviceId::new(CLEVO_WMI_METHOD_GUID)]);

#[vtable]
impl wmi::Driver for WmiDriver {
    type Data<'bound> = WmiDeviceData<'bound>;
    const ID_TABLE: wmi::IdTable = &WMI_TABLE;
    fn probe<'bound>(
        dev: &'bound wmi::Device<device::Core<'_>>,
    ) -> impl PinInit<Self::Data<'bound>, Error> + 'bound {
        pin_init::pin_init_scope(move || {
            let backend = EcInterface::Wmi(dev);
            let device = probe_device(dev.as_ref(), backend)?;

            enable_ec_events(dev.as_ref(), &device.ec);

            let ec = device.ec.clone();
            let input = device.input.clone();
            Ok(try_pin_init!(WmiDeviceData {
                // SAFETY: `WmiDeviceData<'bound>` is owned by `wmi::Driver` and dropped before
                // unbind, so the registration is never forgotten before `'bound` ends.
                _notifier <- unsafe {
                    WMI_EVENT_NOTIFIER.register(0, WmiEventHandler { ec, input })
                },
                device,
            }))
        })
    }

    fn resume<'bound>(
        dev: &'bound wmi::Device<device::Bound>,
        data: Pin<&Self::Data<'bound>>,
    ) -> Result {
        let brightness = data.device.ec.brightness.load(Relaxed);
        restore_wmi_state(dev, brightness);
        Ok(())
    }
}

struct AcpiNotifyHandler<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    input: Arc<input::SparseInputDevice<'bound>>,
}

impl acpi::NotifyHandler for AcpiNotifyHandler<'_> {
    fn notify(&self, event: u32) {
        let polled = self
            .ec
            .backend
            .query(GetEvent)
            .inspect_err(|e| {
                dev_dbg!(
                    self.ec.backend.as_dev(),
                    "Error {e:?} reading ACPI EC event.\n"
                );
            })
            .ok();
        let code = if event == 0x80 {
            polled.unwrap_or(event)
        } else {
            event
        };
        handle_ec_event(self.ec.backend.as_dev(), &self.input, code);
    }
}

struct AcpiDeviceData<'bound> {
    _notify: acpi::NotifyGuard<'bound, AcpiNotifyHandler<'bound>>,
    device: ClevoDevice<'bound>,
}

struct AcpiDriver;

kernel::acpi_device_table!(
    ACPI_TABLE,
    <AcpiDriver as platform::Driver>::IdInfo,
    [(acpi::DeviceId::new(CLEVO_ACPI_HID), ())]
);

impl platform::Driver for AcpiDriver {
    type IdInfo = ();
    type Data<'bound> = AcpiDeviceData<'bound>;
    const ACPI_ID_TABLE: Option<acpi::IdTable<Self::IdInfo>> = Some(&ACPI_TABLE);
    const PM_OPS: Option<platform::PmOps<Self>> = Some(platform::PmOps::OPS);

    fn probe<'bound>(
        dev: &'bound platform::Device<device::Core<'_>>,
        _id_info: Option<&'bound Self::IdInfo>,
    ) -> impl PinInit<Self::Data<'bound>, Error> + 'bound {
        let adev = acpi::Device::companion(dev.as_ref()).ok_or(ENODEV)?;
        let dsm_guid = acpi::Guid::parse(CLEVO_ACPI_DSM_UUID)?;
        let device = probe_device(
            dev.as_ref(),
            EcInterface::Acpi {
                dev: dev.as_ref().into(),
                adev: adev.clone(),
                dsm_guid,
            },
        )?;
        let notify = adev.install_notify_handler(
            dev.as_ref(),
            acpi::NotifyType::All,
            AcpiNotifyHandler {
                ec: device.ec.clone(),
                input: device.input.clone(),
            },
        )?;
        enable_ec_events(dev.as_ref(), &device.ec);
        Ok(AcpiDeviceData {
            _notify: notify,
            device,
        })
    }
}

#[vtable]
impl platform::SleepOps for AcpiDriver {
    fn resume<'bound>(
        _dev: &'bound platform::Device<device::Bound>,
        data: Pin<&<Self as platform::Driver>::Data<'bound>>,
    ) -> Result {
        data.device.ec.restore();
        Ok(())
    }
}

struct WmiEventDriver;

kernel::wmi_device_table!(WMI_EVENT_TABLE, [wmi::DeviceId::new(CLEVO_WMI_EVENT_GUID)]);

#[vtable]
impl wmi::Driver for WmiEventDriver {
    type Data<'bound> = Self;
    const ID_TABLE: wmi::IdTable = &WMI_EVENT_TABLE;

    fn probe<'bound>(
        _dev: &'bound wmi::Device<device::Core<'_>>,
    ) -> impl PinInit<Self::Data<'bound>, Error> + 'bound {
        Ok(WmiEventDriver)
    }

    fn notify<'bound>(
        _dev: &'bound wmi::Device<device::Bound>,
        _data: Pin<&Self::Data<'bound>>,
        _event_data: &[u8],
    ) {
        WMI_EVENT_NOTIFIER.call_chain(0, &());
    }
}

/// RAII guard for Clevo LED device holding the appropriate sysfs device for the backlight type.
enum LedRegistration<'bound> {
    White5Step {
        _dev: Pin<
            KBox<
                led::Device<'bound, FixedColorLedOperations<'bound, { Brightness::MAX_WHITE_5.raw() }>>,
            >,
        >,
    },
}

/// Represents how to perform LED operations for a Clevo single-color LED keyboard, generic over
/// `MAX_BRIGHTNESS`.
struct FixedColorLedOperations<'bound, const MAX_BRIGHTNESS: u8> {
    ec: Arc<ClevoEc<'bound>>,
}
#[vtable]
impl<'bound, const MAX_BRIGHTNESS: u8> LedOps for FixedColorLedOperations<'bound, MAX_BRIGHTNESS> {
    const BLOCKING: bool = true;
    const MAX_BRIGHTNESS: u32 = MAX_BRIGHTNESS as u32;
    type Mode = Normal;

    fn brightness_set<'b>(
        self: &<Self::Mode as led::Mode>::Device<'b, Self>,
        brightness: u32,
    ) -> Result<()> {
        let clamped = u8::try_from(brightness)
            .unwrap_or(MAX_BRIGHTNESS)
            .min(MAX_BRIGHTNESS);
        self.ec
            .backend
            .query(SetWhiteBrightness(Brightness::new(clamped)))?;
        self.ec.brightness.store(Brightness::new(clamped), Relaxed);
        Ok(())
    }
}

/// Interface to Clevo Embedded Controller.
enum EcInterface<'bound> {
    Wmi(&'bound wmi::Device<device::Bound>),
    Acpi {
        dev: ARef<device::Device>,
        adev: ARef<acpi::Device>,
        dsm_guid: acpi::Guid,
    },
}
impl EcInterface<'_> {
    fn as_dev(&self) -> &device::Device {
        match self {
            Self::Wmi(wdev) => wdev.as_ref(),
            Self::Acpi { dev, .. } => dev,
        }
    }

    fn query_with<Q, F>(dev: &device::Device, query: Q, invoke: F) -> Result<Q::Output>
    where
        Q: EcQuery + core::fmt::Debug,
        Q::Output: core::fmt::Debug,
        F: FnOnce(u8, &EcMethodArgs) -> Result<Q::Output>,
    {
        let cmd = query.cmd();
        let arg = query.args();

        dev_dbg!(dev, "ec cmd {query:?} method_id 0x{cmd:02x} arg {arg:x?}\n");
        let res = invoke(cmd, &arg)?;
        dev_dbg!(dev, "ec cmd {query:?} -> {res:?}\n");
        Ok(res)
    }

    fn query_wmi_bound<Q>(wdev: &wmi::Device<device::Bound>, query: Q) -> Result<Q::Output>
    where
        Q: EcQuery + core::fmt::Debug,
        Q::Output: core::fmt::Debug,
    {
        Self::query_with(wdev.as_ref(), query, |cmd, arg| {
            let buf = wdev.invoke_method(
                CLEVO_EC_WMI_INSTANCE,
                cmd.into(),
                arg.as_bytes(),
                core::mem::size_of::<Q::Output>(),
            )?;
            Q::deserialize_output(&buf)
        })
    }

    /// Send a query to the EC, receiving a response.
    fn query<Q>(&self, query: Q) -> Result<Q::Output>
    where
        Q: EcQuery + core::fmt::Debug,
        Q::Output: core::fmt::Debug,
    {
        Self::query_with(self.as_dev(), query, |cmd, arg| match self {
            Self::Wmi(wdev) => {
                let buf = wdev.invoke_method(
                    CLEVO_EC_WMI_INSTANCE,
                    cmd.into(),
                    arg.as_bytes(),
                    core::mem::size_of::<Q::Output>(),
                )?;
                Q::deserialize_output(&buf)
            }
            Self::Acpi { adev, dsm_guid, .. } => {
                let EcMethodArgs::Scalar(val) = *arg;
                let arg_obj = acpi::Object::integer(val.into());
                let pkg = acpi::Object::package(core::slice::from_ref(&arg_obj))?;
                let out = adev.evaluate_dsm(dsm_guid, 0, cmd.into(), Some(&pkg))?;
                let obj = out.as_object();
                if Q::expects_buffer() {
                    let bytes = obj.as_buffer().ok_or(ENODATA)?;
                    Q::deserialize_output(bytes)
                } else if let Some(val) = obj.as_integer() {
                    let bytes = val.to_le_bytes();
                    Q::deserialize_output(&bytes)
                } else if let Some(bytes) = obj.as_buffer() {
                    Q::deserialize_output(bytes)
                } else {
                    Err(ENODATA)
                }
            }
        })
    }
    /// Detect backlight type e.g white.
    fn detect_backlight_type(&self) -> Result<Option<KbBacklightType>> {
        const MAX_RETRIES: usize = 3;
        const RETRY_SLEEP_DURATION: Delta = Delta::from_millis(50);

        for attempt in 0..MAX_RETRIES {
            if attempt != 0 {
                pr_debug!(
                    "KbBacklightType::None probably wrong, retrying - attempt {} of {}\n",
                    attempt,
                    MAX_RETRIES - 1
                );
                fsleep(RETRY_SLEEP_DURATION);
            }
            if let Ok(specs) = self.query(GetSpecs) {
                let backlight_type = specs.kb_backlight_type();
                if backlight_type != Ok(None) {
                    return backlight_type.map_err(|_| ENODEV);
                }
            }
        }

        // Check for devices <= Intel 8th gen (only white only, 3 zone RGB,
        // or no backlight on these devices)
        let feat1 = self.query(GetBiosFeatures1).map_err(|_| ENODEV)?;
        if feat1.has_3_zone_rgb_kb() {
            Ok(Some(KbBacklightType::ThreeZoneRgb))
        } else if feat1.has_white_only_kb() {
            Ok(Some(KbBacklightType::FixedColor))
        } else {
            Ok(None)
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Copy, Clone)]
#[repr(transparent)]
struct Brightness(u8);
impl Brightness {
    const OFF: Self = Self(0);
    const MAX_WHITE_5: Self = Self(5);
    const fn new(val: u8) -> Self {
        Self(val)
    }
    const fn raw(self) -> u8 {
        self.0
    }
}
// SAFETY: This wrapper has the same size, alignment, and valid bit patterns as a signed byte.
unsafe impl AtomicType for Brightness {
    type Repr = i8;
}

/// Keyboard backlight type - e.g Fixed Color
#[derive(PartialEq)]
#[repr(u8)]
enum KbBacklightType {
    FixedColor = 0x01,
    ThreeZoneRgb = 0x02,
    OneZoneRgb = 0x06,
    PerKeyRgb = 0xF3,
}
impl KbBacklightType {
    const fn from_raw(raw: u8) -> Result<Option<Self>, u8> {
        match raw {
            0x01 => Ok(Some(KbBacklightType::FixedColor)),
            0x02 => Ok(Some(KbBacklightType::ThreeZoneRgb)),
            0x06 => Ok(Some(KbBacklightType::OneZoneRgb)),
            0xF3 => Ok(Some(KbBacklightType::PerKeyRgb)),
            0x00 => Ok(None),
            other => Err(other),
        }
    }
}

/// Args for a command sent to the EC.
#[derive(Debug)]
enum EcMethodArgs {
    Scalar(u32),
}
impl EcMethodArgs {
    /// Convert to the type expected by the EC.
    fn as_bytes(&self) -> &[u8] {
        match self {
            // Clevo EC expects little-endian integers; x86 is always little-endian.
            Self::Scalar(val) => val.as_bytes(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetEvent;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetWhiteBrightness(Brightness);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetWhiteBrightness;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetEventsEnabled;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetSpecs;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetBiosFeatures1;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetBiosFeatures2;

impl EcQuery for GetEvent {
    type Output = u32;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_EVENT
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(0)
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (val, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(val)
    }
}
impl EcQuery for SetWhiteBrightness {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_SET_KB_WHITE_LEDS
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(self.0.raw().into())
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}
impl EcQuery for GetWhiteBrightness {
    type Output = Brightness;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_KB_WHITE_LEDS
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(0)
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (raw, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        let brightness_u8 = u8::try_from(raw).map_err(|_| EPROTO)?;
        Ok(Brightness::new(brightness_u8))
    }
}
impl EcQuery for SetEventsEnabled {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_SET_EVENTS_ENABLED
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(0)
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}
impl EcQuery for GetBiosFeatures1 {
    type Output = BiosFeatures1;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_BIOS_FEATURES_1
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(0)
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (feat, _) = BiosFeatures1::read_from_prefix(output).map_err(|_| ENODATA)?;
        if feat == BiosFeatures1::INVALID {
            return Err(ENODEV);
        }
        Ok(feat)
    }
}
impl EcQuery for GetBiosFeatures2 {
    type Output = BiosFeatures2;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_BIOS_FEATURES_2
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(0)
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (feat, _) = BiosFeatures2::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(feat)
    }
}
impl EcQuery for GetSpecs {
    type Output = Specs;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_SPECS
    }
    fn args(&self) -> EcMethodArgs {
        EcMethodArgs::Scalar(0)
    }
    fn expects_buffer() -> bool {
        true
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (specs, _) = Specs::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(specs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, FromBytes)]
struct BiosFeatures1(u32);
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromBytes)]
struct BiosFeatures2(u32);
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromBytes)]
struct Specs([u8; 16]);

impl BiosFeatures1 {
    const INVALID: Self = Self(0xFFFF_FFFF);
    const fn has_white_only_kb(self) -> bool {
        (self.0 & CLEVO_BIOS_FEATURE_CODE_WHITE_ONLY_KB) != 0
    }
    const fn has_3_zone_rgb_kb(self) -> bool {
        (self.0 & CLEVO_BIOS_FEATURE_CODE_3_ZONE_RGB_KB) != 0
    }
}
impl BiosFeatures2 {
    const fn has_white_only_kb_max_5(self) -> bool {
        (self.0 & CLEVO_BIOS_FEATURE_CODE_WHITE_ONLY_KB_MAX_5) != 0
    }
}
impl Specs {
    const fn kb_backlight_type(&self) -> Result<Option<KbBacklightType>, u8> {
        KbBacklightType::from_raw(self.0[0x0F])
    }
}
