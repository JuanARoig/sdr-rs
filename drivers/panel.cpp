// Optional SDR++ companion module. Build with the headers matching the running
// core. Only the companion's own ImGui draw lists are rendered into the view.
#ifdef _WIN32
#define NOMINMAX
#include <winsock2.h>
#endif
#include <module.h>
#include <core.h>
#include <filesystem>
#include <fstream>
#include <imgui.h>
#include <imgui_internal.h>
#include <imgui_impl_opengl3.h>
#include <array>
#include <cstdlib>
#include <cstring>
#include <algorithm>
#include <vector>
#ifdef _WIN32
#include <windows.h>
#include <GL/gl.h>
using Socket = SOCKET;
static constexpr Socket invalid = INVALID_SOCKET;
static void release(Socket fd) { closesocket(fd); }
#else
#include <arpa/inet.h>
#include <sys/socket.h>
#include <unistd.h>
#include <poll.h>
#ifdef __APPLE__
#define GL_SILENCE_DEPRECATION
#include <OpenGL/gl3.h>
#else
#include <GL/gl.h>
#endif
using Socket = int;
static constexpr Socket invalid = -1;
static void release(Socket fd) { close(fd); }
#endif

struct GLFWwindow;
extern "C" GLFWwindow *glfwGetCurrentContext();
extern "C" void glfwHideWindow(GLFWwindow *);
extern "C" void glfwShowWindow(GLFWwindow *);
SDRPP_MOD_INFO = {"sdr_rs_view", "Embedded sdr-rs panel", "sdr-rs contributors", 0, 17, 0, 1};

