#pragma once

#include <string_view>

namespace cloudleaf::clipboard {

bool announce(char status);
int ownWayland(const char *display, std::string_view text);

}
