#include "clipboard_owner.h"
#include "clipboard_text.h"

#include <X11/Xatom.h>
#include <X11/Xlib.h>

#include <cerrno>
#include <csignal>
#include <string>
#include <sys/socket.h>
#include <unistd.h>

namespace cloudleaf::clipboard {
namespace {

int ownX11(const char *target, std::string_view text) {
    Display *display = XOpenDisplay(target);
    if (!display) {
        return 1;
    }
    const Window window = XCreateSimpleWindow(display, DefaultRootWindow(display), 0, 0, 1, 1, 0, 0, 0);
    const auto clipboard = XInternAtom(display, "CLIPBOARD", False);
    const auto targets = XInternAtom(display, "TARGETS", False);
    const auto utf8 = XInternAtom(display, "UTF8_STRING", False);
    const auto plain = XInternAtom(display, "text/plain;charset=utf-8", False);
    XSetSelectionOwner(display, clipboard, window, CurrentTime);
    if (XGetSelectionOwner(display, clipboard) != window || !announce('C')) {
        XCloseDisplay(display);
        return 1;
    }
    // 粘贴请求方在发出请求后可能关闭窗口。失败仅影响该次传输。
    XSetErrorHandler([](Display *, XErrorEvent *) { return 0; });
    for (;;) {
        XEvent event{};
        XNextEvent(display, &event);
        if (event.type == SelectionClear) {
            break;
        }
        if (event.type != SelectionRequest) {
            continue;
        }
        const auto &request = event.xselectionrequest;
        const auto property = request.property == None ? request.target : request.property;
        XEvent response{};
        auto &reply = response.xselection;
        reply.type = SelectionNotify;
        reply.display = display;
        reply.requestor = request.requestor;
        reply.selection = request.selection;
        reply.target = request.target;
        reply.time = request.time;
        reply.property = None;
        if (request.target == targets) {
            const Atom supported[] = {targets, utf8, plain};
            XChangeProperty(display, request.requestor, property, XA_ATOM, 32, PropModeReplace,
                            reinterpret_cast<const unsigned char *>(supported), 3);
            reply.property = property;
        } else if (request.target == utf8 || request.target == plain) {
            XChangeProperty(display, request.requestor, property, request.target, 8, PropModeReplace,
                            reinterpret_cast<const unsigned char *>(text.data()), static_cast<int>(text.size()));
            reply.property = property;
        }
        XSendEvent(display, request.requestor, False, 0, &response);
        XFlush(display);
    }
    XCloseDisplay(display);
    return 0;
}

}

bool announce(char status) {
    return send(STDOUT_FILENO, &status, 1, MSG_NOSIGNAL) == 1;
}

}

int main(int argc, char **argv) {
    namespace clip = cloudleaf::clipboard;
    if (argc != 3 || (std::string_view(argv[1]) != "x11" && std::string_view(argv[1]) != "wayland")) {
        return 2;
    }
    std::signal(SIGPIPE, SIG_IGN);
    std::string text;
    char buffer[4096];
    for (;;) {
        const auto size = read(STDIN_FILENO, buffer, sizeof(buffer));
        if (size == 0) {
            break;
        }
        if (size < 0) {
            if (errno == EINTR) {
                continue;
            }
            return 2;
        }
        text.append(buffer, static_cast<size_t>(size));
        if (text.size() > clip::MaxText) {
            return 2;
        }
    }
    if (!clip::validText(text)) {
        return 2;
    }
    return std::string_view(argv[1]) == "x11" ? clip::ownX11(argv[2], text)
                                              : clip::ownWayland(argv[2], text);
}
