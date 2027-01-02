# In the emulated machine: what the host for a Mac came up with
ok() { local w=$1; shift; if eval "$*"; then echo "PASS: $w"; else echo "FAIL: $w"; fi; }
for i in $(seq 120); do systemctl is-active -q greetd && ! systemctl list-jobs --no-legend | grep -v ' t.service' | grep -q running && break; sleep 5; done
echo "up $(cut -d' ' -f1 /proc/uptime) s"; uname -r; cat /proc/cmdline; findmnt -no SOURCE,OPTIONS /; cat /proc/sys/kernel/tainted
ok "Aurora's kernel" '[[ $(uname -r) = *aurora* ]]'
ok "16K pages" '[ $(getconf PAGESIZE) = 16384 ]'
ok "the root is the subvolume" 'findmnt -no OPTIONS / | grep -q subvol=/nixos'
ok "the ESP of the device tree is there" '[ -n "$(tr -d "\0" < /proc/device-tree/chosen/asahi,efi-system-partition)" ]'
ok "the firmware of the ESP is handed over" '[ "$(cat /run/aurora-firmware/vendorfw/test.fw)" = firmware ]'
ok "SELinux is on, and permissive" '[ $(getenforce) = Permissive ] && cat /sys/kernel/security/lsm && grep -q selinux /sys/kernel/security/lsm'; sestatus; ps -eo context:70,comm | grep -v kernel_t | sort | uniq -c | sort -rn | head -40; ls -Z /etc | head -5
ok "the login screen runs" 'systemctl is-active greetd'
ok "homed runs" 'systemctl is-active systemd-homed'
ok "root has no password, and a shell on tty9 by systemd.debug_shell" 'passwd -S root | grep -q "^root L" && [ "$(ps -o comm= -t tty9 | head -1)" ]'; passwd -S root; ps -t tty9
ok "Touch ID's parts are there" 'modinfo -F filename apple_sep && systemctl cat aurora-sep.service > /dev/null && systemctl start fprintd'; fprintd-list root
export NEWPASSWORD=Korvid-71-lamprey-oak PASSWORD=Korvid-71-lamprey-oak; time timeout 500 bash /etc/nixos/home.sh alice 3G 2>&1 | tr '\r' '\n' | tail -25
homectl activate alice; h=/home/alice.host/home; ls -la $h $h/Documents; stat -c '%U %a %n' $h $h/Documents/a
ok "her files are in the new home, hers, without the caches" '[ "$(cat /home/alice/Documents/a)" = hello ] && [ $(stat -c %U $h/Documents/a) = alice ] && [ ! -e $h/.cache/b ] && [ ! -e $h/.local/share/containers ]'
homectl deactivate alice; homectl inspect alice --no-pager | head -40; ls -la /home
ls -l /dev/dri; journalctl -b -u greetd --no-pager | tail -30; du -sh --apparent-size /nix/store; btrfs filesystem usage / | head -9
systemctl --failed --no-legend --plain; systemctl list-jobs --no-pager; podman ps -a; for u in $(systemctl --failed --no-legend --plain | cut -d' ' -f1); do systemctl status --no-pager -n 15 $u; done; journalctl -b -p warning --no-pager | tail -60
echo "--- denials"; journalctl -b -k --no-pager | grep -o "avc: .*" | sed 's/pid=[0-9]*//; s/ino=[0-9]*//; s/audit([^)]*)//' | sort | uniq -c | sort -rn | head -40; ausearch -m avc -ts boot 2>/dev/null | grep -o "comm=.*" | sed 's/ino=[0-9]*//' | sort | uniq -c | sort -rn | head -40
echo "all done"; sync; systemctl poweroff
