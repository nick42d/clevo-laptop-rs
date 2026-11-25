// SPDX-License-Identifier: GPL-2.0

#include <linux/input.h>

#ifdef CONFIG_INPUT

__rust_helper void rust_helper_input_report_key(struct input_dev *dev,
						unsigned int code, int value)
{
	input_report_key(dev, code, value);
}

__rust_helper void rust_helper_input_sync(struct input_dev *dev)
{
	input_sync(dev);
}

#endif
