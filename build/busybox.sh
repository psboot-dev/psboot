#!/bin/bash
# Static busybox, the programs of psboot's shell and scripts, from BusyBox's repository at build/versions' commit, with
# musl-gcc (Debian and Ubuntu: musl-tools) and Linux's headers: its defaults without what a boot loader's shell has no
# use for (OFF below).
# Usage: build/busybox.sh <out>
#   PSBOOT_SOURCES=<dir: build/sources.sh's downloads, no network>, PSBOOT_JOBS=<make jobs, default nproc>
set -euo pipefail

read -r _ REV _ < <(grep "^busybox " "$(dirname "$0")/versions")
OUT="$(realpath -m "$1")"
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
mkdir -p "$OUT" "$W/src" "$W/include"
if [ -n "${PSBOOT_SOURCES:-}" ]; then
    tar -xzf "$PSBOOT_SOURCES/busybox-$REV.tar.gz" -C "$W/src" --strip-components=1
else
    git -C "$W/src" init -q
    git -C "$W/src" fetch -q --depth 1 https://github.com/vda-linux/busybox_mirror "$REV"
    git -C "$W/src" checkout -q FETCH_HEAD
fi
# Servers and mail; services, logs and an init's own; accounts; packages; consoles and fonts; flash, buses and old
# devices; network setup psboot does itself, or rare; a second shell and editors. tc does not build with new headers, and the small modprobe takes
# one module and no alias.
OFF="HTTPD FTPD TELNETD TFTPD UDHCPD UDHCPC UDHCPC6 DNSD INETD TCPSVD UDPSVD FAKEIDENTD NTPD DHCPRELAY DUMPLEASES
    SSL_SERVER LPD LPR LPQ SENDMAIL POPMAILDIR REFORMIME MAKEMIME
    SYSLOGD KLOGD LOGREAD LOGGER CROND CRONTAB RUNSV RUNSVDIR SV SVC SVOK SVLOGD CHPST SETUIDGID ENVUIDGID ENVDIR
    SOFTLIMIT INIT LINUXRC BOOTCHARTD START_STOP_DAEMON RUN_PARTS RUN_INIT ACPID MDEV UEVENT MAKEDEVS WATCHDOG
    ADDUSER ADDGROUP DELUSER DELGROUP CHPASSWD PASSWD LOGIN GETTY SU SULOGIN VLOCK CRYPTPW MKPASSWD MESG WALL
    DPKG DPKG_DEB RPM RPM2CPIO AR
    SETFONT LOADFONT LOADKMAP DUMPKMAP SHOWKEY FGCONSOLE OPENVT DEALLOCVT CHVT KBD_MODE SETKEYCODES SETCONSOLE
    SETLOGCONS CONSPY FBSPLASH
    I2CGET I2CSET I2CDUMP I2CDETECT I2CTRANSFER FLASHCP FLASH_LOCK FLASH_UNLOCK FLASH_ERASEALL UBIATTACH UBIDETACH
    UBIMKVOL UBIRMVOL UBIRSVOL UBIUPDATEVOL UBIRENAME NANDWRITE NANDDUMP MT RAIDAUTORUN SETSERIAL RX MICROCOM
    READPROFILE BEEP DEVFSD FDFORMAT FDFLUSH READAHEAD
    IFUP IFDOWN IFPLUGD ZCIP ETHER_WAKE SLATTACH PSCAN BRCTL VCONFIG IFENSLAVE TUNCTL NAMEIF TC WHOIS NBDCLIENT
    FTPGET FTPPUT TFTP
    HUSH SHELL_HUSH ED DC BC MAN SCRIPT SCRIPTREPLAY CHAT MKFS_MINIX MKFS_REISER FSCK_MINIX UUENCODE UUDECODE TS
    MIM MODPROBE_SMALL"
# The other modprobe's.
ON="FEATURE_MODUTILS_ALIAS FEATURE_MODUTILS_SYMBOLS FEATURE_MODPROBE_BLACKLIST"
# Linux's headers, which musl has none of: after its own.
multiarch=/usr/include/$(gcc -print-multiarch)
for h in linux mtd asm asm-generic; do
    if [ -e "$multiarch/$h" ]; then ln -s "$multiarch/$h" "$W/include/"; else ln -s "/usr/include/$h" "$W/include/"; fi
done
# No build time in it.
export KCONFIG_NOTIMESTAMP=1
cd "$W/src"
said() { tail -30 "$W/make.log"; exit 1; }
{
    make defconfig
    for c in $OFF; do sed -i "s/^CONFIG_$c=y$/# CONFIG_$c is not set/" .config; done
    for c in STATIC $ON; do sed -i "s/^# CONFIG_$c is not set$/CONFIG_$c=y/" .config; done
    # The options of those that are on.
    make oldconfig < <(yes '')
} > "$W/make.log" 2>&1 || said
# An update that drops or renames an option, or turns one back, fails here.
lost=
for c in $OFF; do grep -qx "# CONFIG_$c is not set" .config || lost+=" $c"; done
for c in STATIC $ON; do grep -qx "CONFIG_$c=y" .config || lost+=" $c=y"; done
[ -z "$lost" ] || { echo "build/busybox.sh's options that are not so in busybox's .config:$lost" >&2; exit 1; }
make -j"${PSBOOT_JOBS:-$(nproc)}" CC="musl-gcc -idirafter $W/include" > "$W/make.log" 2>&1 || said
cp busybox "$OUT/"
# For build/licenses.sh.
echo "https://github.com/vda-linux/busybox_mirror/tree/$REV, configured by build/busybox.sh" > "$OUT/busybox.source"
ls -l "$OUT"
