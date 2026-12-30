#!/usr/bin/env bash
# Cargo linker for x86_64-ps5-freebsd: links a PS5 title PIE ELF with
# PS5_Vulkan's app_crt, RADV (libvulkan_radeon.ps5.a), and libps5platform.a.
set -euo pipefail

vk=${PS5_VULKAN:-$HOME/ps5-dev/PS5_Vulkan}
sdk_root=${PS5_PAYLOAD_SDK:-$vk/.deps/native/ps5-payload-sdk}
archive=${RADV_ARCHIVE:-$vk/.deps/native/radv-release/lib/libvulkan_radeon.ps5.a}
native=$vk/tooling/native
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
work=${PS5_LINK_WORK:-$here/.work}

mkdir -p "$work/obj" "$work/stubs"
cc() { PS5_PAYLOAD_SDK="$sdk_root" sh "$vk/tooling/prospero-clang18" "$@"; }

mapfile -t parsed < <(python3 - "$@" <<'PY'
import shlex, sys
args = []
for a in sys.argv[1:]:
    if a.startswith("@"):
        with open(a[1:]) as f:
            args += shlex.split(f.read())
    else:
        args.append(a)
out = None
inputs = []
i = 0
while i < len(args):
    a = args[i]
    if a == "-o":
        out = args[i + 1]; i += 2; continue
    if not a.startswith("-") and a.endswith((".o", ".rlib", ".a")):
        inputs.append(a)
    i += 1
print("OUT:" + out)
for x in inputs:
    print(x)
PY
)
out=${parsed[0]#OUT:}
inputs=("${parsed[@]:1}")

cc -std=c++20 -O2 -fno-exceptions -fno-rtti -c "$native/app_crt.cpp" -o "$work/obj/app_crt.o"
cc -std=c++20 -O2 -fno-exceptions -fno-rtti -c "$native/app_cpp_runtime.cpp" -o "$work/obj/app_cpp_runtime.o"
cc -std=c11 -O2 -fPIC -c "$here/ps5_rust_shims.c" -o "$work/obj/ps5_rust_shims.o"
cc -std=gnu11 -O2 -fPIC -c "$here/ps5_dns.c" -o "$work/obj/ps5_dns.o"
cc -std=gnu11 -O2 -fPIC -c "$here/ps5_early.c" -o "$work/obj/ps5_early.o"

stub() {
    local library=$1 source=$2
    cc -std=c11 -O2 -fPIC -c "$source" -o "$work/obj/${library}_stub.o"
    "$sdk_root/bin/prospero-lld" --shared -soname "${library}.prx" \
        -o "$work/stubs/${library}.so" "$work/obj/${library}_stub.o"
}
stub libSceAgc "$vk/vendor/ps5/sdk/stubs/agc_canary_link_stub.c"
stub libSceAgcDriver "$vk/vendor/ps5/sdk/stubs/agc_driver_canary_link_stub.c"
stub libSceMouse "$here/stubs/libSceMouse_stub.c"

# shellcheck source=/dev/null
source "$vk/tools/radv-link.sh"
radv_link_recipe "$vk" "$sdk_root" "$archive" || exit 2

# Replace libps5platform.a's stub getaddrinfo/freeaddrinfo (which always refuse
# DNS lookups) with our real sceNet + RFC 1035 UDP DNS resolver in ps5_dns.c.
filtered_radv_flags=()
for flag in "${radv_link_flags[@]}"; do
    case "$flag" in
        --defsym=getaddrinfo=*|--defsym=freeaddrinfo=*) ;;
        *) filtered_radv_flags+=("$flag") ;;
    esac
done
radv_link_flags=("${filtered_radv_flags[@]}")

radv_link_flags+=(--undefined-version
    "--wrap=ioctl"
    "--wrap=fcntl"
    "--defsym=getaddrinfo=rustudio_getaddrinfo"
    "--defsym=freeaddrinfo=rustudio_freeaddrinfo"
    "--defsym=stat@FBSD_1.0=rustudio_stat11"
    "--defsym=lstat@FBSD_1.0=rustudio_lstat11"
    "--defsym=fstat@FBSD_1.0=rustudio_fstat11"
    "--defsym=fstatat@FBSD_1.1=rustudio_fstatat11"
    "--defsym=readdir@FBSD_1.0=rustudio_readdir11"
    "--defsym=kevent@FBSD_1.0=rustudio_kevent11"
    "--defsym=fstatfs@FBSD_1.0=rustudio_fstatfs11"
    "--defsym=mknodat@FBSD_1.1=rustudio_mknodat11")

shims=(getrandom pthread_setname_np dl_iterate_phdr bcmp vkGetInstanceProcAddr __wrap_ioctl __wrap_fcntl
    pipe2 dup3 accept4 ppoll faccessat recvmmsg getpeereid killpg mkfifo setgid
    fork chroot setsid symlink symlinkat readlink readlinkat mkstemp tmpfile gai_strerror
    setpgid link linkat fchdir chown lchown fchown fchownat posix_spawn posix_spawnp
    posix_fadvise procctl getloadavg sethostname setdomainname
    rustudio_getaddrinfo rustudio_freeaddrinfo
    rustudio_stat11 rustudio_lstat11 rustudio_fstat11 rustudio_fstatat11 rustudio_readdir11
    rustudio_kevent11 rustudio_fstatfs11 rustudio_mknodat11)
{
    printf '{\n    local:\n'
    for name in "${shims[@]}"; do printf '        %s;\n' "$name"; done
    printf '};\n'
} > "$work/rust-shims-local.map"
radv_link_flags+=(--version-script "$work/rust-shims-local.map")

"$sdk_root/bin/prospero-lld" "${radv_linker_script[@]}" --error-limit=0 \
    --allow-multiple-definition \
    --eh-frame-hdr --no-dynamic-linker \
    -z nodynamic-undefined-weak "${radv_link_flags[@]}" \
    --version-script "$native/app-symbols.map" --exclude-libs=ALL \
    -e _start -o "$out" \
    "$work/obj/app_crt.o" "$work/obj/app_cpp_runtime.o" \
    "$work/obj/ps5_rust_shims.o" "$work/obj/ps5_dns.o" "$work/obj/ps5_early.o" \
    --start-group "${inputs[@]}" --end-group \
    "$work/stubs/libSceAgc.so" "$work/stubs/libSceAgcDriver.so" "$work/stubs/libSceMouse.so" \
    "${radv_link_inputs[@]}" \
    --as-needed "$sdk_root"/target/lib/*.so
