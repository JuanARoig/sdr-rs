// C boundary for librfnm's C++-only device and stream types.
#include <librfnm/device.h>
#include <librfnm/rx_stream.h>
#include <memory>
struct Receiver {
    rfnm::device radio;
    unsigned channel;
    std::unique_ptr<rfnm::rx_stream> stream;
    Receiver(const char* serial, unsigned ch) : radio(rfnm::TRANSPORT_USB, serial), channel(ch) {}
};
#ifdef _WIN32
#define EXPORT_API extern "C" __declspec(dllexport)
#else
#define EXPORT_API extern "C"
#endif
EXPORT_API Receiver* sdr_rfnm_open(const char* serial, unsigned ch, uint32_t rate, int gain,
                        int notch, int64_t hz) noexcept {
    try {
        if (ch >= 8) return nullptr;
        auto rx = std::make_unique<Receiver>(serial, ch);
        auto& radio = rx->radio;
        if (radio.set_samp_rate(rate) || radio.set_stream_format(rfnm::STREAM_FORMAT_CF32)
            || radio.set_rx_channel_gain(ch, gain)
            || radio.set_rx_channel_fm_notch(ch, notch ? RFNM_FM_NOTCH_ON : RFNM_FM_NOTCH_OFF)
            || radio.set_rx_channel_freq(ch, hz, true)) return nullptr;
        rx->stream = std::make_unique<rfnm::rx_stream>(radio, 1u << ch);
        if (rx->stream->start()) return nullptr;
        return rx.release();
    } catch (...) { return nullptr; }
}
EXPORT_API int sdr_rfnm_path(Receiver* rx, unsigned path) noexcept {
    try {
        if (path > RFNM_PATH_EMBED_ANT || rx->channel >= rx->radio.get_rx_channel_count()) return -1;
        auto channel = rx->radio.get_rx_channel(rx->channel);
        if (!channel) return -1;
        for (auto p : channel->path_possible) {
            if (p == path) return rx->radio.set_rx_channel_path(rx->channel, p, true);
        }
    } catch (...) {}
    return -1;
}
EXPORT_API int sdr_rfnm_controls(Receiver* rx, int gain, int notch) noexcept {
    try {
        if (rx->radio.set_rx_channel_gain(rx->channel, gain)) return -1;
        return rx->radio.set_rx_channel_fm_notch(rx->channel,
            notch ? RFNM_FM_NOTCH_ON : RFNM_FM_NOTCH_OFF);
    } catch (...) { return -1; }
}
EXPORT_API int sdr_rfnm_tune(Receiver* rx, int64_t hz) noexcept {
    try { return rx->radio.set_rx_channel_freq(rx->channel, hz, true); }
    catch (...) { return -1; }
}
EXPORT_API int sdr_rfnm_read(Receiver* rx, void* buffer, size_t count, size_t* got) noexcept {
    uint64_t timestamp = 0;
    try { return rx->stream->read(&buffer, count, *got, timestamp, 1000000); }
    catch (...) { return -1; }
}
EXPORT_API void sdr_rfnm_close(Receiver* rx) noexcept {
    std::unique_ptr<Receiver> owned(rx);
    try { rx->stream->stop(); } catch (...) {}
}
