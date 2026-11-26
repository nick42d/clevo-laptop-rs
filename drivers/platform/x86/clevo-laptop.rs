// SPDX-License-Identifier: GPL-2.0

//! Clevo Laptop Driver.
//!
//! Currently supports only the 5-step white keyboard backlight on Clevo
//! NLx0AU boards (e.g., Metabox Edge NL57AU).
//!
//! Copyright (C) 2026 Nick Dowsett <nick42d@gmail.com>.
//!
//! Inspired by TUXEDO Computers' drivers.

use kernel::{
    acpi,
    device::{
        self,
        pm, //
    },
    dmi,
    driver,
    hwmon,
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
    platform_profile,
    power_supply,
    prelude::*,
    sync::{
        aref::ARef,
        atomic::{
            Atomic,
            Relaxed, //
        },
        new_mutex,
        Arc,
        Mutex, //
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
const CLEVO_BIOS_FEATURE_CODE_INVALID: u32 = 0xFFFF_FFFF;
const CLEVO_EC_CMD_SET_KB_WHITE_LEDS: u8 = 0x27;
const CLEVO_EC_CMD_GET_KB_WHITE_LEDS: u8 = 0x3D;
const CLEVO_EC_CMD_SET_EVENTS_ENABLED: u8 = 0x46;
const CLEVO_EC_CMD_CC4: u8 = 0x04;
const CLEVO_EC_CC4_SUBCMD_FLEXI_READ: u32 = 0x1E;
const CLEVO_EC_CC4_SUBCMD_FLEXI_WRITE: u8 = 0x1F;
const CLEVO_EC_CMD_LEGACY_FLEXI_WRITE: u8 = 0x76;
const CLEVO_EC_CMD_LEGACY_FLEXI_READ: u8 = 0x77;
const CLEVO_EC_CMD_GET_FANINFO1: u8 = 0x63;
const CLEVO_EC_CMD_GET_FANINFO2: u8 = 0x64;
const CLEVO_EC_CMD_GET_FANINFO3: u8 = 0x6E;
const CLEVO_EC_CMD_SET_FANSPEED_VALUE: u8 = 0x68;
const CLEVO_EC_CMD_SET_FANSPEED_AUTO: u8 = 0x69;
const CLEVO_EC_CMD_OPT: u8 = 0x79;
const CLEVO_EC_OPT_SUB_SET_PERF_PROFILE: u32 = 0x19;
const CLEVO_PERF_PROFILE_QUIET: u32 = 0x00;
const CLEVO_PERF_PROFILE_LOW_POWER: u32 = 0x01;
const CLEVO_PERF_PROFILE_PERFORMANCE: u32 = 0x02;
const CLEVO_PERF_PROFILE_BALANCED: u32 = 0x03;
const CLEVO_PERF_PROFILE_UNSET: u32 = 0xFF;
const CLEVO_MAX_FANS: usize = 3;
const CLEVO_FAN_AUTO_ALL: u32 = 0x0F;
const CLEVO_FAN_MIN_ON_DUTY: u8 = 63;
const CLEVO_FAN_OFF_THRESHOLD: u8 = 31;
const CLEVO_FAN_SETTLE_DELAY: Delta = Delta::from_millis(100);
const CLEVO_BIOS_FEATURE_CODE_WHITE_ONLY_KB: u32 = 0x4000_0000;
const CLEVO_BIOS_FEATURE_CODE_3_ZONE_RGB_KB: u32 = 0x0040_0000;
const CLEVO_BIOS_FEATURE_CODE_WHITE_ONLY_KB_MAX_5: u32 = 0x4000;
const CLEVO_EC_EVENT_KB_LEDS_CYCLE_BRIGHTNESS: u32 = 0x8A;
const CLEVO_EC_WMI_INSTANCE: u8 = 0;

const LEGACY_FLEXI_EXCLUDED_BOARDS: &[&CStr] = &[
    c"N24_25BU",
    c"L14xMU",
    c"N141CU",
    c"NH5xAx",
    c"NL5xNU",
    c"P95xER",
    c"PCX0DX",
    c"PD5x_7xPNP_PNR_PNN_PNT",
    c"X170SM",
    c"NS50MU",
    c"NS50_70MU",
];
const FLEXI_START_VALUES: &[u8] = &[40, 50, 60, 70, 80, 95];
const FLEXI_END_VALUES: &[u8] = &[60, 70, 80, 90, 100];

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
    description: "Clevo Laptop Platform Driver (Keyboard Backlight, Hotkeys, Battery Thresholds, Fans, Profiles)",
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
    fn args(&self) -> Result<EcMethodArgs>;
    fn expects_buffer() -> bool {
        false
    }
    /// Each command must know how to deserialize itself from the raw EC output.
    fn deserialize_output(output: &[u8]) -> Result<Self::Output>;
}

#[pin_data]
struct ClevoEc<'bound> {
    backend: EcInterface<'bound>,
    brightness: Atomic<i8>,
    flexi_protocol: Option<FlexiProtocol>,
    #[pin]
    flexi_lock: Mutex<()>,
}

