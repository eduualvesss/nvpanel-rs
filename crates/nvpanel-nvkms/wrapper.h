#include <sys/ioctl.h>
#include "nvkms-ioctl.h"
#include "nvkms-api.h"

/* Expands the platform _IOWR macro into a typed constant visible to bindgen. */
static const unsigned long NVPANEL_NVKMS_IOCTL_IOWR = NVKMS_IOCTL_IOWR;
