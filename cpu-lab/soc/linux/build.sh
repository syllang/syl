#!/usr/bin/env bash
# Run in an output directory. Never modifies the source checkout.
set -eu -o pipefail
src=$(cd "$(dirname "$0")" && pwd)
[[ "$PWD" != "$src" ]] || exit 2
export LC_ALL=C TZ=UTC ARCH=riscv LLVM=1 KBUILD_BUILD_USER=syl KBUILD_BUILD_HOST=rv
export KBUILD_BUILD_VERSION=1 KBUILD_BUILD_TIMESTAMP='Thu May 2 14:47:06 UTC 2024'
ver=linux-6.6.30
sha=b66a5b863b0f8669448b74ca83bd641a856f164b29956e539bbcb5fdeeab9cc6
if [[ ${1:-} != --payload-only ]]; then
    [[ -f $ver.tar.xz ]] || curl -fSL "https://cdn.kernel.org/pub/linux/kernel/v6.x/$ver.tar.xz" -o "$ver.tar.xz"
    echo "$sha  $ver.tar.xz" | sha256sum -c -
    mkdir "$ver"
    tar xf "$ver.tar.xz"
    (
        cd "$ver"
        make -j2 tinyconfig
        scripts/config -e NONPORTABLE -d EFI -d RISCV_ISA_C -e RISCV_SBI_V01 \
            -e RISCV_ISA_FALLBACK -e TTY -e HVC_RISCV_SBI -e PRINTK -e BINFMT_ELF \
            -e BLK_DEV_INITRD -e FUTEX -e POSIX_TIMERS -e KALLSYMS
        make olddefconfig
        grep -qx '# CONFIG_RISCV_ISA_C is not set' .config
        make -j2 Image
    )
fi
cp "$ver/arch/riscv/boot/Image" .
cp "$ver/.config" kernel.config
cc=(clang -fuse-ld=lld --target=riscv64-unknown-elf -march=rv64ima_zicsr_zifencei -mabi=lp64
    -nostdlib -ffreestanding -mno-relax -Wl,--build-id=none -Wl,-s)
"${cc[@]}" -Wl,-Ttext=0x80000000 -o firmware.elf "$src/firmware.S"
llvm-objcopy -O binary firmware.elf firmware.bin
"${cc[@]}" -Os -o init "$src/init.c"
cat > rootfs.list <<'ROOTFS'
dir /dev 755 0 0
nod /dev/console 600 0 0 c 5 1
file /init init 755 0 0
ROOTFS
touch -d "@0" init
"$ver/usr/gen_init_cpio" -t 0 rootfs.list > rootfs.cpio
end=$(printf '0x%x' $((0x82000000 + $(stat -c%s rootfs.cpio))))
sed "s/INITRD_END/$end/" "$src/board.dts" | "$ver/scripts/dtc/dtc" -o board.dtb
sha256sum firmware.bin board.dtb Image kernel.config rootfs.cpio init > SHA256SUMS
cat SHA256SUMS
sha256sum -c "$src/SHA256SUMS"