impl ClevoEc<'_> {
    fn restore(&self) {
        let dev = self.backend.as_dev();
        if let Err(e) = self.backend.query(SetEventsEnabled) {
            dev_warn!(dev, "Error {e:?} enabling EC events on resume.\n");
        }
        let raw = self.brightness.load(Relaxed);
        let brightness = u8::try_from(raw)
            .ok()
            .and_then(|v| Brightness::<5>::new(v).ok())
            .unwrap_or(Brightness::OFF);
        if let Err(e) = self.backend.query(SetWhiteBrightness(brightness)) {
            dev_warn!(dev, "Error {e:?} restoring keyboard brightness on resume.\n");
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum FlexiProtocol {
    Cc4,
    Legacy,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct FlexiState {
    status: u8,
    start: u8,
    end: u8,
}

fn find_closest(value: u8, choices: &[u8]) -> u8 {
    choices
        .iter()
        .copied()
        .min_by_key(|&c| (c.abs_diff(value), core::cmp::Reverse(c)))
        .unwrap_or(value)
}

fn detect_flexi_protocol(backend: &EcInterface<'_>) -> Option<FlexiProtocol> {
    if matches!(backend, EcInterface::Acpi { .. }) && backend.query(Cc4FlexiRead).is_ok() {
        return Some(FlexiProtocol::Cc4);
    }
    if let Some(board) = dmi::get_system_info(dmi::Field::BoardName) {
        let board_bytes = board.to_bytes();
        if LEGACY_FLEXI_EXCLUDED_BOARDS.iter().any(|pat| {
            board_bytes
                .windows(pat.to_bytes().len())
                .any(|w| w == pat.to_bytes())
        }) {
            return None;
        }
    }
    let val = backend.query(LegacyFlexiRead).ok()?;
    let res = backend
        .query(LegacyFlexiWriteThresholds {
            start: (val >> 8) as u8,
            end: (val >> 16) as u8,
        })
        .ok()?;
    (res == u32::from(CLEVO_EC_CMD_LEGACY_FLEXI_WRITE)).then_some(FlexiProtocol::Legacy)
}

#[pin_data]
struct ClevoEc<'bound> {
    backend: EcInterface<'bound>,
    brightness: Atomic<Brightness>,
    #[pin]
    brightness_lock: Mutex<()>,
    fans_manual: Atomic<u32>,
    #[pin]
    fan_lock: Mutex<()>,
    profile: Atomic<u32>,
    flexi_protocol: Option<FlexiProtocol>,
    #[pin]
    flexi_lock: Mutex<()>,
}

impl ClevoEc<'_> {
    fn reset_fans_auto(&self) {
        let _guard = self.fan_lock.lock();
        if self.fans_manual.load(Relaxed) != 0 {
            if let Err(e) = self.backend.query(SetFansAuto(CLEVO_FAN_AUTO_ALL)) {
                dev_warn!(
                    self.backend.as_dev(),
                    "Error {e:?} restoring automatic fan control.\n"
                );
            }
            self.fans_manual.store(0, Relaxed);
        }
    }
    fn restore(&self) {
        let dev = self.backend.as_dev();
        if let Err(e) = self.backend.query(SetEventsEnabled) {
            dev_warn!(dev, "Error {e:?} enabling EC events on resume.\n");
        }
        {
            let _fan_guard = self.fan_lock.lock();
            self.fans_manual.store(0, Relaxed);
        }
        let _guard = self.brightness_lock.lock();
        let brightness = self.brightness.load(Relaxed);
        if let Err(e) = self.backend.query(SetWhiteBrightness(brightness)) {
            dev_warn!(
                dev,
                "Error {e:?} restoring keyboard brightness on resume.\n"
            );
        }
        let profile = self.profile.load(Relaxed);
        if profile != CLEVO_PERF_PROFILE_UNSET {
            if let Err(e) = self.backend.query(SetPerformanceProfile(profile)) {
                dev_warn!(dev, "Error {e:?} restoring performance profile on resume.\n");
            }
        }
    }

    fn read_flexi_unlocked(&self) -> Result<FlexiState> {
        match self.flexi_protocol {
            Some(FlexiProtocol::Cc4) => self.backend.query(Cc4FlexiRead),
            Some(FlexiProtocol::Legacy) => {
                let val = self.backend.query(LegacyFlexiRead)?;
                Ok(FlexiState {
                    status: (val & 0x01) as u8,
                    start: ((val >> 8) & 0xff) as u8,
                    end: ((val >> 16) & 0xff) as u8,
                })
            }
            None => Err(ENODEV),
        }
    }

    fn read_flexi(&self) -> Result<FlexiState> {
        let _guard = self.flexi_lock.lock();
        self.read_flexi_unlocked()
    }

    fn update_flexi(
        &self,
        new_start: Option<u8>,
        new_end: Option<u8>,
        new_status: Option<u8>,
    ) -> Result {
        let protocol = self.flexi_protocol.ok_or(ENODEV)?;
        let snapped_start = match new_start {
            Some(v) if (0..=100).contains(&v) => Some(find_closest(v, FLEXI_START_VALUES)),
            Some(_) => return Err(EINVAL),
            None => None,
        };
        let snapped_end = match new_end {
            Some(v) if (0..=100).contains(&v) => Some(find_closest(v, FLEXI_END_VALUES)),
            Some(_) => return Err(EINVAL),
            None => None,
        };

        let _guard = self.flexi_lock.lock();
        let state = self.read_flexi_unlocked()?;
        let start = snapped_start.unwrap_or_else(|| {
            if protocol == FlexiProtocol::Legacy && state.start == 0 {
                FLEXI_START_VALUES[0]
            } else {
                state.start
            }
        });
        let end = snapped_end.unwrap_or_else(|| {
            if protocol == FlexiProtocol::Legacy && state.end == 0 {
                100
            } else {
                state.end
            }
        });
        let status = new_status.unwrap_or(state.status);

        match protocol {
            FlexiProtocol::Cc4 => {
                self.backend.query(Cc4FlexiWrite { status, start, end })?;
            }
            FlexiProtocol::Legacy => {
                self.backend
                    .query(LegacyFlexiWriteThresholds { start, end })?;
                self.backend.query(LegacyFlexiWriteStatus { status })?;
            }
        }
        Ok(())
    }
}

struct WmiEventHandler<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    led: Arc<LedRegistration<'bound>>,
    input: Arc<input::SparseInputDevice<'bound>>,
}

