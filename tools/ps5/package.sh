#!/usr/bin/env bash
# Package a linked Rust PS5 PIE ELF into a signed FSELF title folder PPSA98777/ + zip.
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
vk=${PS5_VULKAN:-$HOME/ps5-dev/PS5_Vulkan}
sdk_root=${PS5_PAYLOAD_SDK:-$vk/.deps/native/ps5-payload-sdk}
tool=${PS5_NATIVE_TOOL:-$vk/build/runtime-shim/ps5-native-tool}
if [[ ! -x $tool && -x $vk/build/host/ps5-native-tool ]]; then
    tool=$vk/build/host/ps5-native-tool
fi
elf=${1:?usage: package.sh <pie-elf> [out-dir]}
out_root=${2:-$here/dist}
work=${PS5_LINK_WORK:-$here/.work}
title_id=PPSA98777
app=$out_root/$title_id
module_sdk=0x02000009
companion_sdk=0x08050001
fself_magic=0x1D3D154F

for f in "$elf" "$tool" "$work/stubs/libSceAgc.so" "$here/sce_sys/param.json"; do
    [[ -e $f ]] || { echo "missing required file: $f" >&2; exit 2; }
done

mkdir -p "$app/sce_sys" "$app/sce_module"
cp "$here/sce_sys/param.json" "$app/sce_sys/param.json"
for asset in icon0.dds pic0.dds pic1.dds; do
    if [[ -f $here/sce_sys/$asset ]]; then
        cp "$here/sce_sys/$asset" "$app/sce_sys/$asset"
    elif [[ -f $vk/sce_sys/$asset ]]; then
        cp "$vk/sce_sys/$asset" "$app/sce_sys/$asset"
    fi
done

"$tool" link --in "$elf" --out "$work/eboot.elf" \
    --stub-dir "$sdk_root/target/lib" \
    --stub "$work/stubs/libSceAgc.so" \
    --stub "$work/stubs/libSceAgcDriver.so" \
    --stub "$work/stubs/libSceMouse.so" \
    --module-sdk "$module_sdk" \
    --companion-sdk "$companion_sdk" \
    --file-name eboot.elf

"$tool" self --sign --in "$work/eboot.elf" --out "$app/eboot.bin" --magic "$fself_magic"

readelf_bin=$(command -v llvm-readelf || command -v llvm-readelf-18 || command -v readelf)
"$readelf_bin" -r --wide "$elf" |
    awk '$3 == "R_X86_64_GLOB_DAT" || $3 == "R_X86_64_JUMP_SLOT" { print $1, $5 }' \
    > "$app/imports.txt"

[[ -f $vk/runtime/libc.prx ]] || bash "$vk/tools/rebuild-libc.sh"
cp "$vk/runtime/libc.prx" "$app/sce_module/libc.prx"

"$tool" self --inspect --file "$app/eboot.bin" | head -n 12

(cd "$out_root" && rm -f "${title_id}.zip" && python3 - "$title_id" <<'PY'
import os, sys, zipfile
title = sys.argv[1]
with zipfile.ZipFile(f"{title}.zip", "w", zipfile.ZIP_DEFLATED) as z:
    for root, _, files in os.walk(title):
        for f in sorted(files):
            path = os.path.join(root, f)
            z.write(path, path.replace(os.sep, "/"))
PY
)

printf 'title: %s (%s bytes)\n' "$app/eboot.bin" "$(stat -c %s "$app/eboot.bin")"
printf 'zip:   %s\n' "$out_root/${title_id}.zip"
