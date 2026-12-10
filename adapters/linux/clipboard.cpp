#include "clipboard.h"
#include "clipboard_text.h"

#include <cerrno>
#include <cstdlib>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>
#include <utility>

extern char **environ;

namespace cloudleaf::clipboard {
namespace {

struct Display {
    const char *mode;
    std::string socket;
};

Display resolveDisplay(std::string_view display) {
    if (display.substr(0, 4) == "x11:") {
        return {"x11", std::string(display.substr(4))};
    }
    if (display.substr(0, 8) == "wayland:") {
        return {"wayland", std::string(display.substr(8))};
    }
    const auto *x11 = std::getenv("DISPLAY");
    const auto *wayland = std::getenv("WAYLAND_DISPLAY");
    const auto *sessionType = std::getenv("XDG_SESSION_TYPE");
    if (wayland && *wayland && (!x11 || !*x11 || (sessionType && std::string_view(sessionType) == "wayland"))) {
        return {"wayland", wayland};
    }
    if (x11 && *x11 && (!wayland || !*wayland || (sessionType && std::string_view(sessionType) == "x11"))) {
        return {"x11", x11};
    }
    return {nullptr, {}};
}

void waitChild(int process, int flags) {
    while (waitpid(process, nullptr, flags) < 0 && errno == EINTR) {}
}

}

Clipboard::Clipboard(std::string executable) : executable_(std::move(executable)) {}

Clipboard::~Clipboard() {
    cancelPending();
    owner_.reset();
}

void Clipboard::Child::reap() {
    if (process < 0) {
        return;
    }
    const auto result = waitpid(process, nullptr, WNOHANG);
    if (result == process || (result < 0 && errno == ECHILD)) {
        close(socket);
        *this = {};
    }
}

void Clipboard::Child::reset() {
    reap();
    if (process >= 0) {
        close(socket);
        kill(process, SIGKILL);
        waitChild(process, 0);
        *this = {};
    }
}

Result Clipboard::start(std::string_view display, std::string_view text) {
    if (pending_.process >= 0) {
        return Result::Busy;
    }
    if (!validText(text)) {
        return Result::InvalidText;
    }
    const auto target = resolveDisplay(display);
    if (!target.mode || target.socket.empty() || target.socket.size() > 256 ||
        target.socket.find('\0') != std::string::npos) {
        return Result::NoDisplay;
    }
    if (executable_.empty() || executable_.front() != '/') {
        return Result::MissingOwner;
    }

    // 单个私有双向 socket 同时传递标准输入和确认，避免宿主因关闭的管道收到 SIGPIPE。
    int sockets[2];
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, sockets) != 0) {
        return Result::Failed;
    }
    const auto flags = fcntl(sockets[0], F_GETFL);
    if (flags < 0 || fcntl(sockets[0], F_SETFL, flags | O_NONBLOCK) < 0) {
        close(sockets[0]);
        close(sockets[1]);
        return Result::Failed;
    }
    posix_spawn_file_actions_t actions;
    auto error = posix_spawn_file_actions_init(&actions);
    if (error == 0) {
        error = posix_spawn_file_actions_adddup2(&actions, sockets[1], STDIN_FILENO);
        if (error == 0) {
            error = posix_spawn_file_actions_adddup2(&actions, sockets[1], STDOUT_FILENO);
        }
        if (error == 0) {
            error = posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
        }
        if (error == 0) {
            const char *argv[] = {executable_.c_str(), target.mode, target.socket.c_str(), nullptr};
            error = posix_spawn(&pending_.process, executable_.c_str(), &actions, nullptr,
                                const_cast<char *const *>(argv), environ);
        }
        posix_spawn_file_actions_destroy(&actions);
    }
    close(sockets[1]);
    if (error != 0) {
        close(sockets[0]);
        pending_ = {};
        return error == ENOENT ? Result::MissingOwner : Result::Failed;
    }
    pending_.socket = sockets[0];
    text_ = text;
    sent_ = 0;
    deadline_ = std::chrono::steady_clock::now() + std::chrono::seconds(3);
    return Result::Pending;
}

Result Clipboard::poll() {
    owner_.reap();
    if (pending_.process < 0) {
        return Result::Idle;
    }
    if (std::chrono::steady_clock::now() >= deadline_) {
        cancelPending();
        return Result::Timeout;
    }
    if (!text_.empty()) {
        const auto count = send(pending_.socket, text_.data() + sent_, text_.size() - sent_, MSG_NOSIGNAL);
        if (count < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
                return Result::Pending;
            }
            cancelPending();
            return Result::Failed;
        }
        sent_ += static_cast<size_t>(count);
        if (sent_ < text_.size()) {
            return Result::Pending;
        }
        shutdown(pending_.socket, SHUT_WR);
        text_.clear();
    }
    char reply;
    const auto count = recv(pending_.socket, &reply, 1, 0);
    if (count == 1 && reply == 'C') {
        owner_.reset();
        std::swap(owner_, pending_);
        return Result::Copied;
    }
    if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) {
        return Result::Pending;
    }
    cancelPending();
    return count == 1 && reply == 'U' ? Result::NoProtocol : Result::Failed;
}

void Clipboard::cancelPending() {
    pending_.reset();
    text_.clear();
}

}
