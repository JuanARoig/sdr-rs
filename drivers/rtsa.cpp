// Aaronia RTSA Suite V6 SDK. All SDK structures stay on this side of the ABI.
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#endif
#include <aaroniartsaapi.h>
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <memory>
#include <string>
#include <thread>
#ifdef _WIN32
#define EXPORT_API extern "C" __declspec(dllexport)
#else
#define EXPORT_API extern "C"
#endif

struct Rtsa {
    AARTSAAPI_Handle api{};
    AARTSAAPI_Device dev{};
    AARTSAAPI_Config root{};
    AARTSAAPI_Packet packet{sizeof(AARTSAAPI_Packet)};
    bool initialized = false, opened = false, selected = false, connected = false, running = false;
    unsigned pos = 0, remaining = 0;
    ~Rtsa() {
        if (running)
            AARTSAAPI_StopDevice(&dev);
        if (connected)
            AARTSAAPI_DisconnectDevice(&dev);
        if (selected)
            AARTSAAPI_CloseDevice(&api, &dev);
        if (opened)
            AARTSAAPI_Close(&api);
        if (initialized)
            AARTSAAPI_Shutdown();
    }
    bool text(const wchar_t* key, const wchar_t* value) {
        AARTSAAPI_Config cfg{};
        return AARTSAAPI_ConfigFind(&dev, &root, &cfg, key) == AARTSAAPI_OK &&
               AARTSAAPI_ConfigSetString(&dev, &cfg, value) == AARTSAAPI_OK;
    }
    bool number(const wchar_t* key, double value) {
        AARTSAAPI_Config cfg{};
        return AARTSAAPI_ConfigFind(&dev, &root, &cfg, key) == AARTSAAPI_OK &&
               AARTSAAPI_ConfigSetFloat(&dev, &cfg, value) == AARTSAAPI_OK;
    }
    bool rate(uint32_t hz) {
        const unsigned clocks[] = {92160000, 122880000, 184320000, 245760000};
        const wchar_t* names[] = {L"92MHz", L"122MHz", L"184MHz", L"245MHz"};
        for (unsigned i = 0; i < 4; ++i) {
            for (unsigned d = 1; d <= 512; d *= 2) {
                if (uint64_t(hz) * d != clocks[i])
                    continue;
                std::wstring setting = d == 1 ? L"Full" : L"1 / " + std::to_wstring(d);
                if (text(L"device/receiverclock", names[i]) &&
                    text(L"main/decimation", setting.c_str()))
                    return true;
            }
        }
        return false;
    }
};
EXPORT_API int sdr_rtsa_configure(Rtsa* r, double level, uint32_t compression, uint32_t agc,
                                    uint32_t amps) noexcept {
    if (!r || compression > 2 || agc > 2 || amps > 3 || !(level >= -100 && level <= 20))
        return -1;
    const wchar_t* compressionModes[] = {L"auto", L"raw", L"compressed"};
    const wchar_t* gainModes[] = {L"manual", L"peak", L"power"};
    const wchar_t* stages[] = {L"None", L"Amp", L"Preamp", L"Both"};
    try {
        return r->text(L"device/gaincontrol", gainModes[agc]) &&
               r->text(L"device/usbcompression", compressionModes[compression]) &&
               r->text(L"calibration/preamp", stages[amps]) &&
               (agc || r->number(L"main/reflevel", level)) ? 0 : -1;
    } catch (...) {
        return -1;
    }
}
EXPORT_API Rtsa* sdr_rtsa_open_v2(uint32_t index, uint32_t rate, uint64_t hz, double level,
                                    uint32_t compression, uint32_t agc, uint32_t amps) noexcept {
    if (compression > 2 || agc > 2 || amps > 3)
        return nullptr;
    try {
        auto r = std::make_unique<Rtsa>();
        if (AARTSAAPI_Init(AARTSAAPI_MEMORY_MEDIUM) != AARTSAAPI_OK)
            return nullptr;
        r->initialized = true;
        if (AARTSAAPI_Open(&r->api) != AARTSAAPI_OK)
            return nullptr;
        r->opened = true;
        if (AARTSAAPI_RescanDevices(&r->api, 2000) != AARTSAAPI_OK)
            return nullptr;
        AARTSAAPI_DeviceInfo info{sizeof(AARTSAAPI_DeviceInfo)};
        if (AARTSAAPI_EnumDevice(&r->api, L"spectranv6", index, &info) != AARTSAAPI_OK ||
            !info.ready)
            return nullptr;
        if (AARTSAAPI_OpenDevice(&r->api, &r->dev, L"spectranv6/raw", info.serialNumber) !=
            AARTSAAPI_OK)
            return nullptr;
        r->selected = true;
        AARTSAAPI_ConfigRoot(&r->dev, &r->root);
        if (!r->text(L"device/outputformat", L"iq") ||
            !r->text(L"device/receiverchannel", L"Rx1") || !r->rate(rate) ||
            !r->number(L"main/centerfreq", hz) || sdr_rtsa_configure(r.get(), level, compression, agc, amps) != 0)
            return nullptr;
        if (AARTSAAPI_ConnectDevice(&r->dev) != AARTSAAPI_OK)
            return nullptr;
        r->connected = true;
        if (AARTSAAPI_StartDevice(&r->dev) != AARTSAAPI_OK)
            return nullptr;
        r->running = true;
        return r.release();
    } catch (...) {
        return nullptr;
    }
}
EXPORT_API Rtsa* sdr_rtsa_open(uint32_t index, uint32_t rate, uint64_t hz, double level) noexcept {
    return sdr_rtsa_open_v2(index, rate, hz, level, 0, 0, 0);
}

EXPORT_API int sdr_rtsa_tune(Rtsa* r, uint64_t hz) noexcept {
    if (r->remaining) {
        AARTSAAPI_ConsumePackets(&r->dev, 0, 1);
        r->remaining = 0;
    }
    return r->number(L"main/centerfreq", hz) ? 0 : -1;
}
EXPORT_API int sdr_rtsa_read(Rtsa* r, float* samples, int capacity) noexcept {
    if (capacity <= 0)
        return -1;
    for (int i = 0; !r->remaining; ++i) {
        if (i >= 2000)
            return -2;
        auto rc = AARTSAAPI_GetPacket(&r->dev, 0, 0, &r->packet);
        if (rc == AARTSAAPI_EMPTY) {
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
            continue;
        }
        if (rc != AARTSAAPI_OK || !r->packet.fp32 || r->packet.num <= 0 || r->packet.num > 4194304)
            return -3;
        r->remaining = r->packet.num;
        r->pos = 0;
    }
    unsigned n = std::min<unsigned>(capacity, r->remaining);
    std::copy_n(r->packet.fp32 + 2 * r->pos, 2 * n, samples);
    r->pos += n;
    r->remaining -= n;
    if (!r->remaining)
        AARTSAAPI_ConsumePackets(&r->dev, 0, 1);
    return static_cast<int>(n);
}
EXPORT_API void sdr_rtsa_close(Rtsa* r) noexcept { delete r; }
