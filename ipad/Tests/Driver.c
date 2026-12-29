// Exercise the device branch on a Mac without opening USB or linking IOKit.
// The mock returns DriverKit failures independently of the scalar return code.
#include <IOKit/IOKitLib.h>
#include <mach/mach.h>
#include <assert.h>
#include <stdbool.h>
#include <string.h>
#include "../USB/Protocol.h"

static RTLSDRRingBuffer ring;
static RTLSDRDeviceInfo mockState;
static int opens, closes, starts, stops, maps, unmaps;
static bool native, rejectWait;
static uint32_t restarts, corrections, rateCalls, rejectOnce;
static bool present, rejectStart, rejectRate, denied, shortMap, stall;
static uint32_t tuned;

static int scalar(uint32_t selector, uint64_t value, uint64_t *result) {
    *result = 0;
    switch (selector) {
        case SDRRestart: assert(value == 1024000); ++restarts; break;
        case kRTLSDRMethodSetFreqCorrection: ++corrections; break;
        case kRTLSDRMethodSetSampleRate:
            ++rateCalls;
            if (rejectOnce) { --rejectOnce; *result = UINT64_MAX; break; }
            if (!rejectRate) mockState.sampleRate = (uint32_t)value;
            break;
        case kRTLSDRMethodSetCenterFreq: tuned = (uint32_t)value; break;
        case kRTLSDRMethodStartStream:
            if (rejectStart) { *result = UINT64_MAX; break; }
            ++starts;
            mockState.streaming = !stall;
            break;
        case kRTLSDRMethodStopStream: ++stops; mockState.streaming = 0; break;
        case kRTLSDRMethodSetBiasTee: assert(value == 0); break;
        default: break;
    }
    return KERN_SUCCESS;
}

static uint32_t service(const char *name) {
    if (!strcmp(name, "SDRReceiver")) return native;
    assert(!native);
    assert(strcmp(name, "RTL_SDR") == 0);
    return present;
}

static int get_info(uint32_t cmd, void *out) {
    if (cmd == SDRIdentify) {
        ReceiverInfo *v = out;
        v->device = mockState;
        strcpy(v->serial, "unit-test");
    } else memcpy(out, &mockState, sizeof(mockState));
    return KERN_SUCCESS;
}
static kern_return_t notify(uint32_t selector, mach_port_t port, uint64_t cursor) {
    assert(selector == SDRWait && cursor == 2);
    if (rejectWait) return KERN_FAILURE;
    mach_msg_header_t h = {0};
    h.msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_MAKE_SEND, 0);
    h.msgh_size = sizeof(h);
    h.msgh_remote_port = port;
    return mach_msg(&h, MACH_SEND_MSG, sizeof(h), 0, 0, 0, 0);
}
#define IOConnectCallAsyncScalarMethod(c, s, p, ref, n, arg, m, ret, count) \
    ((void)(ref), notify(s, p, *(arg)))
#define IOServiceNameMatching(name) name
#define IOServiceGetMatchingService(port, name) service(name)
#define IOServiceOpen(s, task, kind, out) (denied ? KERN_FAILURE : (*(out) = ++opens, KERN_SUCCESS))
#define IOObjectRelease(s) ((void)(s))
#define IOServiceClose(c) ((void)++closes)
#define IOConnectCallScalarMethod(c, cmd, arg, n, reply, count) \
    (*(count) = 1, scalar(cmd, *(arg), reply))
#define IOConnectCallStructMethod(c, cmd, arg, n, out, size) \
    ((void)(c), get_info(cmd, out))
#define IOConnectMapMemory64(c, type, task, address, bytes, option) \
    (++maps, *(address) = (uintptr_t)&ring, *(bytes) = sizeof(ring) - shortMap, KERN_SUCCESS)
#define IOConnectUnmapMemory64(c, type, task, address) ((void)++unmaps)

#include "../Driver/RTLBridge.c"

static Driver *open_case(int expected) {
    Driver *d = NULL;
    assert(sdr_connect(&d, 1024000, 99655000, -1, 0, 0, false) == expected);
    assert((d == NULL) == (expected != 0));
    return d;
}

int main(void) {
    for (unsigned n = 0; n <= 8194; ++n) {
        assert(sdr_complete_pairs(true, true, n) == (n && n <= 8192 && n % 2 == 0));
        assert(!sdr_complete_pairs(false, true, n));
        assert(!sdr_complete_pairs(true, false, n));
    }
    assert(!sdr_complete_pairs(true, true, UINT64_MAX));
    open_case(1);
    present = true;
    denied = true;
    open_case(2);
    denied = false;
    open_case(3);
    mockState.valid = mockState.streaming = 1;
    open_case(4);
    assert(stops == 0 && !tuned && !maps);
    mockState.streaming = 0;
    rejectRate = true;
    open_case(6);
    rejectRate = false;
    open_case(7); // invalid header
    ring.dataSize = RTLSDR_RING_DATA_SIZE;
    shortMap = true;
    open_case(7);
    shortMap = false;
    rejectStart = true;
    open_case(8);
    assert(!starts && !stops);
    rejectStart = false;
    stall = true;
    open_case(8);
    assert(starts == 1 && stops == 1);
    stall = false;
    Driver *d = open_case(0);
    assert(sdr_wait(d, 0) == 0 && sdr_restart(d, 1024000));
    assert(tuned == 99655000 && sdr_tune(d, 100000000) && tuned == 100000000);
    assert(sdr_gain(d, 297) && sdr_gain(d, -1));
    const size_t n = RTLSDR_RING_DATA_SIZE;
    ring.data[n-2] = 1;
    ring.data[n-1] = 2;
    ring.data[0] = 3;
    ring.data[1] = 4;
    ring.writeCount = n + 2;
    uint8_t dst[4];
    assert(sdr_written(d) == n + 2);
    assert(!sdr_copy(d, dst, 3, n-2, 2, 2));
    assert(!sdr_copy(d, dst, 4, n-2, 4, 0));
    assert(!sdr_copy(d, dst, 4, n-1, 1, 1));
    assert(!sdr_copy(d, dst, 4, 0, 2, SIZE_MAX));
    assert(sdr_copy(d, dst, 4, n-2, 2, 2));
    assert(memcmp(dst, "\1\2\3\4", 4) == 0);
    sdr_consumed(d, n+2);
    assert(ring.readCount == n+2);
    sdr_disconnect(d);
    native = true;
    assert(sdr_device() != 0);
    mockState.sampleRate = 2000000;
    rejectRate = true;
    rateCalls = 0;
    open_case(6);
    assert(rateCalls == 2 && starts == stops);
    rejectRate = false;
    rejectOnce = 1;
    rateCalls = 0;
    d = open_case(0);
    assert(rateCalls == 2 && mockState.sampleRate == 1024000);
    assert(d->native && corrections == 1);
    assert(sdr_wait(d, 2) == 1);
    rejectWait = true;
    assert(sdr_wait(d, 2) < 0);
    assert(sdr_restart(d, 1024000) && restarts == 1);
    sdr_disconnect(d);
    assert(starts == stops && maps == unmaps && opens == closes);
    return 0;
}
