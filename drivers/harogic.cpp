// Receive-only C boundary for the Harogic HTRA API.
#include <cstddef>
#include <cstdint>
#include <cmath>
#include <algorithm>
#include <memory>
#include <htra_api.h>
#ifdef _WIN32
#define EXPORT_API extern "C" __declspec(dllexport)
#else
#define EXPORT_API extern "C"
#endif

struct HtraReceiver {
    void* handle = nullptr;
    IQS_Profile_TypeDef profile{};
    IQS_StreamInfo_TypeDef info{};
    const int16_t* data = nullptr;
    uint32_t remaining = 0;
    bool streaming = false;
    uint32_t rate = 0;

    ~HtraReceiver() {
        if (streaming) IQS_BusTriggerStop(&handle);
        if (handle) Device_Close(&handle);
    }
    int configure(uint64_t hz, int level) {
        if (streaming && IQS_BusTriggerStop(&handle) < 0) return -1;
        streaming = false;
        remaining = 0;
        profile.CenterFreq_Hz = static_cast<double>(hz);
        profile.RefLevel_dBm = level;
        IQS_Profile_TypeDef actual{};
        if (IQS_Configuration(&handle, &profile, &actual, &info) < 0 ||
            actual.DataFormat != Complex16bit || !info.PacketSamples ||
            info.PacketSamples > 4194304 || !std::isfinite(info.IQSampleRate) ||
            std::abs(info.IQSampleRate - rate) > .5) return -2;
        if (IQS_BusTriggerStart(&handle) < 0) return -3;
        streaming = true;
        return 0;
    }
};
EXPORT_API HtraReceiver* sdr_htra_open_v3(int index, uint32_t rate, uint64_t hz, int level,
        int linear, int port, int lo, int preamp, int agc) noexcept {
    if (port < -1 || port > 5 || lo < -1 || lo > 3 || preamp < -1 || preamp > 1
        || agc < -1 || agc > 1) return nullptr;
    try {
        auto r = std::make_unique<HtraReceiver>();
        BootProfile_TypeDef boot{};
        BootInfo_TypeDef info{};
        boot.PhysicalInterface = PhysicalInterface_TypeDef::USB;
        boot.DevicePowerSupply = DevicePowerSupply_TypeDef::USBPortOnly;
        if (Device_Open(&r->handle, index, &boot, &info) < 0 || !r->handle) return nullptr;
        auto& p = r->profile;
        if (IQS_ProfileDeInit(&r->handle, &p) < 0 || !rate) return nullptr;
        unsigned dec = 1;
        while (dec < 128 && p.NativeIQSampleRate_SPS / dec > rate + .5) dec *= 2;
        p.DecimateFactor = dec;
        p.Atten = -1;
        p.GainStrategy = linear ? HighLinearityPreferred : LowNoisePreferred;
        static constexpr RxPort_TypeDef ports[] = {ExternalPort, InternalPort, ANT_Port, TR_Port, SWR_Port, INT_Port};
        static constexpr LOOptimization_TypeDef modes[] = {LOOpt_Auto, LOOpt_Speed, LOOpt_Spur, LOOpt_PhaseNoise};
        if (port >= 0) p.RxPort = ports[port];
        if (lo >= 0) p.LOOptimization = modes[lo];
        if (preamp >= 0) p.Preamplifier = preamp ? AutoOn : ForcedOff;
        if (agc >= 0) p.EnableIFAGC = agc;
        p.BusTimeout_ms = 250;
        p.TriggerSource = Bus;
        p.TriggerMode = Adaptive;
        p.DataFormat = Complex16bit;
        r->rate = rate;
        return r->configure(hz,level) == 0 ? r.release() : nullptr;
    } catch (...) { return nullptr; }
}
EXPORT_API HtraReceiver* sdr_htra_open_v2(int index, uint32_t rate, uint64_t hz, int level, int linear) noexcept {
    return sdr_htra_open_v3(index, rate, hz, level, linear, -1, -1, -1, -1);
}
EXPORT_API HtraReceiver* sdr_htra_open(int index, uint32_t rate, uint64_t hz, int level) noexcept {
    return sdr_htra_open_v2(index, rate, hz, level, 0);
}
EXPORT_API int sdr_htra_update_v1(HtraReceiver* r, uint64_t hz, int level,
        int linear, int port, int lo, int preamp, int agc) noexcept {
    if (!r || port < -1 || port > 5 || lo < -1 || lo > 3 || preamp < -1 || preamp > 1
        || agc < -1 || agc > 1) return -1;
    try {
        auto& p = r->profile;
        const auto saved = p;
        p.GainStrategy = linear ? HighLinearityPreferred : LowNoisePreferred;
        static constexpr RxPort_TypeDef ports[] = {ExternalPort, InternalPort, ANT_Port, TR_Port, SWR_Port, INT_Port};
        static constexpr LOOptimization_TypeDef modes[] = {LOOpt_Auto, LOOpt_Speed, LOOpt_Spur, LOOpt_PhaseNoise};
        if (port >= 0) p.RxPort = ports[port];
        if (lo >= 0) p.LOOptimization = modes[lo];
        if (preamp >= 0) p.Preamplifier = preamp ? AutoOn : ForcedOff;
        if (agc >= 0) p.EnableIFAGC = agc;
        const int rc = r->configure(hz, level);
        if (rc != 0) {
            p = saved;
            r->configure(static_cast<uint64_t>(saved.CenterFreq_Hz), saved.RefLevel_dBm);
        }
        return rc;
    } catch (...) { return -1; }
}
EXPORT_API int sdr_htra_set(HtraReceiver* r, uint64_t hz, int level) noexcept {
    try { return r->configure(hz,level); } catch (...) { return -1; }
}
EXPORT_API int sdr_htra_read(HtraReceiver* r, int16_t* dst, int capacity) noexcept {
    try {
        if (!r->streaming || capacity <= 0) return -1;
        if (!r->remaining) {
            IQStream_TypeDef packet{};
            int rc = IQS_GetIQStream_PM1(&r->handle, &packet);
            if (rc < 0 || !packet.AlternIQStream) return -1;
            r->data = static_cast<const int16_t*>(packet.AlternIQStream);
            r->remaining = r->info.PacketSamples;
        }
        auto n = std::min<uint32_t>(capacity, r->remaining);
        std::copy_n(r->data, 2*n, dst);
        r->data += 2*n;
        r->remaining -= n;
        return static_cast<int>(n);
    } catch (...) { return -1; }
}
EXPORT_API void sdr_htra_close(HtraReceiver* r) noexcept { delete r; }
