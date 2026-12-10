#include "clipboard_owner.h"
#include "ext-data-control-client.h"
#include "wlr-data-control-client.h"

#include <cerrno>
#include <chrono>
#include <cstring>
#include <fcntl.h>
#include <poll.h>
#include <unistd.h>

namespace cloudleaf::clipboard {
namespace {

constexpr const char *MimeUtf8 = "text/plain;charset=utf-8";
constexpr const char *MimeText = "text/plain";

struct Wayland {
    std::string_view text;
    uint32_t seat = 0;
    unsigned seats = 0;
    uint32_t ext = 0;
    uint32_t wlr = 0;
    bool active = true;
};

void advertise(void *state, wl_registry *, uint32_t name, const char *interface, uint32_t) {
    auto &wayland = *static_cast<Wayland *>(state);
    if (std::strcmp(interface, wl_seat_interface.name) == 0) {
        wayland.seat = name;
        ++wayland.seats;
    } else if (std::strcmp(interface, ext_data_control_manager_v1_interface.name) == 0) {
        wayland.ext = name;
    } else if (std::strcmp(interface, zwlr_data_control_manager_v1_interface.name) == 0) {
        wayland.wlr = name;
    }
}

void removeGlobal(void *, wl_registry *, uint32_t) {}

void transfer(const Wayland &wayland, const char *mime, int fd) {
    if (std::strcmp(mime, MimeUtf8) == 0 || std::strcmp(mime, MimeText) == 0) {
        const auto flags = fcntl(fd, F_GETFL);
        if (flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0) {
            auto text = wayland.text;
            const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(250);
            while (!text.empty()) {
                const auto count = write(fd, text.data(), text.size());
                if (count > 0) {
                    text.remove_prefix(static_cast<size_t>(count));
                } else if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) {
                    const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
                        deadline - std::chrono::steady_clock::now()).count();
                    pollfd handle{fd, POLLOUT, 0};
                    if (remaining <= 0 || poll(&handle, 1, static_cast<int>(remaining)) <= 0) {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
    }
    close(fd);
}

// 两个协议各有独立的生成类型和符号，所用事件语义相同。
#define CLOUDLEAF_DATA_CONTROL(prefix)                                                         \
    struct prefix {                                                                           \
        using Manager = prefix##_data_control_manager_v1;                                       \
        using Device = prefix##_data_control_device_v1;                                         \
        using Source = prefix##_data_control_source_v1;                                         \
        using Offer = prefix##_data_control_offer_v1;                                           \
        using DeviceListener = prefix##_data_control_device_v1_listener;                         \
        using SourceListener = prefix##_data_control_source_v1_listener;                         \
        using OfferListener = prefix##_data_control_offer_v1_listener;                           \
        static constexpr auto &interface = prefix##_data_control_manager_v1_interface;         \
        static constexpr auto device = prefix##_data_control_manager_v1_get_data_device;        \
        static constexpr auto source = prefix##_data_control_manager_v1_create_data_source;     \
        static constexpr auto setDeviceListener = prefix##_data_control_device_v1_add_listener; \
        static constexpr auto setSourceListener = prefix##_data_control_source_v1_add_listener; \
        static constexpr auto setOfferListener = prefix##_data_control_offer_v1_add_listener;    \
        static constexpr auto offer = prefix##_data_control_source_v1_offer;                    \
        static constexpr auto discard = prefix##_data_control_offer_v1_destroy;                 \
        static constexpr auto select = prefix##_data_control_device_v1_set_selection;          \
    }

CLOUDLEAF_DATA_CONTROL(ext);
CLOUDLEAF_DATA_CONTROL(zwlr);

template <typename Wire>
int serve(wl_display *display, wl_registry *registry, Wayland &state, uint32_t managerName) {
    using Device = typename Wire::Device;
    using Source = typename Wire::Source;
    using Offer = typename Wire::Offer;
    const auto device = static_cast<wl_seat *>(wl_registry_bind(registry, state.seat, &wl_seat_interface, 1));
    const auto manager = static_cast<typename Wire::Manager *>(
        wl_registry_bind(registry, managerName, &Wire::interface, 1));
    if (!device || !manager) {
        return 1;
    }
    const auto control = Wire::device(manager, device);
    const auto source = Wire::source(manager);
    if (!control || !source) {
        return 1;
    }
    static const typename Wire::DeviceListener deviceListener{
        [](void *, Device *, Offer *offer) {
            static const typename Wire::OfferListener listener{[](void *, Offer *, const char *) {}};
            Wire::setOfferListener(offer, &listener, nullptr);
        },
        [](void *, Device *, Offer *offer) {
            if (offer) {
                // 处理协议对象生命周期，不请求现有剪贴板内容。
                Wire::discard(offer);
            }
        },
        [](void *data, Device *) { static_cast<Wayland *>(data)->active = false; },
        [](void *, Device *, Offer *offer) { if (offer) Wire::discard(offer); },
    };
    static const typename Wire::SourceListener sourceListener{
        [](void *data, Source *, const char *mime, int fd) {
            transfer(*static_cast<const Wayland *>(data), mime, fd);
        },
        [](void *data, Source *) { static_cast<Wayland *>(data)->active = false; },
    };
    Wire::setDeviceListener(control, &deviceListener, &state);
    Wire::setSourceListener(source, &sourceListener, &state);
    Wire::offer(source, MimeUtf8);
    Wire::offer(source, MimeText);
    Wire::select(control, source);
    if (wl_display_roundtrip(display) < 0 || !state.active || !announce('C')) {
        return 1;
    }
    while (state.active && wl_display_dispatch(display) >= 0) {}
    return state.active ? 1 : 0;
}

}

int ownWayland(const char *target, std::string_view text) {
    auto *display = wl_display_connect(target);
    if (!display) {
        return 1;
    }
    auto *registry = wl_display_get_registry(display);
    Wayland state{text};
    static const wl_registry_listener listener{advertise, removeGlobal};
    int result = 1;
    if (registry && wl_registry_add_listener(registry, &listener, &state) == 0 &&
        wl_display_roundtrip(display) >= 0) {
        // Fcitx 未提供可验证的 seat 标识。多 seat 时拒绝把内容写进不同用户的剪贴板。
        if (state.seats != 1 || (!state.ext && !state.wlr)) {
            announce('U');
        } else if (state.ext) {
            result = serve<ext>(display, registry, state, state.ext);
        } else {
            result = serve<zwlr>(display, registry, state, state.wlr);
        }
    }
    wl_display_disconnect(display);
    return result;
}

}