impl BlockingNotifierHandler for WmiEventHandler<'_> {
    fn notify(&self, _action: usize, _data: &()) -> NotifyResult {
        match self.ec.backend.query(GetEvent) {
            Ok(event) => handle_ec_event(&self.ec, &self.led, &self.input, event),
            Err(e) => dev_dbg!(self.ec.backend.as_dev(), "Error {e:?} reading EC event.\n"),
        }
        NotifyResult::Ok
    }
}

static WMI_EVENT_NOTIFIER: notifier::BlockingNotifierHead<()> =
    // SAFETY: Initialized once during module initialization before any driver is registered and
    // never uninitialized while the module remains loaded.
    unsafe { notifier::BlockingNotifierHead::new_uninit() };

fn handle_ec_event(
    ec: &ClevoEc<'_>,
    led: &LedRegistration<'_>,
    input: &input::SparseInputDevice<'_>,
    event: u32,
) {
    if event == CLEVO_EC_EVENT_KB_LEDS_CYCLE_BRIGHTNESS {
        let _guard = ec.brightness_lock.lock();
        match ec
            .backend
            .query(GetWhiteBrightness)
            .and_then(|b| (b <= Brightness::new(5)).then_some(b).ok_or(ERANGE))
        {
            Ok(brightness) => {
                ec.brightness.store(brightness, Relaxed);
                led.notify_hw_changed(brightness.raw().into());
            }
            Err(e) => {
                dev_dbg!(
                    ec.backend.as_dev(),
                    "Error {e:?} reading keyboard brightness on EC event.\n"
                );
            }
        }
        return;
    }
    if !input.report_event::<true>(event, 1) {
        dev_dbg!(
            ec.backend.as_dev(),
            "Unknown Clevo EC event: 0x{event:02x}\n"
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
        // SAFETY: This is called inside module initialisation.
        let maybe_board_name = unsafe { dmi::get_system_info(dmi::SystemInfoField::BoardName) };
        if maybe_board_name.is_none_or(|board| !SUPPORTED_BOARDS.contains(&board)) {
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
        let wmi_driver =
            KBox::pin_init(wmi::Registration::new(c"clevo-laptop", module), GFP_KERNEL)?;
        Ok(Self::Wmi {
            _wmi_event_driver: wmi_event_driver,
            _wmi_driver: wmi_driver,
        })
    }
}

struct FlexiChargerExt<'bound> {
    ec: Arc<ClevoEc<'bound>>,
}

impl power_supply::ExtensionOps for FlexiChargerExt<'_> {
    const NAME: &'static CStr = c"clevo-laptop";
    const PROPERTIES: &'static [power_supply::Property] = &[
        power_supply::Property::ChargeType,
        power_supply::Property::ChargeTypes,
        power_supply::Property::ChargeControlStartThreshold,
        power_supply::Property::ChargeControlEndThreshold,
    ];
    const CHARGE_TYPES: u32 =
        power_supply::ChargeType::Standard.bit() | power_supply::ChargeType::Custom.bit();

    fn get_property(
        &self,
        _psy: &power_supply::PowerSupply,
        prop: power_supply::Property,
    ) -> Result<i32> {
        let state = self.ec.read_flexi()?;
        match prop {
            power_supply::Property::ChargeType | power_supply::Property::ChargeTypes => {
                Ok(if (state.status & 0x01) == 1 {
                    power_supply::ChargeType::Custom as i32
                } else {
                    power_supply::ChargeType::Standard as i32
                })
            }
            power_supply::Property::ChargeControlStartThreshold => Ok(i32::from(state.start)),
            power_supply::Property::ChargeControlEndThreshold => Ok(i32::from(state.end)),
            _ => Err(EINVAL),
        }
    }

    fn set_property(
        &self,
        _psy: &power_supply::PowerSupply,
        prop: power_supply::Property,
        val: i32,
    ) -> Result {
        match prop {
            power_supply::Property::ChargeType | power_supply::Property::ChargeTypes => {
                let status = match power_supply::ChargeType::try_from_raw(val) {
                    Some(power_supply::ChargeType::Standard) => 0,
                    Some(power_supply::ChargeType::Custom) => 1,
                    _ => return Err(EINVAL),
                };
                self.ec.update_flexi(None, None, Some(status))
            }
            power_supply::Property::ChargeControlStartThreshold => {
                let val = u8::try_from(val).map_err(|_| EINVAL)?;
                self.ec.update_flexi(Some(val), None, None)
            }
            power_supply::Property::ChargeControlEndThreshold => {
                let val = u8::try_from(val).map_err(|_| EINVAL)?;
                self.ec.update_flexi(None, Some(val), None)
            }
            _ => Err(EINVAL),
        }
    }

    fn property_is_writeable(
        &self,
        _psy: &power_supply::PowerSupply,
        prop: power_supply::Property,
    ) -> bool {
        matches!(
            prop,
            power_supply::Property::ChargeType
                | power_supply::Property::ChargeTypes
                | power_supply::Property::ChargeControlStartThreshold
                | power_supply::Property::ChargeControlEndThreshold
        )
    }
}

