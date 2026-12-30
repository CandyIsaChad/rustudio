#!/usr/bin/env bash
# C++ cross-compiler wrapper for Cargo cc-rs crates (luau0-src) targeting PS5.
set -euo pipefail
vk=${PS5_VULKAN:-$HOME/ps5-dev/PS5_Vulkan}
sdk=${PS5_PAYLOAD_SDK:-$vk/.deps/native/ps5-payload-sdk}
clangxx_bin=${PS5_CLANGXX:-$(command -v clang++-18 || command -v clang++)}

args=()
for a in "$@"; do
    case "$a" in
        --target=*|-target) ;;
        x86_64-ps5-freebsd|x86_64-unknown-freebsd) ;;
        *) args+=("$a") ;;
    esac
done

exec "$clangxx_bin" \
    -target x86_64-sie-ps5 \
    -isysroot "$sdk" \
    -isystem "$sdk/target/include/c++/v1" \
    -isystem "$sdk/target/include" \
    -D__PROSPERO__ \
    -fno-stack-protector \
    -fno-plt \
    -femulated-tls \
    -fexceptions \
    -DLUA_USE_LONGJMP=1 \
    -fPIC \
    -march=znver2 \
    "${args[@]}"
