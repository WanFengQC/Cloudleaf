#include "clipboard.h"

#include <chrono>
#include <cstdlib>
#include <iostream>
#include <thread>

namespace clip = cloudleaf::clipboard;

int main(int argc, char **argv) {
    if (argc != 3) {
        return 2;
    }
    clip::Clipboard clipboard(argv[1]);
    unsigned char bytes[4];
    while (std::cin.read(reinterpret_cast<char *>(bytes), sizeof(bytes))) {
        const auto size = static_cast<size_t>(bytes[0]) + 256 * static_cast<size_t>(bytes[1]) +
                          65536 * static_cast<size_t>(bytes[2]);
        if (bytes[3] != 0 || size > 70000) {
            return 2;
        }
        std::string text(size, '\0');
        if (!std::cin.read(text.data(), static_cast<std::streamsize>(size))) {
            return 2;
        }
        auto result = clipboard.start(argv[2], text);
        while (result == clip::Result::Pending) {
            result = clipboard.poll();
            std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
        std::cout << static_cast<int>(result) << std::endl;
    }
    return 0;
}