struct FlexiBatteryHook<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    regs: Arc<Mutex<KVec<power_supply::ExtensionRegistration<FlexiChargerExt<'bound>>>>>,
}

impl acpi::BatteryHookOps for FlexiBatteryHook<'_> {
    const NAME: &'static CStr = c"clevo-laptop";

    fn add_battery(&self, psy: &power_supply::PowerSupply) -> Result {
        // SAFETY: The battery hook add callback only receives live registered power supplies,
        // the matching removal callback drops the stored extension registration before the battery
        // subsystem unregisters the power supply, and hook unregistration drains all registered
        // batteries before drop.
        let reg = unsafe {
            power_supply::ExtensionRegistration::register(
                psy,
                self.ec.backend.as_dev(),
                FlexiChargerExt {
                    ec: self.ec.clone(),
                },
            )
        }?;
        let failed = {
            let mut regs = self.regs.lock();
            if regs.reserve(1, GFP_KERNEL).is_ok() {
                regs.push_within_capacity(reg).ok();
                None
            } else {
                Some(reg)
            }
        };
        if let Some(reg) = failed {
            drop(reg);
            return Err(ENOMEM);
        }
        Ok(())
    }

    fn remove_battery(&self, psy: &power_supply::PowerSupply) -> Result {
        let removed = {
            let mut regs = self.regs.lock();
            regs.iter()
                .position(|r| core::ptr::eq(r.power_supply(), psy))
                .map(|idx| regs.remove(idx))
        };
        drop(removed);
        Ok(())
    }
}

static CLEVO_HWMON_TEMP_CFG: hwmon::ChannelConfig<3> =
    hwmon::ChannelConfig::new([hwmon::TempAttr::Input.bit(); 3]);
static CLEVO_HWMON_PWM_CFG: hwmon::ChannelConfig<3> =
    hwmon::ChannelConfig::new([hwmon::PwmAttr::Input.bit() | hwmon::PwmAttr::Enable.bit(); 3]);
static CLEVO_HWMON_TEMP_INFO: hwmon::ChannelInfo =
    hwmon::ChannelInfo::new(hwmon::SensorType::Temp, &CLEVO_HWMON_TEMP_CFG);
static CLEVO_HWMON_PWM_INFO: hwmon::ChannelInfo =
    hwmon::ChannelInfo::new(hwmon::SensorType::Pwm, &CLEVO_HWMON_PWM_CFG);
static CLEVO_HWMON_CHANNELS: hwmon::ChannelList<2> =
    hwmon::ChannelList::new([&CLEVO_HWMON_TEMP_INFO, &CLEVO_HWMON_PWM_INFO]);

fn clamp_fan_duty(duty: u8) -> u8 {
    if duty < CLEVO_FAN_OFF_THRESHOLD {
        0
    } else if duty < CLEVO_FAN_MIN_ON_DUTY {
        CLEVO_FAN_MIN_ON_DUTY
    } else {
        duty
    }
}

struct ClevoHwmon<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    present_mask: u8,
}

impl Drop for ClevoHwmon<'_> {
    fn drop(&mut self) {
        self.ec.reset_fans_auto();
    }
}

impl ClevoHwmon<'_> {
    fn read_all_duties(&self) -> Result<[u8; CLEVO_MAX_FANS]> {
        let mut duties = [0u8; CLEVO_MAX_FANS];
        for (i, slot) in duties.iter_mut().enumerate() {
            if (self.present_mask & (1u8 << i)) != 0 {
                let idx = u8::try_from(i).map_err(|_| EINVAL)?;
                *slot = self.ec.backend.query(GetFanInfo(idx))?.duty;
            }
        }
        Ok(duties)
    }
}

