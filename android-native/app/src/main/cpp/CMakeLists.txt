cmake_minimum_required(VERSION 3.22)
project(mesh_speech LANGUAGES C CXX)

# CPU only, baseline ARM64. No native host tuning, dynamically loaded
# backends, examples, downloads or additional OpenMP runtime.
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
set(GGML_CPU_ARM_ARCH armv8-a CACHE STRING "" FORCE)
set(GGML_OPENMP OFF CACHE BOOL "" FORCE)
set(GGML_BACKEND_DL OFF CACHE BOOL "" FORCE)
set(GGML_BLAS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_IS_DEV OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_SERVER OFF CACHE BOOL "" FORCE)
set(WHISPER_CURL OFF CACHE BOOL "" FORCE)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set_property(GLOBAL PROPERTY JOB_POOLS speech_compile=2)
set(CMAKE_JOB_POOL_COMPILE speech_compile)

# Keep the bounded inference deadline meaningful in a debug APK.
add_compile_options(-O2 -fvisibility=hidden)
add_subdirectory("${WHISPER_ROOT}" whisper EXCLUDE_FROM_ALL)
add_library(mesh_speech SHARED speech.cpp)
target_compile_features(mesh_speech PRIVATE cxx_std_17)
target_compile_options(mesh_speech PRIVATE -Wall -Wextra -Werror)
target_link_options(mesh_speech PRIVATE "-Wl,--exclude-libs,ALL")
target_link_libraries(mesh_speech PRIVATE whisper android log)
