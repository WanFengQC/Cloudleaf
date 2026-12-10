#pragma once

#include <cstddef>
#include <string_view>

namespace cloudleaf::clipboard {

inline constexpr size_t MaxText = 64 * 1024;

inline bool validText(std::string_view text) {
    if (text.empty() || text.size() > MaxText) {
        return false;
    }
    for (size_t i = 0; i < text.size();) {
        const auto first = static_cast<unsigned char>(text[i++]);
        if (first == 0) {
            return false;
        }
        if (first < 0x80) {
            continue;
        }
        const auto width = first < 0xe0 ? 2u : first < 0xf0 ? 3u : 4u;
        if (first < 0xc2 || first > 0xf4 || text.size() - i < width - 1) {
            return false;
        }
        const auto second = static_cast<unsigned char>(text[i]);
        if ((first == 0xe0 && second < 0xa0) || (first == 0xed && second >= 0xa0) ||
            (first == 0xf0 && second < 0x90) || (first == 0xf4 && second >= 0x90)) {
            return false;
        }
        for (unsigned j = 1; j < width; ++j) {
            if ((static_cast<unsigned char>(text[i++]) & 0xc0) != 0x80) {
                return false;
            }
        }
    }
    return true;
}

}