#[vtable]
impl hwmon::ChipOps for ClevoHwmon<'_> {
    const NAME: &'static CStr = c"clevo_laptop";
    const CHANNELS: hwmon::ChannelInfoList = CLEVO_HWMON_CHANNELS.as_list();

    fn is_visible(&self, sensor: hwmon::SensorType, attr: u32, channel: usize) -> hwmon::Mode {
        if channel >= CLEVO_MAX_FANS || (self.present_mask & (1u8 << channel)) == 0 {
            return hwmon::Mode::NONE;
        }
        match sensor {
            hwmon::SensorType::Temp
                if hwmon::TempAttr::try_from_raw(attr) == Some(hwmon::TempAttr::Input) =>
            {
                hwmon::Mode::RO
            }
            hwmon::SensorType::Pwm => match hwmon::PwmAttr::try_from_raw(attr) {
                Some(hwmon::PwmAttr::Input | hwmon::PwmAttr::Enable) => hwmon::Mode::RW,
                _ => hwmon::Mode::NONE,
            },
            _ => hwmon::Mode::NONE,
        }
    }

    fn read(&self, sensor: hwmon::SensorType, attr: u32, channel: usize) -> Result<c_long> {
        if channel >= CLEVO_MAX_FANS {
            return Err(EINVAL);
        }
        match sensor {
            hwmon::SensorType::Temp
                if hwmon::TempAttr::try_from_raw(attr) == Some(hwmon::TempAttr::Input) =>
            {
                let ch = u8::try_from(channel).map_err(|_| EINVAL)?;
                let info = self.ec.backend.query(GetFanInfo(ch))?;
                if info.temp_c <= 1 {
                    return Err(ENODATA);
                }
                Ok(c_long::from(info.temp_c) * 1000)
            }
            hwmon::SensorType::Pwm => match hwmon::PwmAttr::try_from_raw(attr) {
                Some(hwmon::PwmAttr::Input) => {
                    let ch = u8::try_from(channel).map_err(|_| EINVAL)?;
                    let info = self.ec.backend.query(GetFanInfo(ch))?;
                    Ok(c_long::from(info.duty))
                }
                Some(hwmon::PwmAttr::Enable) => {
                    Ok(if self.ec.fans_manual.load(Relaxed) != 0 {
                        1
                    } else {
                        2
                    })
                }
                _ => Err(EINVAL),
            },
            _ => Err(EINVAL),
        }
    }

    fn write(&self, sensor: hwmon::SensorType, attr: u32, channel: usize, val: c_long) -> Result {
        if channel >= CLEVO_MAX_FANS || sensor != hwmon::SensorType::Pwm {
            return Err(EINVAL);
        }
        match hwmon::PwmAttr::try_from_raw(attr) {
            Some(hwmon::PwmAttr::Input) => {
                let duty = u8::try_from(val).map_err(|_| EINVAL)?;
                let _guard = self.ec.fan_lock.lock();
                let mut duties = self.read_all_duties()?;
                for slot in &mut duties {
                    *slot = clamp_fan_duty(*slot);
                }
                duties[channel] = clamp_fan_duty(duty);
                self.ec.backend.query(SetFanDuty(duties))?;
                self.ec.fans_manual.store(1, Relaxed);
                fsleep(CLEVO_FAN_SETTLE_DELAY);
                Ok(())
            }
            Some(hwmon::PwmAttr::Enable) => match val {
                1 => {
                    let _guard = self.ec.fan_lock.lock();
                    let mut duties = self.read_all_duties()?;
                    for slot in &mut duties {
                        *slot = clamp_fan_duty(*slot);
                    }
                    self.ec.backend.query(SetFanDuty(duties))?;
                    self.ec.fans_manual.store(1, Relaxed);
                    fsleep(CLEVO_FAN_SETTLE_DELAY);
                    Ok(())
                }
                2 => {
                    let _guard = self.ec.fan_lock.lock();
                    self.ec.backend.query(SetFansAuto(CLEVO_FAN_AUTO_ALL))?;
                    self.ec.fans_manual.store(0, Relaxed);
                    Ok(())
                }
                _ => Err(EINVAL),
            },
            _ => Err(EINVAL),
        }
    }
}

struct ClevoPlatformProfile<'bound> {
    ec: Arc<ClevoEc<'bound>>,
}

impl platform_profile::ProfileOps for ClevoPlatformProfile<'_> {
    const NAME: &'static CStr = c"clevo-laptop";
    const CHOICES: platform_profile::ProfileChoices = platform_profile::ProfileChoices::EMPTY
        .with(platform_profile::Profile::Quiet)
        .with(platform_profile::Profile::LowPower)
        .with(platform_profile::Profile::Balanced)
        .with(platform_profile::Profile::Performance);

    fn profile_get(&self) -> Result<platform_profile::Profile> {
        Ok(match self.ec.profile.load(Relaxed) {
            CLEVO_PERF_PROFILE_QUIET => platform_profile::Profile::Quiet,
            CLEVO_PERF_PROFILE_LOW_POWER => platform_profile::Profile::LowPower,
            CLEVO_PERF_PROFILE_BALANCED => platform_profile::Profile::Balanced,
            _ => platform_profile::Profile::Performance,
        })
    }

    fn profile_set(&self, profile: platform_profile::Profile) -> Result {
        let code = match profile {
            platform_profile::Profile::Quiet => CLEVO_PERF_PROFILE_QUIET,
            platform_profile::Profile::LowPower => CLEVO_PERF_PROFILE_LOW_POWER,
            platform_profile::Profile::Balanced => CLEVO_PERF_PROFILE_BALANCED,
            platform_profile::Profile::Performance => CLEVO_PERF_PROFILE_PERFORMANCE,
            _ => return Err(EOPNOTSUPP),
        };
        self.ec.backend.query(SetPerformanceProfile(code))?;
        self.ec.profile.store(code, Relaxed);
        Ok(())
    }
}

