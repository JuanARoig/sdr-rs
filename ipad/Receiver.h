#ifndef SDR_RS_RECEIVER_H
#define SDR_RS_RECEIVER_H
#include <stdbool.h>
#include <stdint.h>

typedef struct {
    uint32_t hz, mode, replay_center;
    float volume;
    int32_t gain, relative;
    uint32_t secondary_mode;
    float secondary_level;
    uint32_t bandwidth, secondary_bandwidth; // Hz. Zero uses the mode default.
    bool automatic, hysteresis, soft;
    uint8_t decoder;
    int16_t dcs;
    bool sync_am, notch, afc;
    uint8_t reduction;
    bool auto_nr;
    uint32_t usb_rate, direct;
    int32_t ppm;
    bool digital_agc, adjacent, multipath, adaptive_buffer, priority;
} Dial;

typedef struct {
    uint64_t samples;
    float level;
    uint32_t state, rate;
    float second_level;
    float bins[1024];
    uint8_t station[128];
    uint8_t message[512];
    bool recording;
    // One poll only. 0 = no result, 1 = finalized, 2 = failed.
    uint8_t replay_result;
    uint8_t replay_error[256];
    uint32_t delay, available, preview, scan_hz, scan_mode, center;
    bool paused, scanning, retryable;
    uint64_t clipped, stalls, lost, missing, dropped;
    uint8_t decoded[2048];
    uint32_t image_width, image_height, image_size;
    bool hit;
    uint8_t issue[32];
    uint64_t audio_ms;
    int32_t gain_limit, suggested;
    uint32_t calls[32];
    uint64_t call_clock;
    uint64_t call_hz[32];
    uint8_t activity[512];
} Readout;
uint64_t sdr_device(void);
typedef struct { float snr, clip, gain, messages, aircraft, range_nm; } SignalPoint;
uint32_t sdr_trend(SignalPoint *points, uint32_t capacity);
bool sdr_last_call(void);
bool sdr_call_at(uint64_t stamp);
void sdr_chart(bool visible);
bool sdr_weather(void);
bool sdr_hold(bool hold);
bool sdr_exclude(const uint32_t *items, uint32_t count);
int32_t sdr_peak(const Readout *readout, int32_t offset);
const char *sdr_traffic(uint32_t action, const char *options, double width, double height);
bool sdr_image(uint8_t *dest, uint32_t n);

// Main thread only. Source 0 is USB, 1 demo, 2 a stereo I/Q WAV, 3 rtl_tcp, 4 SDR++ server.
// For network sources file is a NUL-terminated host:port. UINT32_MAX disables channel 2.
// States are idle (0), opening (1), running (2) and stopping (3).
uint32_t sdr_group(const char *lines, float gate, bool speech);
bool sdr_begin(uint32_t source, Dial dial, bool audio, const char *file);
bool sdr_begin_at(uint32_t source, Dial dial, bool audio, const char *file, uint32_t ms);
bool sdr_mark(void);
bool sdr_report(uint64_t stamp);
bool sdr_adjust(Dial dial, bool gain_changed);
uint32_t sdr_capture_center(uint32_t hz, bool direct);
float sdr_channel_shift(uint32_t mode, uint32_t width);
bool sdr_history(uint32_t seconds, bool iq);
bool sdr_save_history(const char *file, bool iq, uint32_t end, uint32_t length);
bool sdr_record(const char *file, bool baseband, uint32_t split_mib);
bool sdr_shift(uint32_t delay, bool paused, uint32_t hz);
// First = 0 stops scanning. First = 0 and step > 0 skips to next.
bool sdr_scan(uint32_t first, uint32_t last, uint32_t step, float threshold, bool adaptive);
bool sdr_scan_list(const uint32_t *freq, const uint32_t *mode, uint32_t count, float threshold, bool adaptive);
void sdr_stop(void);
bool sdr_poll(Readout *out);
#endif
