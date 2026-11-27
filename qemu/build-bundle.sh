#!/bin/sh
# Build the ARM64 measurement tools inside the Noctum worker VM.
# Each source archive has a fixed SHA-256 below.

set -eu

ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
SRC="${NOCTUM_QEMU_SOURCE_DIR:-$ROOT/qemu/src}"
OUT="$ROOT/qemu/out"
STAGE="$OUT/stage"
BUNDLE_ID="qemu-9.2.0-timer1-linux-6.12.10-ram-insn-v4"
GUEST_CROSS_COMPILE="${GUEST_CROSS_COMPILE:-}"
GUEST_ARCH=aarch64
KERNEL_ARCH=arm64
BUSYBOX_ARCH=arm64
KERNEL_IMAGE=arch/arm64/boot/Image
FRAGMENT=kernel-arm64.fragment
BUNDLE_ID="$BUNDLE_ID-aarch64"
QEMU_BINARY="qemu-system-$GUEST_ARCH"


QEMU_TAR="qemu-9.2.0.tar.xz"
QEMU_URL="https://download.qemu.org/qemu-9.2.0.tar.xz"
QEMU_SHA="f859f0bc65e1f533d040bbe8c92bcfecee5af2c921a6687c652fb44d089bd894"

KERNEL_TAR="linux-6.12.10.tar.xz"
KERNEL_URL="https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.10.tar.xz"
KERNEL_SHA="4a516e5ed748537a73cb42ec47fbbeb6df8b1298e8892c29c0e91de79095b297"

BUSYBOX_TAR="busybox-1.36.1.tar.bz2"
BUSYBOX_URL="https://busybox.net/downloads/busybox-1.36.1.tar.bz2"
BUSYBOX_SHA="b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314"

need() {
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "missing tool: $1" >&2
        exit 1
    fi
}

fetch() {
    url=$1
    dest=$2
    sha=$3
    if [ -f "$dest" ]; then
        got=$(sha256sum "$dest" | awk '{print $1}')
        if [ "$got" = "$sha" ]; then
            return
        fi
        rm -f "$dest"
    fi
    curl -fL --retry 3 -o "$dest.partial" "$url"
    got=$(sha256sum "$dest.partial" | awk '{print $1}')
    if [ "$got" != "$sha" ]; then
        echo "checksum mismatch for $dest" >&2
        echo "expected $sha" >&2
        echo "got      $got" >&2
        rm -f "$dest.partial"
        exit 1
    fi
    mv "$dest.partial" "$dest"
}

need curl
need sha256sum
need tar
need make
need gcc
need pkg-config
need python3
need ninja
need cpio
need gzip
need find
need flex
need bison
need bc
need patch

jobs=$(nproc 2>/dev/null || echo 2)
avail_kb=$(awk '/MemAvailable/ {print $2}' /proc/meminfo 2>/dev/null || echo 0)
if [ "${avail_kb:-0}" -gt 0 ] && [ "$avail_kb" -lt 8000000 ] && [ "$jobs" -gt 2 ]; then
    jobs=2
fi
echo "building with $jobs jobs"

mkdir -p "$SRC" "$STAGE"

fetch "$QEMU_URL" "$SRC/$QEMU_TAR" "$QEMU_SHA"
fetch "$KERNEL_URL" "$SRC/$KERNEL_TAR" "$KERNEL_SHA"
fetch "$BUSYBOX_URL" "$SRC/$BUSYBOX_TAR" "$BUSYBOX_SHA"

if [ ! -d "$SRC/qemu-9.2.0" ]; then
    tar -C "$SRC" -xf "$SRC/$QEMU_TAR"
fi
python3 - "$SRC/qemu-9.2.0/util/qemu-timer.c" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
source = path.read_text()
old = '''    /* Interrupt execution to force deadline recalculation.  */
    if (icount_enabled() && timer_list->clock->type == QEMU_CLOCK_VIRTUAL) {
        icount_start_warp_timer();
    }
'''
if old in source:
    assert source.count(old) == 1
    path.write_text(source.replace(old, ''))
elif 'icount_start_warp_timer();' in source:
    raise SystemExit('QEMU timer source does not match the pinned change')
PY
kernel_key=$(sha256sum "$ROOT/qemu/patches/kernel-deterministic.patch" "$ROOT/qemu/$FRAGMENT" "$ROOT/qemu/build-bundle.sh" | sha256sum | cut -d ' ' -f 1)
KERNEL_SRC="$SRC/linux-6.12.10-$kernel_key"
if [ ! -f "$KERNEL_SRC/.noctum-source-ready" ]; then
    rm -rf "$KERNEL_SRC"
    mkdir -p "$KERNEL_SRC"
    tar -C "$KERNEL_SRC" --strip-components=1 -xf "$SRC/$KERNEL_TAR"
    patch --batch --fuzz=0 -p1 -d "$KERNEL_SRC" < "$ROOT/qemu/patches/kernel-deterministic.patch"
    touch "$KERNEL_SRC/.noctum-source-ready"
