# p/iso.sh ADDRESS or DIRECTORY/ PATTERN: what is in an ISO, is it a whole system?
set -u; u=$1; [ -n "${2:-}" ] && { n=$(curl -sSfL "$1" | grep -oE "href=\"[^\"]*$2\"" | cut -d'"' -f2 | sed 's|.*/||' | sort -V | tail -1); u=$1$n; }
case $u in pop) u=$(curl -sSf https://api.pop-os.org/builds/24.04/intel | jq -r .url);; manjaro) u=$(curl -sSfL https://manjaro.org/products/download/x86 | grep -oE 'https://download.manjaro.org/kde/[^"]*[0-9].iso' | head -1);; esac
echo "ISO $u"; time curl -sSfL -o /mnt/x.iso "$u" || { echo "FAIL: download"; exit 1; }
ls -lh /mnt/x.iso; file /mnt/x.iso; mkdir -p /i /s /r; mount -o loop,ro /mnt/x.iso /i || exit 1; ls -a /i; cat /i/.disk/info /i/.treeinfo 2>/dev/null | head -20
find /i -type f -size +30M -printf '%s %P\n' | sort -rn | head -40
about() {
    echo "--- system in $2"; (. $1/etc/os-release; echo "$PRETTY_NAME | $ID | ${ID_LIKE:-}"); du -shx $1; ls $1
    echo "wayland: $(ls $1/usr/share/wayland-sessions 2>&1 | tr '\n' ' ') x11: $(ls $1/usr/share/xsessions 2>&1 | tr '\n' ' ')"
    echo "repositories: $(ls $1/etc/apt/sources.list.d $1/etc/yum.repos.d $1/etc/zypp/repos.d 2>/dev/null | tr '\n' ' ') $(grep -hs '^deb ' $1/etc/apt/sources.list | head -5) $(grep -s '^\[' $1/etc/pacman.conf | tr '\n' ' ')"
    echo "users: $(awk -F: '$3>=1000' $1/etc/passwd | tr '\n' ' ') home: $(ls $1/home)"; echo "installer: $(ls $1/usr/share/applications | grep -iE 'install|calamares|ubiquity|anaconda|liveinst|welcome' | tr '\n' ' ')"
    echo "systemd: $(ls $1/usr/lib/systemd/systemd $1/usr/lib/systemd/systemd-homed $1/usr/bin/foot $1/usr/bin/cage 2>/dev/null | tr '\n' ' ') pam: $(ls $1/usr/lib/security $1/usr/lib64/security $1/usr/lib/x86_64-linux-gnu/security 2>/dev/null | grep -cE 'pam_(systemd|unix)')"
}
find /i -type f -size +3M \( -name '*.squashfs' -o -name '*.sfs' -o -name '*.erofs' -o -name '*.img' \) | sort | while read -r f; do
    k=$(file -b "$f" | cut -c1-60); case $k in *quashfs*|*EROFS*|*rofs*) ;; *) echo "($f: $k)"; continue;; esac
    mount -o loop,ro "$f" /s || { echo "no mount: $f $k"; continue; }
    if [ -e /s/etc/os-release ] || [ -L /s/etc/os-release ]; then about /s "${f#/i} ($k)"
    elif n=$(find /s -maxdepth 3 -name '*.img' | head -1) && [ -n "$n" ]; then mount -o loop,ro "$n" /r && about /r "${f#/i} / ${n#/s}"; umount /r
    else echo "--- a layer: ${f#/i}: $(ls /s | tr '\n' ' ')"; fi; umount /s
done; echo PASS: read
