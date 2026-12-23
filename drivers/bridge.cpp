// Optional SDR++ module for returning the frontend or a registered stereo stream.
#ifdef _WIN32
#define NOMINMAX
#include <winsock2.h>
using Socket = SOCKET;
constexpr Socket invalid = INVALID_SOCKET;
static void release(Socket fd) { closesocket(fd); }
#else
#include <arpa/inet.h>
#include <unistd.h>
#include <sys/socket.h>
#include <poll.h>
using Socket = int;
constexpr Socket invalid = -1;
static void release(Socket fd) { close(fd); }
#endif
#include <module.h>
#include <imgui.h>
#include <imgui_internal.h>
#include <gui/tuner.h>
#include <signal_path/signal_path.h>
#include <dsp/sink/handler_sink.h>
#include <algorithm>
#include <cstdint>
#include <atomic>
#include <fstream>
#include <filesystem>
#include <cstdlib>
#include <cstring>

SDRPP_MOD_INFO = {"sdr_rs_bridge", "sdr-rs tuning and return", "sdr-rs contributors", 0, 17, 0, 66};
namespace {
class Bridge final : public ModuleManager::Instance {
    const std::string suffix;
    const std::string livePort;
    Socket fd = invalid;
    ImGuiID hook = 0;
    std::atomic<uint32_t> generation{0};
    std::atomic<bool> failed{false};
    std::string name;
    dsp::stream<dsp::complex_t> iq;
    dsp::stream<dsp::stereo_t>* audio = nullptr;
    dsp::sink::Handler<dsp::complex_t> baseband;
    dsp::sink::Handler<dsp::stereo_t> stereo;
    bool bound = false;
    EventHandler<std::string> removing;
    struct Tune {
        uint64_t hz;
        int32_t offset;
        uint32_t tag;
    } cmd{};
    static_assert(sizeof(Tune) == 16);
    size_t used = 0;
    bool writeBytes(const void* src, size_t len) {
        auto p = static_cast<const char*>(src);
        while (len) {
#ifdef MSG_NOSIGNAL
            auto n = send(fd, p, len, MSG_NOSIGNAL);
#else
            auto n = send(fd, p, static_cast<int>(len), 0);
#endif
            if (n <= 0)
                return false;
            len -= n;
            p += n;
        }
        return true;
    }
    template <class T> static void output(T* data, int n, void* ctx) {
        static_assert(sizeof(T) == 8);
        auto b = static_cast<Bridge*>(ctx);
        auto tag = b->generation.load();
        if (!tag || n <= 0 || b->failed.load())
            return;
        while (n > 0) {
            uint32_t count = std::min(n, 65536);
            uint32_t header[] = {tag, count};
            if (!b->writeBytes(header, 8) || !b->writeBytes(data, 8 * count)) {
                b->failed = true;
                return;
            }
            n -= count;
            data += count;
        }
    }
    void detachAudio() {
        if (!audio)
            return;
        stereo.stop();
        sigpath::sinkManager.unbindStream(name, audio);
        audio = nullptr;
    }
    void update() {
        if (failed.load()) {
            disable();
            return;
        }
        if (audio && sigpath::sinkManager.getStreamSampleRate(name) != 48000) {
            disable();
            return;
        }
        for (int k = 0; k < 32; k++) {
#ifdef _WIN32
            WSAPOLLFD f{fd, POLLRDNORM, 0};
            if (WSAPoll(&f, 1, 0) <= 0)
                return;
#else
            pollfd f{fd, POLLIN, 0};
            if (poll(&f, 1, 0) <= 0)
                return;
#endif
            auto n = recv(fd, reinterpret_cast<char*>(&cmd) + used, sizeof(cmd) - used, 0);
            if (n <= 0) {
                failed = true;
                return;
            }
            used += n;
            if (used != sizeof(cmd))
                return;
            used = 0;
            tuner::iqTuning(static_cast<double>(cmd.hz));
            if (!name.empty() && sigpath::vfoManager.vfoExists(name))
                sigpath::vfoManager.setOffset(name, cmd.offset);
            generation = cmd.tag;
        }
    }

