#pragma once

#include <chrono>
#include <string>
#include <string_view>

namespace cloudleaf::clipboard {

enum class Result { Idle, Pending, Copied, InvalidText, NoDisplay, NoProtocol, MissingOwner, Busy, Failed, Timeout };

class Clipboard {
public:
    explicit Clipboard(std::string executable);
    ~Clipboard();
    Clipboard(const Clipboard &) = delete;
    Clipboard &operator=(const Clipboard &) = delete;

    Result start(std::string_view display, std::string_view text);
    Result poll();
    void cancelPending();

private:
    struct Child {
        int process = -1;
        int socket = -1;
        void reap();
        void reset();
    };

    const std::string executable_;
    Child owner_;
    Child pending_;
    std::string text_;
    size_t sent_ = 0;
    std::chrono::steady_clock::time_point deadline_;
};

}
