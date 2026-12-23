#ifndef SDR_RS_RECEIVER_H
#define SDR_RS_RECEIVER_H
#include <stdbool.h>
#include <stdint.h>

typedef struct {
    uint32_t hz, mode;
    float volume;
    int32_t gain, relative;
    uint32_t secondary_mode;
    float secondary_level;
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
} Readout;

// Main thread only. Source 0 is USB, 1 demo, 2 a stereo I/Q WAV, 3 rtl_tcp, 4 SDR++ server.
// For network sources file is a NUL-terminated host:port. UINT32_MAX disables channel 2.
// States are idle (0), opening (1), running (2) and stopping (3).
bool sdr_begin(uint32_t source, Dial dial, bool audio, const char *file);
bool sdr_adjust(Dial dial, bool gain_changed);
uint32_t sdr_capture_center(uint32_t hz);
float sdr_channel_shift(uint32_t mode, uint32_t width);
bool sdr_history(uint32_t seconds, bool iq);
bool sdr_save_history(const char *file, bool iq);
bool sdr_record(const char *file, bool baseband);
void sdr_stop(void);
bool sdr_poll(Readout *out);
#endif