struct ClevoDevice<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    led: Arc<LedRegistration<'bound>>,
    input: Arc<input::SparseInputDevice<'bound>>,
    _battery_hook: Option<acpi::BatteryHook<'bound, FlexiBatteryHook<'bound>>>,
    _hwmon: Option<hwmon::Device<'bound, ClevoHwmon<'bound>>>,
    _platform_profile: Option<platform_profile::Device<'bound, ClevoPlatformProfile<'bound>>>,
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

    let initial_brightness = backend.query(GetWhiteBrightness::<5>).unwrap_or_else(|e| {
        dev_warn!(
            dev,
            "Error {e:?} reading keyboard brightness on initialization.\n"
        );
        Brightness::OFF
    });

    let flexi_protocol = detect_flexi_protocol(&backend);

    let ec = Arc::pin_init(
        try_pin_init!(ClevoEc {
            backend,
            brightness: Atomic::new(initial_brightness.raw() as i8),
            brightness_lock <- new_mutex!(()),
            fans_manual: Atomic::new(0),
            fan_lock <- new_mutex!(()),
            profile: Atomic::new(CLEVO_PERF_PROFILE_UNSET),
            flexi_protocol,
            flexi_lock <- new_mutex!(()),
        }),
        GFP_KERNEL,
    )?;
    let led_ec = ec.clone();

    let led_dev = KBox::pin_init(
        led::DeviceBuilder::new()
            .name(c"white:kbd_backlight")
            .color(led::Color::White)
            .initial_brightness(initial_brightness.raw().into())
            .hw_changed(true)
            .build(
                dev,
                try_pin_init!(FixedColorLedOperations { ec: led_ec }),
            ),
        GFP_KERNEL,
    )?;
    let led = Arc::new(LedRegistration::White5Step { dev: led_dev }, GFP_KERNEL)?;

    let input = Arc::pin_init(
        input::Builder::new()?
            .name(c"Clevo Keyboard")
            .phys(c"clevo-laptop/input0")
            .setup_sparse_keymap(&CLEVO_KEYMAP)?
            .register(dev),
        GFP_KERNEL,
    )?;

    let battery_hook = if ec.flexi_protocol.is_some() {
        let regs = Arc::pin_init(new_mutex!(KVec::new()), GFP_KERNEL)?;
        Some(acpi::BatteryHook::register(
            dev,
            FlexiBatteryHook {
                ec: ec.clone(),
                regs,
            },
        )?)
    } else {
        None
    };

    let mut present_mask = 0u8;
    for i in 0..CLEVO_MAX_FANS {
        if let Ok(idx) = u8::try_from(i) {
            if ec
                .backend
                .query(GetFanInfo(idx))
                .is_ok_and(|info| info.temp_c > 1)
            {
                present_mask |= 1u8 << idx;
            }
        }
    }
    let hwmon = if present_mask != 0 {
        Some(hwmon::Device::register(
            dev,
            Ok::<_, Error>(ClevoHwmon {
                ec: ec.clone(),
                present_mask,
            }),
        )?)
    } else {
        None
    };

    let platform_profile = match ec
        .backend
        .query(SetPerformanceProfile(CLEVO_PERF_PROFILE_PERFORMANCE))
    {
        Ok(()) => {
            ec.profile.store(CLEVO_PERF_PROFILE_PERFORMANCE, Relaxed);
            match platform_profile::Device::register(
                dev,
                Ok::<_, Error>(ClevoPlatformProfile { ec: ec.clone() }),
            ) {
                Ok(pp) => Some(pp),
                Err(e) => {
                    dev_warn!(dev, "Error {e:?} registering platform profile.\n");
                    None
                }
            }
        }
        Err(e) => {
            dev_warn!(dev, "Error {e:?} initializing platform profile.\n");
            None
        }
    };

    Ok(ClevoDevice {
        ec,
        led,
        input,
        _battery_hook: battery_hook,
        _hwmon: hwmon,
        _platform_profile: platform_profile,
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
    const DEV_PM_OPS: Option<pm::AdapterOpsRef<'static, wmi::Adapter<Self>>> = Some(
        pm::SleepAdapter::<wmi::Adapter<Self>, wmi::Device<device::BoundInternal>, Self>::OPS
            .pm_ops(),
    );

    fn probe<'bound>(
        dev: &'bound wmi::Device<device::Core<'_>>,
    ) -> impl PinInit<Self::Data<'bound>, Error> + 'bound {
        pin_init::pin_init_scope(move || {
            let backend = EcInterface::Wmi(dev);
            let device = probe_device(dev.as_ref(), backend)?;

            enable_ec_events(dev.as_ref(), &device.ec);

            let ec = device.ec.clone();
            let led = device.led.clone();
            let input = device.input.clone();
            Ok(try_pin_init!(WmiDeviceData {
                // SAFETY: `WmiDeviceData<'bound>` is owned by `wmi::Driver` and dropped before
                // unbind, so the registration is never forgotten before `'bound` ends.
                _notifier <- unsafe {
                    WMI_EVENT_NOTIFIER.register(0, WmiEventHandler { ec, led, input })
                },
                device,
            }))
        })
    }
}

#[vtable]
impl pm::SleepOps<wmi::Adapter<Self>, wmi::Device<device::BoundInternal>> for WmiDriver {
    fn suspend<'bound>(
        _dev: &'bound wmi::Device<device::Bound>,
        data: Pin<&<Self as wmi::Driver>::Data<'bound>>,
    ) -> Result {
        data.device.ec.reset_fans_auto();
        Ok(())
    }
    fn resume<'bound>(
        _dev: &'bound wmi::Device<device::Bound>,
        data: Pin<&<Self as wmi::Driver>::Data<'bound>>,
    ) -> Result {
        {
            let _fan_guard = data.device.ec.fan_lock.lock();
            data.device.ec.fans_manual.store(0, Relaxed);
        }
        let _guard = data.device.ec.brightness_lock.lock();
        data.device.ec.restore();
        Ok(())
    }
}

