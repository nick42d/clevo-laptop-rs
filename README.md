# Clevo Laptop Rust Linux Driver

Out-of-tree development & upstreaming tracker for the Rust `clevo-laptop` Linux kernel driver and supporting Rust kernel abstractions.

> **Note:** This `main` branch intentionally contains **only** the project documentation, stack manifest, CI, Kconfig fragments, and QEMU virtual-hardware test harness—zero Linux kernel source code. All driver and subsystem patches live in the stacked PRs below, branched cleanly from `linux-base`.

## Features & Stacked PRs

<!-- lkml-helper:start -->
**Upstream base:** `4843f6873f7c` (tracked on `linux-base`)

### Clevo Laptop Driver Stack

Stacked Rust kernel abstractions and clevo-laptop driver series.

| Series | Source | Branch | PR |
|---|---|---|---|
| `led-v27` | LKML | `lkml/led-v27` | _pending_ |
| `00a-rust-wmi` | Own | `clevo/00a-rust-wmi` | _pending_ |
| `00b-rust-dmi` | Own | `clevo/00b-rust-dmi` | _pending_ |
| `00c-clevo-mvp` | Own | `clevo/00c-clevo-mvp` | _pending_ |
| `01-kb-brightness` | Own | `clevo/01-kb-brightness` | _WIP_ |
| `02-rust-wmi-events` | Own | `clevo/02-rust-wmi-events` | _WIP_ |
| `03-rust-input` | Own | `clevo/03-rust-input` | _WIP_ |
| `04-clevo-wmi-hotkeys` | Own | `clevo/04-clevo-wmi-hotkeys` | _WIP_ |
| `05-rust-wmi-pm` | Own | `clevo/05-rust-wmi-pm` | _WIP_ |
| `06-clevo-wmi-resume` | Own | `clevo/06-clevo-wmi-resume` | _WIP_ |
| `07-rust-acpi` | Own | `clevo/07-rust-acpi` | _WIP_ |
| `08-clevo-acpi` | Own | `clevo/08-clevo-acpi` | _WIP_ |
| `09-rust-pm` | Own | `clevo/09-rust-pm` | _WIP_ |
| `10-rust-wmi-shared-pm` | Own | `clevo/10-rust-wmi-shared-pm` | _WIP_ |
| `11-rust-platform-pm` | Own | `clevo/11-rust-platform-pm` | _WIP_ |
| `12-clevo-acpi-resume` | Own | `clevo/12-clevo-acpi-resume` | _WIP_ |
| `13-rust-power-supply` | Own | `clevo/13-rust-power-supply` | _WIP_ |
| `14-rust-acpi-battery-hook` | Own | `clevo/14-rust-acpi-battery-hook` | _WIP_ |
| `15-clevo-battery-thresholds` | Own | `clevo/15-clevo-battery-thresholds` | _WIP_ |
| `16-rust-led-hw-changed` | Own | `clevo/16-rust-led-hw-changed` | _WIP_ |
| `17-clevo-kb-hw-changed` | Own | `clevo/17-clevo-kb-hw-changed` | _WIP_ |
| `18-rust-hwmon` | Own | `clevo/18-rust-hwmon` | _WIP_ |
| `19-clevo-hwmon` | Own | `clevo/19-clevo-hwmon` | _WIP_ |
| `20-rust-platform-profile` | Own | `clevo/20-rust-platform-profile` | _WIP_ |
| `21-clevo-platform-profile` | Own | `clevo/21-clevo-platform-profile` | _WIP_ |

<!-- lkml-helper:end -->

## Quick Start (for Contributors & Testers)

- **Install `lkml-helper`**: `cargo install --path ../lkml-helper`
- **Check stack status**: `lkml-helper status`
- **Run local CI + QEMU VM test**: `lkml-helper ci`
- **Build & install dev kernel on Arch (`dracut` or `mkinitcpio`)**: `lkml-helper kernel install`
