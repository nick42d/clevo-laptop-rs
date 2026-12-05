# Clevo Laptop Rust Linux Driver

Out-of-tree development & upstreaming tracker for the Rust `clevo-laptop` Linux kernel driver and supporting Rust kernel abstractions.

> **Note:** This `main` branch intentionally contains **only** the project documentation, stack manifest, CI, Kconfig fragments, and QEMU virtual-hardware test harness—zero Linux kernel source code. All driver and subsystem patches live in the stacked PRs below, branched cleanly from `linux-base`.

## Features & Stacked PRs

<!-- lkml-helper:start -->
**Upstream base:** `4843f6873f7c` (tracked on `linux-base`)

### MVP: White Keyboard Backlight

Core LED, WMI, and DMI Rust abstractions plus the initial 5-step white keyboard backlight driver.

| Series | Source | Branch | PR |
|---|---|---|---|
| `led-v27` | LKML | `lkml/led-v27` | _pending_ |
| `00a-rust-wmi` | Own (LKML v2) | `clevo/00a-rust-wmi` | _pending_ |
| `00b-rust-dmi` | Own (LKML v1) | `clevo/00b-rust-dmi` | _pending_ |
| `00c-clevo-mvp` | Own (LKML v1) | `clevo/00c-clevo-mvp` | _pending_ |

### Preserve Initial Keyboard Backlight Brightness

Preserve firmware keyboard backlight brightness across driver probe.

| Series | Source | Branch | PR |
|---|---|---|---|
| `01-kb-brightness` | Own | `clevo/01-kb-brightness` | _WIP_ |

### WMI Hotkey Input Events

WMI event notifications, Rust input/sparse-keymap abstractions, and hotkey event emission.

| Series | Source | Branch | PR |
|---|---|---|---|
| `02-rust-wmi-events` | Own | `clevo/02-rust-wmi-events` | _WIP_ |
| `03-rust-input` | Own | `clevo/03-rust-input` | _WIP_ |
| `04-clevo-wmi-hotkeys` | Own | `clevo/04-clevo-wmi-hotkeys` | _WIP_ |

### WMI Suspend & Resume

WMI suspend/resume callbacks and restoring EC events and backlight on resume.

| Series | Source | Branch | PR |
|---|---|---|---|
| `05-rust-wmi-pm` | Own | `clevo/05-rust-wmi-pm` | _WIP_ |
| `06-clevo-wmi-resume` | Own | `clevo/06-clevo-wmi-resume` | _WIP_ |

### ACPI CLV0001 EC Backend & Events

Rust ACPI device/DSM/notify abstractions and CLV0001 EC backend.

| Series | Source | Branch | PR |
|---|---|---|---|
| `07-rust-acpi` | Own | `clevo/07-rust-acpi` | _WIP_ |
| `08-clevo-acpi` | Own | `clevo/08-clevo-acpi` | _WIP_ |

### Shared Power Management & ACPI Resume

Shared Rust PM ops across WMI and platform drivers, plus ACPI EC resume restoration.

| Series | Source | Branch | PR |
|---|---|---|---|
| `09-rust-pm` | Own | `clevo/09-rust-pm` | _WIP_ |
| `10-rust-wmi-shared-pm` | Own | `clevo/10-rust-wmi-shared-pm` | _WIP_ |
| `11-rust-platform-pm` | Own | `clevo/11-rust-platform-pm` | _WIP_ |
| `12-clevo-acpi-resume` | Own | `clevo/12-clevo-acpi-resume` | _WIP_ |

### Battery Charge Thresholds

Rust power_supply extension and ACPI battery hook abstractions for charge thresholds.

| Series | Source | Branch | PR |
|---|---|---|---|
| `13-rust-power-supply` | Own | `clevo/13-rust-power-supply` | _WIP_ |
| `14-rust-acpi-battery-hook` | Own | `clevo/14-rust-acpi-battery-hook` | _WIP_ |
| `15-clevo-battery-thresholds` | Own | `clevo/15-clevo-battery-thresholds` | _WIP_ |

### Firmware Keyboard Backlight Sync

LED hardware brightness change notifications to sync firmware backlight changes.

| Series | Source | Branch | PR |
|---|---|---|---|
| `16-rust-led-hw-changed` | Own | `clevo/16-rust-led-hw-changed` | _WIP_ |
| `17-clevo-kb-hw-changed` | Own | `clevo/17-clevo-kb-hw-changed` | _WIP_ |

### Fan & Temperature Telemetry + Manual PWM (hwmon)

Rust hwmon abstraction, fan/temp telemetry, and manual fan PWM control.

| Series | Source | Branch | PR |
|---|---|---|---|
| `18-rust-hwmon` | Own | `clevo/18-rust-hwmon` | _WIP_ |
| `19-clevo-hwmon` | Own | `clevo/19-clevo-hwmon` | _WIP_ |

### Performance Platform Profiles

Rust platform_profile abstraction and Clevo performance profile support.

| Series | Source | Branch | PR |
|---|---|---|---|
| `20-rust-platform-profile` | Own | `clevo/20-rust-platform-profile` | _WIP_ |
| `21-clevo-platform-profile` | Own | `clevo/21-clevo-platform-profile` | _WIP_ |

<!-- lkml-helper:end -->

## Quick Start (for Contributors & Testers)

- **Install `lkml-helper`**: `cargo install --path ../lkml-helper`
- **Check stack status**: `lkml-helper status`
- **Run local CI + QEMU VM test**: `lkml-helper ci`
- **Build & install dev kernel on Arch (`dracut` or `mkinitcpio`)**: `lkml-helper kernel install`
