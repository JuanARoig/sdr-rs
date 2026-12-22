// Compile with the matching SDK headers and no hardware library.
// c++ -std=c++17 -I/path/to/sdk/include tests/harogic.cpp -o htra-test
#include "../drivers/harogic.cpp"
#include <cassert>

static int starts = 0;
static int stops = 0;

int Device_Open(void** handle, int, const BootProfile_TypeDef*, BootInfo_TypeDef*) {
    *handle = &starts;
    return 0;
}
int IQS_ProfileDeInit(void**, IQS_Profile_TypeDef* p) {
    p->NativeIQSampleRate_SPS = 4096000;
    return 0;
}
int Device_Close(void**) { return 0; }
int IQS_BusTriggerStop(void**) { ++stops; return 0; }
int IQS_BusTriggerStart(void**) { ++starts; return 0; }
int IQS_GetIQStream_PM1(void**, IQStream_TypeDef*) { return -1; }
int IQS_Configuration(void**, const IQS_Profile_TypeDef* p,
                      IQS_Profile_TypeDef* out, IQS_StreamInfo_TypeDef* info) {
    if (p->RxPort == TR_Port) return -1;
    *out = *p;
    info->IQSampleRate = 1024000;
    info->PacketSamples = 1024;
    return 0;
}

int main() {
    auto radio = sdr_htra_open_v3(0, 1024000, 99900000, -20, 0, 0, 0, 0, 0);
    assert(radio && radio->streaming && radio->profile.RxPort == ExternalPort);
    auto rc = sdr_htra_update_v1(radio, 99900000, -25, 1, 1, 2, 1, 1);
    assert(rc == 0 && radio->streaming && radio->profile.RxPort == InternalPort);
    assert(radio->profile.LOOptimization == LOOpt_Spur);
    rc = sdr_htra_update_v1(radio, 99900000, -20, 0, 3, 1, 0, 0);
    assert(rc < 0 && radio->streaming && radio->profile.RxPort == InternalPort);
    assert(radio->profile.GainStrategy == HighLinearityPreferred);
    rc = sdr_htra_update_v1(radio, 99900000, -20, 0, 9, 1, 0, 0);
    assert(rc < 0);
    sdr_htra_close(radio);
    assert(starts == 3 && stops == 3);
}
