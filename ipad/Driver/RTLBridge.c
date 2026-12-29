// Prefer the sdr-rs extension. Keep the original RTLBridge ABI for existing installs. See Vendor/NOTICE.txt.
#include "../USB/Protocol.h"
#include <TargetConditionals.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// The extension is the sole producer. The receiver thread owns the mapping.
typedef struct {
    uint32_t connection;
    RTLSDRRingBuffer *ring;
    bool started, native;
    uint32_t port;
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
int sdr_connect(Driver **out, uint32_t rate, uint32_t hz, int32_t gain, int32_t ppm, uint32_t direct, bool agc) { return 10; }
int sdr_wait(Driver *d, uint64_t cursor) { return -1; }
bool sdr_restart(Driver *d, uint32_t rate) { return false; }
uint64_t sdr_device(void) { return 0; }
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
    if (d->port) mach_port_mod_refs(mach_task_self(), d->port, MACH_PORT_RIGHT_RECEIVE, -1);
    free(d);
}

static io_service_t find_service(Driver *d) {
    io_service_t s = IOServiceGetMatchingService(0, IOServiceNameMatching("SDRReceiver"));
    d->native = s != 0;
    return s ? s : IOServiceGetMatchingService(0, IOServiceNameMatching("RTL_SDR"));
}

// Return a local profile key only for receivers reporting a serial number.
uint64_t sdr_device(void) {
    Driver d = {0};
    io_service_t s = find_service(&d);
    if (!s) return 0;
    uint64_t key = 0;
    if (d.native && IOServiceOpen(s, mach_task_self(), 0, &d.connection) == KERN_SUCCESS) {
        ReceiverInfo id = {0};
        size_t bytes = sizeof(id);
        if (IOConnectCallStructMethod(d.connection, SDRIdentify, NULL, 0, &id, &bytes) == KERN_SUCCESS
            && bytes == sizeof(id) && id.serial[0]) {
            // Include model as some dongles use the same factory serial.
            const unsigned char *v = (const unsigned char *)&id + offsetof(RTLSDRDeviceInfo, manufacturer);
            key = 14695981039346656037ull;
            for (size_t i = 0; i < 512; ++i) key = (key ^ v[i]) * 1099511628211ull;
            for (size_t i = 0; i < sizeof(id.serial); ++i)
                key = (key ^ (uint8_t)id.serial[i]) * 1099511628211ull;
        }
        IOServiceClose(d.connection);
    }
    IOObjectRelease(s);
    return key;
}

int sdr_wait(Driver *d, uint64_t cursor) {
    if (!d->native) return 0;
    uint64_t reference[2] = {0};
    if (IOConnectCallAsyncScalarMethod(d->connection, SDRWait, d->port, reference, 2,
                                       &cursor, 1, NULL, NULL) != KERN_SUCCESS) return -1;
    // The port is private to this connection. Only a wakeup is needed.
    union { mach_msg_header_t header; uint8_t bytes[1024]; } msg;
    mach_msg_return_t result = mach_msg(&msg.header, MACH_RCV_MSG | MACH_RCV_TIMEOUT,
        0, sizeof(msg), d->port, 500, MACH_PORT_NULL);
    if (result == MACH_MSG_SUCCESS) mach_msg_destroy(&msg.header);
    return result == MACH_MSG_SUCCESS || result == MACH_RCV_INTERRUPTED ? 1 : -1;
}

bool sdr_restart(Driver *d, uint32_t rate) {
    if (d->native) return command(d, SDRRestart, rate);
    if (!d->started || !command(d, kRTLSDRMethodStopStream, 0)) return false;
    d->started = false;
    if (!command(d, kRTLSDRMethodResetBuffer, 0) ||
        !command(d, kRTLSDRMethodStartStream, 0)) return false;
    d->started = true;
    return true;
}

static int begin(Driver *d, uint32_t rate, uint32_t hz, int32_t gain, int32_t ppm, uint32_t direct, bool agc) {
    io_service_t s = find_service(d);
    if (!s) return 1;
    kern_return_t result = IOServiceOpen(s, mach_task_self(), 0, &d->connection);
    IOObjectRelease(s);
    if (result == kIOReturnExclusiveAccess) return 4;
    if (result != KERN_SUCCESS || !d->connection) return 2;
    if (d->native && mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE,
                                        &d->port) != KERN_SUCCESS) return 9;
    RTLSDRDeviceInfo state = {0};
    if (!info(d, &state)) return 3;
    if (!d->native && ppm != 0) return 11;
    if (state.streaming) return 4; // Never stop a different client's stream.
    if (!command(d, kRTLSDRMethodSetBiasTee, 0) ||
        !command(d, kRTLSDRMethodSetDirectSampling, direct) ||
        !command(d, kRTLSDRMethodSetTestmode, 0) ||
        !command(d, kRTLSDRMethodSetAgcMode, agc)) return 5;
    // Recover once from a transient rejection or stale readback on a rate switch.
    for (unsigned attempt = 0; ; ++attempt) {
        if (command(d, kRTLSDRMethodSetSampleRate, rate) &&
            info(d, &state) && state.sampleRate == rate) break;
        if (!d->native || attempt || !command(d, kRTLSDRMethodResetBuffer, 0)) return 6;
    }
    if ((d->native && !command(d, kRTLSDRMethodSetFreqCorrection, (uint64_t)ppm)) ||
        !sdr_tune(d, hz) || (!direct && !sdr_gain(d, gain))) return 5;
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

int sdr_connect(Driver **out, uint32_t rate, uint32_t hz, int32_t gain, int32_t ppm, uint32_t direct, bool agc) {
    Driver *d = calloc(1, sizeof(*d));
    if (!d) return 9;
    int error = begin(d, rate, hz, gain, ppm, direct, agc);
    if (error) sdr_disconnect(d);
    else *out = d;
    return error;
}
#endif