namespace {
class View final : public ModuleManager::Instance {
    Socket conn = invalid;
    GLFWwindow *window = nullptr;
    ImGuiID pre = 0, post = 0;
    bool hidden = false, draw = false;
    std::array<int32_t, 8> req{};
    std::vector<unsigned char> frame;
    void disconnect() {
        if (conn != invalid)
            release(conn);
        conn = invalid;
        if (hidden)
            glfwShowWindow(window);
        hidden = false;
    }
    // Execute module operations only on the companion's UI thread,
    // outside the menu traversal. No DLL is unloaded during capture.
    std::filesystem::path inbox;
    void updateInstances() {
        namespace fs = std::filesystem;
        if (inbox.empty()) return;
        std::error_code ec;
        auto request = inbox / "change.json";
        if (!fs::exists(request, ec)) return;
        auto &manager = core::moduleManager;
        std::vector<std::string> created;
        std::vector<std::pair<std::string, std::string>> removed;
        std::string error;
        try {
            std::ifstream input(request);
            const auto changes = json::parse(input);
            input.close();
            const auto drop = changes.at("remove").get<std::vector<std::string>>();
            for (const auto& name : drop)
                if (!manager.instances.count(name))
                    throw std::runtime_error("Instance already removed: " + name);
            // Resolve dependencies first, while the old instances still run.
            for (const auto& item : changes.at("add")) {
                const auto id = item.at("id").get<std::string>();
                if (!manager.modules.count(id)) manager.loadModule(item.at("path").get<std::string>());
                if (!manager.modules.count(id)) throw std::runtime_error("Cannot load " + id);
                if (id == "sdr_rs_bridge" && manager.modules.at(id).info->versionMinor < 17)
                    throw std::runtime_error("Rebuild the bridge for live route changes");
            }
            const auto detach = changes.value("detach", std::vector<std::string>{});
            auto removeOne = [&](const std::string& name) {
                const auto id = manager.getInstanceModuleName(name);
                if (manager.deleteInstance(name) != 0)
                    throw std::runtime_error("Cannot remove " + name);
                removed.emplace_back(name, id);
            };
            for (const auto& name : detach) removeOne(name);
            for (const auto& item : changes.at("add")) {
                const auto id = item.at("id").get<std::string>();
                const auto name = item.at("name").get<std::string>();
                if (std::find(drop.begin(), drop.end(), name) != drop.end()) removeOne(name);
                if (manager.createInstance(name, id) != 0)
                    throw std::runtime_error("Cannot add " + name + ". Check dependencies and instance limits");
                created.push_back(name);
                manager.postInit(name);
                if (id == "sdr_rs_bridge" && !manager.instanceEnabled(name))
                    throw std::runtime_error("Cannot bind the requested stream. Check its name and 48 kHz rate");
            }
            for (const auto& name : drop)
                if (std::find(created.begin(), created.end(), name) == created.end() &&
                    std::find(detach.begin(), detach.end(), name) == detach.end()) removeOne(name);
        } catch (const std::exception& e) {
            error = e.what();
            for (auto it = created.rbegin(); it != created.rend(); ++it)
                manager.deleteInstance(*it);
            for (auto it = removed.rbegin(); it != removed.rend(); ++it) {
                if (manager.createInstance(it->first, it->second) == 0)
                    manager.postInit(it->first);
                else
                    error += ". Could not restore " + it->first + ", restart reception";
            }
        }
        fs::remove(request, ec);
        std::ofstream(inbox / "result.tmp") << error;
        fs::rename(inbox / "result.tmp", inbox / "result", ec);
    }
    void input() {
        updateInstances();
        if (conn == invalid || draw)
            return;
#ifdef _WIN32
        WSAPOLLFD f{conn, POLLRDNORM, 0};
        if (WSAPoll(&f, 1, 0) <= 0)
            return;
#else
        pollfd f{conn, POLLIN, 0};
        if (poll(&f, 1, 0) <= 0)
            return;
#endif
        auto *p = reinterpret_cast<char *>(req.data());
        auto n = recv(conn, p, sizeof(req), MSG_PEEK);
        if (n <= 0) {
            disconnect();
            return;
        }
        if (n != sizeof(req))
            return;
        if (recv(conn, p, sizeof(req), 0) != sizeof(req)) {
            disconnect();
            return;
        }
        if (!hidden) {
            glfwHideWindow(window);
            hidden = true;
        }
        auto &io = ImGui::GetIO();
        io.AddFocusEvent(!(req[6] & 16));
        io.AddKeyEvent(ImGuiKey_ModCtrl, req[6] & 1);
        io.AddKeyEvent(ImGuiKey_ModShift, req[6] & 2);
        io.AddKeyEvent(ImGuiKey_ModAlt, req[6] & 4);
        io.AddKeyEvent(ImGuiKey_ModSuper, req[6] & 8);
        io.AddMousePosEvent(float(req[0]), float(req[1]));
        for (int i = 0; i < 3; i++)
            io.AddMouseButtonEvent(i, (req[2] & (1 << i)) != 0);
        if (req[3])
            io.AddMouseWheelEvent(0, req[3] / 100.f);
        if (req[4] > 0 && req[4] <= 0x10ffff)
            io.AddInputCharacter(req[4]);
        if (req[7] > 0 && req[7] <= 0x10ffff)
            io.AddInputCharacter(req[7]);
        constexpr ImGuiKey keys[] = {ImGuiKey_Backspace, ImGuiKey_Enter,      ImGuiKey_Escape,
                                     ImGuiKey_LeftArrow, ImGuiKey_RightArrow, ImGuiKey_Delete,
                                     ImGuiKey_Tab, ImGuiKey_UpArrow, ImGuiKey_DownArrow, ImGuiKey_Home, ImGuiKey_End,
                                     ImGuiKey_PageUp, ImGuiKey_PageDown, ImGuiKey_Insert, ImGuiKey_Space,
                                     ImGuiKey_A, ImGuiKey_C, ImGuiKey_X, ImGuiKey_Z, ImGuiKey_Y};
        for (unsigned i = 0; i < sizeof(keys) / sizeof(keys[0]); i++)
            io.AddKeyEvent(keys[i], (req[5] & (1 << i)) != 0);
        draw = true;
    }
    void render() {
        if (!draw || conn == invalid)
            return;
        draw = false;
        auto *data = ImGui::GetDrawData();
        if (!data || data->DisplaySize.x <= 0 || data->DisplaySize.y <= 0) {
            disconnect();
            return;
        }
        int w = int(data->DisplaySize.x), h = int(data->DisplaySize.y);
        if (w < 1 || h < 1 || w > 2048 || h > 1536) {
            disconnect();
            return;
        }
        auto scale = data->FramebufferScale;
        data->FramebufferScale = ImVec2(1, 1);
        glViewport(0, 0, w, h);
        glClearColor(.04f, .06f, .08f, 1);
        glClear(GL_COLOR_BUFFER_BIT);
        ImGui_ImplOpenGL3_RenderDrawData(data);
        data->FramebufferScale = scale;
        frame.resize(8 + 4 * w * h);
        std::memcpy(frame.data(), &w, 4);
        std::memcpy(frame.data() + 4, &h, 4);
        glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, frame.data() + 8);
        size_t sent = 0;
        while (sent < frame.size()) {
            auto n = send(conn, reinterpret_cast<const char *>(frame.data() + sent),
                          int(frame.size() - sent),
#ifdef MSG_NOSIGNAL
                          MSG_NOSIGNAL
#else
                          0
#endif
            );
            if (n <= 0) {
                disconnect();
                return;
            }
            sent += size_t(n);
        }
    }
    static void callback(ImGuiContext *, ImGuiContextHook *hook) {
        auto *self = static_cast<View *>(hook->UserData);
        if (hook->Type == ImGuiContextHookType_NewFramePre)
            self->input();
        else
            self->render();
    }

public:
    ~View() override { disable(); }
    void postInit() override {
        enable();
        if (pre) {
            if (const char *dir = std::getenv("SDR_RS_INSTANCE_DIR")) {
                inbox = dir;
                std::ofstream(inbox / "ready") << "3";
            }
        }
    }
    void enable() override {
        if (pre || !ImGui::GetCurrentContext() ||
            std::strcmp(ImGui::GetVersion(), IMGUI_VERSION) != 0)
            return;
        auto *value = std::getenv("SDR_RS_VIEW_PORT");
        if (!value) {
            // Separate window. Service module changes without capturing frames.
            if (!std::getenv("SDR_RS_INSTANCE_DIR")) return;
            ImGuiContextHook hook{};
            hook.UserData = this;
            hook.Callback = callback;
            hook.Type = ImGuiContextHookType_NewFramePre;
            pre = ImGui::AddContextHook(ImGui::GetCurrentContext(), &hook);
            return;
        }
        if (!(window = glfwGetCurrentContext())) return;
        auto port = std::atoi(value);
        if (port < 1 || port > 65535)
            return;
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        addr.sin_port = htons(uint16_t(port));
        conn = socket(AF_INET, SOCK_STREAM, 0);
        if (conn == invalid)
            return;
        if (connect(conn, reinterpret_cast<sockaddr *>(&addr), sizeof(addr)) != 0) {
            disconnect();
            return;
        }
#ifdef _WIN32
        DWORD timeout = 500;
#else
        timeval timeout{0, 500000};
#endif
        setsockopt(conn, SOL_SOCKET, SO_SNDTIMEO, reinterpret_cast<const char *>(&timeout),
                   sizeof(timeout));
#ifdef SO_NOSIGPIPE
        int yes = 1;
        setsockopt(conn, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof(yes));
#endif
        ImGuiContextHook hook{};
        hook.UserData = this;
        hook.Callback = callback;
        hook.Type = ImGuiContextHookType_NewFramePre;
        pre = ImGui::AddContextHook(ImGui::GetCurrentContext(), &hook);
        hook.Type = ImGuiContextHookType_RenderPost;
        post = ImGui::AddContextHook(ImGui::GetCurrentContext(), &hook);
    }
    void disable() override {
        if (pre && ImGui::GetCurrentContext()) {
            ImGui::RemoveContextHook(ImGui::GetCurrentContext(), pre);
            if (post) ImGui::RemoveContextHook(ImGui::GetCurrentContext(), post);
        }
        pre = post = 0;
        disconnect();
    }
    bool isEnabled() override { return pre != 0; }
};
} // namespace
MOD_EXPORT void _INIT_() {}
MOD_EXPORT ModuleManager::Instance *_CREATE_INSTANCE_(std::string) { return new View(); }
MOD_EXPORT void _DELETE_INSTANCE_(ModuleManager::Instance *i) { delete i; }
MOD_EXPORT void _END_() {}
