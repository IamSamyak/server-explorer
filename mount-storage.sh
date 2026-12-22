#!/usr/bin/env bash
set -euo pipefail

device=/dev/sdb
mountpoint=/mnt/server-storage

if findmnt --target "$mountpoint" >/dev/null 2>&1; then
    echo "$mountpoint is already mounted; refusing to format $device."
    exit 1
fi
if lsblk -nr -o MOUNTPOINT "$device" | grep -q '[^[:space:]]'; then
    echo "$device has a mounted child; refusing to format it."
    exit 1
fi

parted -s "$device" mklabel gpt
parted -s "$device" mkpart primary ext4 0% 100%
partprobe "$device"
udevadm settle
mkfs.ext4 -F -L server-storage "${device}1"

install -d -o ubuntu -g ubuntu -m 0750 "$mountpoint"
uuid=$(blkid -s UUID -o value "${device}1")
if ! grep -q "^UUID=${uuid}[[:space:]]" /etc/fstab; then
    printf 'UUID=%s %s ext4 defaults,nofail 0 2\n' "$uuid" "$mountpoint" >> /etc/fstab
fi
mount "$mountpoint"

findmnt --target "$mountpoint" --output TARGET,SOURCE,FSTYPE,OPTIONS
df -h "$mountpoint"