struct AcpiNotifyHandler<'bound> {
    ec: Arc<ClevoEc<'bound>>,
    led: Arc<LedRegistration<'bound>>,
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
        handle_ec_event(&self.ec, &self.led, &self.input, code);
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
    const DEV_PM_OPS: Option<pm::AdapterOpsRef<'static, platform::Adapter<Self>>> = Some(
        pm::SleepAdapter::<platform::Adapter<Self>, platform::Device<device::BoundInternal>, Self>::OPS
            .pm_ops(),
    );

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
                led: device.led.clone(),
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
impl pm::SleepOps<platform::Adapter<Self>, platform::Device<device::BoundInternal>> for AcpiDriver {
    fn suspend<'bound>(
        _dev: &'bound platform::Device<device::Bound>,
        data: Pin<&<Self as platform::Driver>::Data<'bound>>,
    ) -> Result {
        data.device.ec.reset_fans_auto();
        Ok(())
    }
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
        dev: Pin<KBox<led::Device<'bound, FixedColorLedOperations<'bound, 5>>>>,
    },
}

impl LedRegistration<'_> {
    fn notify_hw_changed(&self, brightness: u32) {
        match self {
            Self::White5Step { dev } => dev.notify_brightness_hw_changed(brightness),
        }
    }
}

/// Represents how to perform LED operations for a Clevo single-color LED keyboard, generic over
/// `MAX_BRIGHTNESS`.
#[pin_data]
struct FixedColorLedOperations<'a, const MAX_BRIGHTNESS: u8> {
    ec: Arc<ClevoEc<'a>>,
}
#[vtable]
impl<'bound, const MAX_BRIGHTNESS: u8> LedOps for FixedColorLedOperations<'bound, MAX_BRIGHTNESS> {
    const BLOCKING: bool = true;
    const MAX_BRIGHTNESS: u32 = MAX_BRIGHTNESS as u32;
    type Mode = Normal;

    fn brightness_set<'bound>(self: &led::Device<'bound, Self>, brightness: u32) -> Result<()> {
        let clamped = Brightness::<MAX_BRIGHTNESS>::from_u32_clamped(brightness);
        let _guard = self.ec.brightness_lock.lock();
        self.ec.backend.query(SetWhiteBrightness(clamped))?;
        if MAX_BRIGHTNESS == 5 {
            if let Ok(b) = i8::try_from(clamped.raw()) {
                self.ec.brightness.store(b, Relaxed);
            }
        }
        Ok(())
    }

    fn brightness_get<'b>(self: &<Self::Mode as led::Mode>::Device<'b, Self>) -> Result<u32> {
        let raw = self.ec.brightness.load(Relaxed);
        Ok(u32::try_from(raw).unwrap_or(0))
    }
}