  public:
    explicit Bridge(const std::string& id)
        : suffix(id.rfind("sdr-rs bridge_", 0) == 0 ? id.substr(13) : ""),
          livePort(id.rfind("sdr-rs bridge@", 0) == 0 ? id.substr(14) : "") {}
    ~Bridge() override { disable(); }
    void postInit() override { enable(); }
    void enable() override {
        if (fd != invalid)
            return;
        const char* p = std::getenv(("SDR_RS_BRIDGE_PORT" + suffix).c_str());
        const char* route = std::getenv(("SDR_RS_BRIDGE_RETURN" + suffix).c_str());
        // Runtime additions get a unique listener. Keep startup environment
        // variables immutable while existing streams are running.
        std::string liveMode;
        if (!livePort.empty()) {
            const char* root = std::getenv("SDR_RS_INSTANCE_DIR");
            if (!root || livePort.size() > 5 || livePort.find_first_not_of("0123456789") != std::string::npos)
                return;
            std::ifstream file(std::filesystem::path(root) / ("route-" + livePort));
            if (!std::getline(file, liveMode)) return;
            p = livePort.c_str();
            route = liveMode.c_str();
        }
        failed = false;
        name.clear();
        used = 0;
        if (!p || !route)
            return;
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        addr.sin_port = htons(std::atoi(p));
        fd = socket(AF_INET, SOCK_STREAM, 0);
        if (fd == invalid)
            return;
        if (connect(fd, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) != 0) {
            disable();
            return;
        }
#ifdef _WIN32
        DWORD timeout = 200;
#else
        timeval timeout{0, 200000};
#endif
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, reinterpret_cast<const char*>(&timeout),
                   sizeof(timeout));
#ifdef SO_NOSIGPIPE
        int yes = 1;
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof(yes));
#endif
        if (!std::strcmp(route, "iq")) {
            baseband.init(&iq, output<dsp::complex_t>, this);
            baseband.start();
            sigpath::iqFrontEnd.bindIQStream(&iq);
            bound = true;
        } else if (!std::strncmp(route, "audio=", 6)) {
            name = route + 6;
            if (sigpath::sinkManager.getStreamSampleRate(name) != 48000 ||
                !(audio = sigpath::sinkManager.bindStream(name))) {
                disable();
                return;
            }
            stereo.init(audio, output<dsp::stereo_t>, this);
            stereo.start();
            removing.ctx = this;
            removing.handler = [](std::string id, void* ctx) {
                auto self = static_cast<Bridge*>(ctx);
                if (id == self->name) {
                    self->detachAudio();
                    self->failed = true;
                }
            };
            sigpath::sinkManager.onStreamUnregister.bindHandler(&removing);
        }
        ImGuiContextHook h{};
        h.Type = ImGuiContextHookType_NewFramePre;
        h.UserData = this;
        h.Callback = [](ImGuiContext*, ImGuiContextHook* h) {
            static_cast<Bridge*>(h->UserData)->update();
        };
        hook = ImGui::AddContextHook(ImGui::GetCurrentContext(), &h);
    }
    void disable() override {
        if (fd == invalid)
            return;
        if (hook && ImGui::GetCurrentContext())
            ImGui::RemoveContextHook(ImGui::GetCurrentContext(), hook);
        if (bound) {
            sigpath::iqFrontEnd.unbindIQStream(&iq);
            baseband.stop();
        }
        if (hook && !name.empty())
            sigpath::sinkManager.onStreamUnregister.unbindHandler(&removing);
        detachAudio();
        release(fd);
        fd = invalid;
        bound = false;
        hook = 0;
    }
    bool isEnabled() override { return fd != invalid; }
};
} // namespace
MOD_EXPORT void _INIT_() {}
MOD_EXPORT ModuleManager::Instance* _CREATE_INSTANCE_(std::string id) { return new Bridge(id); }
MOD_EXPORT void _DELETE_INSTANCE_(ModuleManager::Instance* i) { delete i; }
MOD_EXPORT void _END_() {}
