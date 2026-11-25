// SPDX-License-Identifier: GPL-2.0

#include <linux/acpi.h>

#ifdef CONFIG_ACPI

__rust_helper struct acpi_device *rust_helper_acpi_companion(struct device *dev)
{
	return ACPI_COMPANION(dev);
}

__rust_helper acpi_handle rust_helper_acpi_device_handle(struct acpi_device *adev)
{
	return acpi_device_handle(adev);
}

__rust_helper struct acpi_device *rust_helper_acpi_dev_get(struct acpi_device *adev)
{
	return acpi_dev_get(adev);
}

__rust_helper void rust_helper_acpi_dev_put(struct acpi_device *adev)
{
	acpi_dev_put(adev);
}

__rust_helper void rust_helper_acpi_free(void *ptr)
{
	ACPI_FREE(ptr);
}

#endif
