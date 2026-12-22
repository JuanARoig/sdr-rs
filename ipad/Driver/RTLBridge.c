// DriverKit transport for the RTLBridge user client. See Vendor/NOTICE.txt.
#include "../Vendor/RTLSDRShared.h"
#include <TargetConditionals.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// The extension is the sole producer. The receiver thread owns the mapping.
typedef struct {
    uint32_t connection;
    RTLSDRRingBuffer *ring;
    bool started;
} Driver;

uint64_t sdr_written(Driver *d) {
    return __atomic_load_n(&d->ring->writeCount, __ATOMIC_ACQUIRE);
}

void sdr_consumed(Driver *d, uint64_t position) {
    __atomic_store_n(&d->ring->readCount, position, __ATOMIC_RELEASE);
}

// Rust supplies the two ranges and allocates the destination. Check them again
// at the boundary. Never use a mutable shared dataSize as a pointer bound.
bool sdr_copy(Driver *d, uint8_t *dst, size_t capacity,
              size_t offset, size_t first, size_t second) {
    if (offset >= RTLSDR_RING_DATA_SIZE || first > RTLSDR_RING_DATA_SIZE - offset ||
        second > offset || first > capacity || second > capacity - first ||
        ((offset | first | second) & 1)) return false;
    memcpy(dst, d->ring->data + offset, first);
    memcpy(dst + first, d->ring->data, second);
    __atomic_thread_fence(__ATOMIC_ACQ_REL);
    return true;
}

#if TARGET_OS_SIMULATOR
int sdr_connect(Driver **out, uint32_t rate, uint32_t hz, int32_t gain) { return 10; }
bool sdr_tune(Driver *d, uint32_t hz) { return false; }
bool sdr_gain(Driver *d, int32_t gain) { return false; }
void sdr_disconnect(Driver *d) {}
#else
#include <IOKit/IOKitLib.h>
#include <mach/mach.h>
#include <stddef.h>

static bool command(Driver *d, uint32_t selector, uint64_t argument) {
    uint64_t reply = 0;
    uint32_t count = 1;
    return IOConnectCallScalarMethod(d->connection, selector, &argument, 1,
                                     &reply, &count) == KERN_SUCCESS &&
           count == 1 && reply == 0;
}

static bool info(Driver *d, RTLSDRDeviceInfo *state) {
    size_t size = sizeof(*state);
    return IOConnectCallStructMethod(d->connection, kRTLSDRMethodGetDeviceInfo,
               NULL, 0, state, &size) == KERN_SUCCESS &&
           size >= offsetof(RTLSDRDeviceInfo, manufacturer) && state->valid;
}

bool sdr_tune(Driver *d, uint32_t hz) {
    return command(d, kRTLSDRMethodSetCenterFreq, hz);
}

bool sdr_gain(Driver *d, int32_t gain) {
    return command(d, kRTLSDRMethodSetTunerGainMode, gain >= 0) &&
           (gain < 0 || command(d, kRTLSDRMethodSetTunerGain, (uint64_t)gain));
}

void sdr_disconnect(Driver *d) {
    if (!d) return;
    if (d->started) command(d, kRTLSDRMethodStopStream, 0);
    if (d->ring) IOConnectUnmapMemory64(d->connection, kRTLSDRMemoryTypeIQRing,
                                       mach_task_self(), (mach_vm_address_t)(uintptr_t)d->ring);
    if (d->connection) IOServiceClose(d->connection);
    free(d);
}

static int begin(Driver *d, uint32_t rate, uint32_t hz, int32_t gain) {
    io_service_t s = IOServiceGetMatchingService(0, IOServiceNameMatching("RTL_SDR"));
    if (!s) return 1;
    kern_return_t result = IOServiceOpen(s, mach_task_self(), 0, &d->connection);
    IOObjectRelease(s);
    if (result != KERN_SUCCESS || !d->connection) return 2;
    RTLSDRDeviceInfo state = {0};
    if (!info(d, &state)) return 3;
    if (state.streaming) return 4; // Never stop a different client's stream.
    if (!command(d, kRTLSDRMethodSetBiasTee, 0) ||
        !command(d, kRTLSDRMethodSetDirectSampling, 0) ||
        !command(d, kRTLSDRMethodSetTestmode, 0) ||
        !command(d, kRTLSDRMethodSetAgcMode, 0) ||
        !command(d, kRTLSDRMethodSetSampleRate, rate) ||
        !sdr_tune(d, hz) || !sdr_gain(d, gain)) return 5;
    if (!info(d, &state) || state.sampleRate != rate) return 6;
    mach_vm_address_t address = 0;
    mach_vm_size_t bytes = 0;
    if (IOConnectMapMemory64(d->connection, kRTLSDRMemoryTypeIQRing, mach_task_self(),
                             &address, &bytes, kIOMapAnywhere) != KERN_SUCCESS) return 7;
    d->ring = (RTLSDRRingBuffer *)(uintptr_t)address;
    if (!d->ring || bytes < sizeof(*d->ring) ||
        d->ring->dataSize != RTLSDR_RING_DATA_SIZE) return 7;
    if (!command(d, kRTLSDRMethodResetBuffer, 0) ||
        !command(d, kRTLSDRMethodStartStream, 0)) return 8;
    d->started = true;
    if (!info(d, &state) || !state.streaming) return 8;
    return 0;
}

int sdr_connect(Driver **out, uint32_t rate, uint32_t hz, int32_t gain) {
    Driver *d = calloc(1, sizeof(*d));
    if (!d) return 9;
    int error = begin(d, rate, hz, gain);
    if (error) sdr_disconnect(d);
    else *out = d;
    return error;
}
#endif
