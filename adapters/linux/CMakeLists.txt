cmake_minimum_required(VERSION 3.21)
project(cloudleaf_fcitx5 LANGUAGES CXX)

find_package(Fcitx5Core 5.1.7 REQUIRED)
find_package(Threads REQUIRED)
if(NOT EXISTS "${CLOUDLEAF_NATIVE_STATIC}")
    message(FATAL_ERROR "Build cloudleaf-native-core with Cargo first and set CLOUDLEAF_NATIVE_STATIC")
endif()

add_library(cloudleaf-fcitx5 SHARED cloudleaf.cpp)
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
