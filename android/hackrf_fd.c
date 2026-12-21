// Compile in the same translation unit to use libhackrf's private open setup.
// The Android USB connection is already authorized. Never enumerate other devices.
#include "hackrf.c"
int sdr_hackrf_open_fd(hackrf_device **dev, int fd) {
    libusb_device_handle *usb = NULL;
    int rc = libusb_wrap_sys_device(g_libusb_context, (intptr_t)fd, &usb);
    return rc ? rc : hackrf_open_setup(usb, dev);
}
int sdr_hackrf_init(void) {
    int rc = libusb_set_option(NULL, LIBUSB_OPTION_NO_DEVICE_DISCOVERY);
    return rc ? rc : hackrf_init();
}
