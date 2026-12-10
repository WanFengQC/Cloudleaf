cmake_minimum_required(VERSION 3.21)
project(cloudleaf_fcitx5 LANGUAGES C CXX)

find_package(Fcitx5Core 5.1.7 REQUIRED)
find_package(Threads REQUIRED)
find_package(PkgConfig REQUIRED)
find_package(X11 REQUIRED)
pkg_check_modules(WAYLAND REQUIRED IMPORTED_TARGET wayland-client)
pkg_get_variable(WAYLAND_PROTOCOLS_DIR wayland-protocols pkgdatadir)
find_program(WAYLAND_SCANNER wayland-scanner REQUIRED)
find_file(CLOUDLEAF_EXT_DATA_CONTROL ext-data-control-v1.xml REQUIRED
    PATHS "${WAYLAND_PROTOCOLS_DIR}/staging/ext-data-control" NO_DEFAULT_PATH)
find_file(CLOUDLEAF_WLR_DATA_CONTROL wlr-data-control-unstable-v1.xml REQUIRED
    PATHS /usr/share/wlr-protocols/unstable
          /usr/share/cargo/registry/wayland-protocols-wlr-0.2.0/wlr-protocols/unstable)
if(NOT EXISTS "${CLOUDLEAF_NATIVE_STATIC}")
    message(FATAL_ERROR "Build cloudleaf-native-core with Cargo first and set CLOUDLEAF_NATIVE_STATIC")
endif()

add_library(cloudleaf-fcitx5 SHARED cloudleaf.cpp clipboard.cpp)
set_target_properties(cloudleaf-fcitx5 PROPERTIES PREFIX "" CXX_VISIBILITY_PRESET hidden)
target_compile_features(cloudleaf-fcitx5 PRIVATE cxx_std_17)
target_compile_options(cloudleaf-fcitx5 PRIVATE -Wall -Wextra -Werror)
target_link_options(cloudleaf-fcitx5 PRIVATE -Wl,--no-undefined -Wl,--exclude-libs,ALL)
target_include_directories(cloudleaf-fcitx5 PRIVATE ../native-core/include)
target_link_libraries(cloudleaf-fcitx5 PRIVATE
    "${CLOUDLEAF_NATIVE_STATIC}" Fcitx5::Core Threads::Threads ${CMAKE_DL_LIBS} m rt util)

add_executable(cloudleaf-fcitx-replay replay.cpp)
target_compile_features(cloudleaf-fcitx-replay PRIVATE cxx_std_17)
target_compile_options(cloudleaf-fcitx-replay PRIVATE -Wall -Wextra -Werror)
target_link_libraries(cloudleaf-fcitx-replay PRIVATE Fcitx5::Core ${CMAKE_DL_LIBS})

function(cloudleaf_wayland_protocol name xml)
    file(SHA256 "${xml}" protocol_sha)
    message(STATUS "Cloudleaf ${name} protocol sha256=${protocol_sha} ${xml}")
    add_custom_command(OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/${name}-client.h"
                              "${CMAKE_CURRENT_BINARY_DIR}/${name}-protocol.c"
        COMMAND "${WAYLAND_SCANNER}" client-header "${xml}" "${CMAKE_CURRENT_BINARY_DIR}/${name}-client.h"
        COMMAND "${WAYLAND_SCANNER}" private-code "${xml}" "${CMAKE_CURRENT_BINARY_DIR}/${name}-protocol.c"
        DEPENDS "${xml}" VERBATIM)
endfunction()

cloudleaf_wayland_protocol(ext-data-control "${CLOUDLEAF_EXT_DATA_CONTROL}")
cloudleaf_wayland_protocol(wlr-data-control "${CLOUDLEAF_WLR_DATA_CONTROL}")
add_executable(cloudleaf-clipboard-owner clipboard_owner.cpp clipboard_wayland.cpp
    "${CMAKE_CURRENT_BINARY_DIR}/ext-data-control-client.h"
    "${CMAKE_CURRENT_BINARY_DIR}/ext-data-control-protocol.c"
    "${CMAKE_CURRENT_BINARY_DIR}/wlr-data-control-client.h"
    "${CMAKE_CURRENT_BINARY_DIR}/wlr-data-control-protocol.c")
target_compile_features(cloudleaf-clipboard-owner PRIVATE cxx_std_17)
target_compile_options(cloudleaf-clipboard-owner PRIVATE -Wall -Wextra -Werror)
target_include_directories(cloudleaf-clipboard-owner PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
target_link_libraries(cloudleaf-clipboard-owner PRIVATE X11::X11 PkgConfig::WAYLAND)

add_executable(cloudleaf-clipboard-replay clipboard_replay.cpp clipboard.cpp)
target_compile_features(cloudleaf-clipboard-replay PRIVATE cxx_std_17)
target_compile_options(cloudleaf-clipboard-replay PRIVATE -Wall -Wextra -Werror)
