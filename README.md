Repo for development of Clevo Laptop driver.

The current plan is to reach feature parity with tuxedo-drivers on the NL57AU
in the following order, however, this may be interspersed with support for
additional boards if testers are available.

1. [Submitted] Initial WMI-only keyboard backlight MVP [Includes MVP WMI and DMI abstractions]
1. Implement WMI-only keyboard events [Requires notifier and input abstractions]
1. Implement WMI-only suspend/resume hooks [Requires pm abstraction]
1. Add ACPI backend amd handle ACPI events [Requires acpi abstraction]
1. Add power management support
1. Add battery charge threshold support [Requires power_supply abstraction]
1. Add hardware brightness change notification support (for laptops where brightness control is at the hardware level)
1. Add fan and temperature monitoring and control [Requires hwmon abstraction]
1. Add platform profile support [Requires platform_profile abstraction]