/// Interface to Clevo Embedded Controller.
#[derive(Copy, Clone)]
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
        let arg = query.args()?;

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
            let bytes = match arg {
                EcMethodArgs::Scalar(val) => val.as_bytes(),
                EcMethodArgs::PkgBuf(_) => return Err(EOPNOTSUPP),
            };
            let buf = wdev.invoke_method(
                CLEVO_EC_WMI_INSTANCE,
                cmd.into(),
                bytes,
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
                let bytes = match arg {
                    EcMethodArgs::Scalar(val) => val.as_bytes(),
                    EcMethodArgs::PkgBuf(_) => return Err(EOPNOTSUPP),
                };
                let buf = wdev.invoke_method(
                    CLEVO_EC_WMI_INSTANCE,
                    cmd.into(),
                    bytes,
                    core::mem::size_of::<Q::Output>(),
                )?;
                Q::deserialize_output(&buf)
            }
            Self::Acpi { adev, dsm_guid, .. } => {
                let arg_obj = match arg {
                    EcMethodArgs::Scalar(val) => acpi::Object::integer((*val).into()),
                    EcMethodArgs::PkgBuf(buf) => acpi::Object::buffer(&**buf)?,
                };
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
                dev_dbg!(
                    self.as_dev(),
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

/// Keyboard backlight brightness level.
#[derive(Default, Debug, PartialEq, Eq, PartialOrd, Ord, Copy, Clone)]
struct Brightness<const MAX: u8>(u8);

impl<const MAX: u8> Brightness<MAX> {
    const OFF: Self = Self(0);
    const fn new(val: u8) -> Result<Self> {
        if val > MAX {
            return Err(ERANGE);
        }
        Ok(Brightness(val))
    }
    const fn from_u32_clamped(val: u32) -> Self {
        // CAST: This is a lossless cast.
        if val > MAX as u32 {
            return Brightness(MAX);
        }
        // CAST: We checked that val <= MAX, which is a u8, so this is also a lossless cast.
        Brightness(val as u8)
    }
    const fn raw(self) -> u8 {
        self.0
    }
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
enum EcMethodArgs {
    Scalar(u32),
    PkgBuf(KBox<[u8; 0xff]>),
}
impl core::fmt::Debug for EcMethodArgs {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Scalar(val) => f.debug_tuple("Scalar").field(val).finish(),
            Self::PkgBuf(buf) => f
                .debug_tuple("PkgBuf")
                .field(&format_args!(
                    "[{:02x?}, {:02x?}, {:02x?}, {:02x?}, ..]",
                    buf[0], buf[1], buf[2], buf[3]
                ))
                .finish(),
        }
    }
}
impl EcMethodArgs {
    /// Convert to the type expected by the EC.
    fn as_bytes(&self) -> &[u8] {
        match self {
            // Clevo EC expects little-endian integers; x86 is always little-endian.
            Self::Scalar(val) => val.as_bytes(),
            Self::PkgBuf(buf) => &**buf,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetWhiteBrightness<const MAX: u8>(Brightness<MAX>);
struct GetEvent;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetWhiteBrightness<const MAX: u8>;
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
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (val, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(val)
    }
}
impl<const MAX: u8> EcQuery for SetWhiteBrightness<MAX> {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_SET_KB_WHITE_LEDS
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(self.0.raw().into()))
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}
impl<const MAX: u8> EcQuery for GetWhiteBrightness<MAX> {
    type Output = Brightness<MAX>;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_KB_WHITE_LEDS
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (raw, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        let brightness_u8 = u8::try_from(raw).map_err(|_| EPROTO)?;
        Brightness::new(brightness_u8)
    }
}
impl EcQuery for SetEventsEnabled {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_SET_EVENTS_ENABLED
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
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
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (feat, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        if feat == CLEVO_BIOS_FEATURE_CODE_INVALID {
            return Err(ENODEV);
        }
        Ok(BiosFeatures1(feat))
    }
}
impl EcQuery for GetBiosFeatures2 {
    type Output = BiosFeatures2;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_BIOS_FEATURES_2
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (feat, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        if feat == CLEVO_BIOS_FEATURE_CODE_INVALID {
            return Err(ENODEV);
        }
        Ok(BiosFeatures2(feat))
    }
}
impl EcQuery for GetSpecs {
    type Output = Specs;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_GET_SPECS
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn expects_buffer() -> bool {
        true
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (specs, _) = Specs::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(specs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BiosFeatures1(u32);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BiosFeatures2(u32);
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromBytes)]
struct Specs([u8; 16]);

impl BiosFeatures1 {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cc4FlexiRead;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cc4FlexiWrite {
    status: u8,
    start: u8,
    end: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LegacyFlexiRead;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LegacyFlexiWriteThresholds {
    start: u8,
    end: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LegacyFlexiWriteStatus {
    status: u8,
}

impl EcQuery for Cc4FlexiRead {
    type Output = FlexiState;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_CC4
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(CLEVO_EC_CC4_SUBCMD_FLEXI_READ))
    }
    fn expects_buffer() -> bool {
        true
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        if output.len() < 3 {
            return Err(ENODATA);
        }
        if output[1] == 0 && output[2] == 0 {
            return Err(ENODEV);
        }
        Ok(FlexiState {
            status: output[0],
            start: output[1],
            end: output[2],
        })
    }
}

impl EcQuery for Cc4FlexiWrite {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_CC4
    }
    fn args(&self) -> Result<EcMethodArgs> {
        let mut buf = KBox::new([0u8; 0xff], GFP_KERNEL)?;
        buf[0] = CLEVO_EC_CC4_SUBCMD_FLEXI_WRITE;
        buf[1] = self.status;
        buf[2] = self.start;
        buf[3] = self.end;
        Ok(EcMethodArgs::PkgBuf(buf))
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}

impl EcQuery for LegacyFlexiRead {
    type Output = u32;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_LEGACY_FLEXI_READ
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (val, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(val)
    }
}

impl EcQuery for LegacyFlexiWriteThresholds {
    type Output = u32;
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_LEGACY_FLEXI_WRITE
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(
            (0x06 << 24) | (u32::from(self.end) << 8) | u32::from(self.start),
        ))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (val, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        Ok(val)
    }
}

impl EcQuery for LegacyFlexiWriteStatus {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_LEGACY_FLEXI_WRITE
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(
            (0x05 << 24) | u32::from(self.status & 0x01),
        ))
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FanInfo {
    duty: u8,
    temp_c: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GetFanInfo(u8);

impl EcQuery for GetFanInfo {
    type Output = FanInfo;
    fn cmd(&self) -> u8 {
        match self.0 {
            0 => CLEVO_EC_CMD_GET_FANINFO1,
            1 => CLEVO_EC_CMD_GET_FANINFO2,
            _ => CLEVO_EC_CMD_GET_FANINFO3,
        }
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(0))
    }
    fn deserialize_output(output: &[u8]) -> Result<Self::Output> {
        let (val, _) = u32::read_from_prefix(output).map_err(|_| ENODATA)?;
        let bytes = val.to_le_bytes();
        Ok(FanInfo {
            duty: bytes[0],
            temp_c: i8::from_ne_bytes([bytes[2]]),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetFanDuty([u8; CLEVO_MAX_FANS]);

impl EcQuery for SetFanDuty {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_SET_FANSPEED_VALUE
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(
            u32::from(self.0[0]) | (u32::from(self.0[1]) << 8) | (u32::from(self.0[2]) << 16),
        ))
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetFansAuto(u32);

impl EcQuery for SetFansAuto {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_SET_FANSPEED_AUTO
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(self.0))
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetPerformanceProfile(u32);

impl EcQuery for SetPerformanceProfile {
    type Output = ();
    fn cmd(&self) -> u8 {
        CLEVO_EC_CMD_OPT
    }
    fn args(&self) -> Result<EcMethodArgs> {
        Ok(EcMethodArgs::Scalar(
            (CLEVO_EC_OPT_SUB_SET_PERF_PROFILE << 24) | (self.0 & 0xFF),
        ))
    }
    fn deserialize_output(_output: &[u8]) -> Result<Self::Output> {
        Ok(())
    }
}