fi
if [ ! -d "$SRC/busybox-1.36.1" ]; then
    tar -C "$SRC" -xf "$SRC/$BUSYBOX_TAR"
fi

echo "compiling noctum_profile.so"
gcc -shared -fPIC -fvisibility=hidden -O2 -Wall -Wextra \
    -I"$SRC/qemu-9.2.0/include/qemu" \
    $(pkg-config --cflags glib-2.0) \
    -o "$STAGE/noctum_profile.so" \
    "$ROOT/qemu/plugin/noctum_profile.c" \
    $(pkg-config --libs glib-2.0)

if [ ! -x "$SRC/qemu-9.2.0/build/$QEMU_BINARY" ]; then
    echo "configuring and building qemu"
    (
        cd "$SRC/qemu-9.2.0"
        ./configure \
            --target-list="$GUEST_ARCH-softmmu" \
            --enable-plugins \
            --enable-virtfs \
            --disable-werror \
            --disable-docs \
            --disable-gtk \
            --disable-sdl \
            --disable-vnc \
            --disable-curses \
            --disable-brlapi \
            --disable-curl \
            --disable-gnutls \
            --disable-nettle \
            --disable-gcrypt \
            --disable-libssh \
            --disable-opengl \
            --disable-virglrenderer \
            --disable-capstone \
            --disable-kvm
    )
fi
(cd "$SRC/qemu-9.2.0" && make -j"$jobs")

cp "$SRC/qemu-9.2.0/build/$QEMU_BINARY" "$STAGE/$QEMU_BINARY"
cp "$SRC/qemu-9.2.0/build/qemu-img" "$STAGE/qemu-img"
chmod +x "$STAGE/$QEMU_BINARY" "$STAGE/qemu-img"
rm -rf "$STAGE/pc-bios"
mkdir -p "$STAGE/pc-bios"
find "$SRC/qemu-9.2.0/pc-bios" -type f \
    \( -name '*.bin' -o -name '*.rom' -o -name '*.img' -o -name '*.ndrv' \) \
    -exec cp {} "$STAGE/pc-bios/" \;
if [ ! -f "$STAGE/pc-bios/bios-256k.bin" ]; then
    echo "pc-bios/bios-256k.bin is missing" >&2
    exit 1
fi

if [ ! -f "$KERNEL_SRC/$KERNEL_IMAGE" ]; then
    echo "configuring and building the kernel"
    (
        cd "$KERNEL_SRC"
        make ARCH="$KERNEL_ARCH" CROSS_COMPILE="$GUEST_CROSS_COMPILE" tinyconfig
        ./scripts/kconfig/merge_config.sh -m .config "$ROOT/qemu/$FRAGMENT"
        make ARCH="$KERNEL_ARCH" CROSS_COMPILE="$GUEST_CROSS_COMPILE" olddefconfig
        for opt in \
            CONFIG_64BIT \
            CONFIG_FUTEX \
            CONFIG_NOCTUM_DETERMINISTIC \
            CONFIG_BLK_DEV_INITRD \
            CONFIG_RD_GZIP \
            CONFIG_BINFMT_ELF \
            CONFIG_BINFMT_SCRIPT \
            CONFIG_PROC_FS \
            CONFIG_SYSFS \
            CONFIG_SHMEM \
            CONFIG_TMPFS \
            CONFIG_DEVTMPFS \
            CONFIG_PCI \
            CONFIG_VIRTIO_PCI \
            CONFIG_VIRTIO_BLK \
            CONFIG_NET_9P \
            CONFIG_NET_9P_VIRTIO \
            CONFIG_9P_FS \
            CONFIG_VIRTIO_PCI
        do
            if ! grep -q "^${opt}=y$" .config; then
                echo "kernel config missing $opt" >&2
                grep "$opt" .config || true
                exit 1
            fi
        done
        for opt in CONFIG_RANDOMIZE_BASE CONFIG_RANDOMIZE_KSTACK_OFFSET CONFIG_SLAB_FREELIST_RANDOM CONFIG_SHUFFLE_PAGE_ALLOCATOR; do
            if grep -q "^${opt}=y$" .config; then
                echo "kernel config must disable $opt" >&2
                exit 1
            fi
        done
        export KBUILD_BUILD_TIMESTAMP='2000-01-01 00:00:00 UTC'
        export KBUILD_BUILD_USER=noctum
        export KBUILD_BUILD_HOST=noctum
        export KBUILD_BUILD_VERSION=1
        make ARCH="$KERNEL_ARCH" CROSS_COMPILE="$GUEST_CROSS_COMPILE" -j"$jobs" "${KERNEL_IMAGE##*/}"
    )
