// Private extensions to the unmodified RTLBridge client interface.
#pragma once
#include <stdbool.h>
#include <stdint.h>
#include "../Vendor/RTLSDRShared.h"
enum { SDRWait = kRTLSDRMethodCount, SDRIdentify, SDRRestart };
typedef struct {
    RTLSDRDeviceInfo device;
    char serial[256];
} ReceiverInfo;

enum { SDRTransferBytes = 8192 };
static inline bool sdr_complete_pairs(bool active, bool complete, uint64_t bytes) {
    return active && complete && bytes && bytes <= SDRTransferBytes && !(bytes & 1);
}