fi
cp "$KERNEL_SRC/$KERNEL_IMAGE" "$STAGE/vmlinuz"
cp "$KERNEL_SRC/.config" "$STAGE/kernel.config"
cp "$ROOT/qemu/patches/kernel-deterministic.patch" "$STAGE/kernel.patch"

"${GUEST_CROSS_COMPILE}gcc" -std=c11 -static -O2 -Wall -Wextra -o "$OUT/runner" "$ROOT/qemu/runner/runner.c"

BB="$SRC/busybox-1.36.1"
if [ ! -x "$BB/busybox" ]; then
    echo "building busybox"
    (
        cd "$BB"
        # allnoconfig's second pass forces every bool back to n, so a seeded
        # KCONFIG_ALLCONFIG does not survive. Merge the fragment afterwards.
        make ARCH="$BUSYBOX_ARCH" CROSS_COMPILE="$GUEST_CROSS_COMPILE" allnoconfig
        awk '
            NR == FNR {
                if ($0 ~ /^CONFIG_[A-Za-z0-9_]+=/ || $0 ~ /^# CONFIG_[A-Za-z0-9_]+ is not set$/) {
                    key = $0
                    sub(/^# /, "", key)
                    sub(/[= ].*/, "", key)
                    force[key] = $0
                }
                next
            }
            {
                key = $0
                sub(/^# /, "", key)
                sub(/[= ].*/, "", key)
                if (key in force) next
                print
            }
            END {
                for (k in force) print force[k]
            }
        ' "$ROOT/qemu/busybox.fragment" .config > .config.merged
        mv .config.merged .config
        yes '' | make ARCH="$BUSYBOX_ARCH" CROSS_COMPILE="$GUEST_CROSS_COMPILE" oldconfig >/dev/null
        for opt in CONFIG_STATIC CONFIG_BUSYBOX CONFIG_SH_IS_ASH CONFIG_ASH CONFIG_MOUNT CONFIG_POWEROFF; do
            if ! grep -q "^${opt}=y$" .config; then
                echo "busybox config missing $opt" >&2
                grep "$opt" .config || true
                exit 1
            fi
        done
        make ARCH="$BUSYBOX_ARCH" CROSS_COMPILE="$GUEST_CROSS_COMPILE" -j"$jobs"
    )
fi
applets="$("$BB/busybox" --list)"
for cmd in sh mount umount mkdir echo cat poweroff; do
    if ! printf '%s\n' "$applets" | grep -qx "$cmd"; then
        echo "busybox is missing applet $cmd" >&2
        printf '%s\n' "$applets" >&2
        exit 1
    fi
done

ROOTFS="$OUT/rootfs"
rm -rf "$ROOTFS"
mkdir -p "$ROOTFS/bin" "$ROOTFS/proc" "$ROOTFS/sys" "$ROOTFS/tmp" "$ROOTFS/dev" "$ROOTFS/work" "$ROOTFS/scratch"
cp "$BB/busybox" "$ROOTFS/bin/busybox"
for cmd in sh mount umount mkdir echo cat ls poweroff reboot sleep mknod; do
    ln -sf busybox "$ROOTFS/bin/$cmd"
done
cp "$OUT/runner" "$ROOTFS/bin/runner"
cp "$ROOT/qemu/init/init" "$ROOTFS/init"
chmod +x "$ROOTFS/init" "$ROOTFS/bin/runner" "$ROOTFS/bin/busybox"
mknod -m 622 "$ROOTFS/dev/console" c 5 1 || echo "mknod console skipped" >&2
mknod -m 666 "$ROOTFS/dev/null" c 1 3 || echo "mknod null skipped" >&2

(
    cd "$ROOTFS"
    find . -print0 | cpio --null -ov --format=newc | gzip -9 > "$STAGE/initramfs.cpio.gz"
)
if [ ! -s "$STAGE/initramfs.cpio.gz" ]; then
    echo "initramfs is empty" >&2
    exit 1
fi

(
    cd "$STAGE"
    printf '%s\n' "$GUEST_ARCH" > ARCH
    printf '%s\n' 'ram-insn-v4' > MEASUREMENT_VERSION
    sha256sum ARCH MEASUREMENT_VERSION "$QEMU_BINARY" qemu-img noctum_profile.so vmlinuz kernel.config kernel.patch initramfs.cpio.gz > MANIFEST
    find pc-bios -type f | sort | xargs sha256sum >> MANIFEST
    tar -czf "$OUT/noctum-qemu-$BUNDLE_ID.tar.gz" \
        ARCH MEASUREMENT_VERSION "$QEMU_BINARY" qemu-img noctum_profile.so vmlinuz kernel.config kernel.patch initramfs.cpio.gz pc-bios MANIFEST
)

echo "bundle $OUT/noctum-qemu-$BUNDLE_ID.tar.gz"
sha256sum "$OUT/noctum-qemu-$BUNDLE_ID.tar.gz"
