# Only for the test, before sway in NixOS: what libseat asks, one by one
exec 2>&1; echo "--- the seat"; id; s=$XDG_SESSION_ID; env | grep -E '^(XDG_S|DBUS|LIBSEAT)'
echo "AT_SECURE: $(od -An -v -t u8 -w16 /proc/self/auxv | awk '$1 == 23 {print $2}'); SELinux: $(tr -d '\0' < /proc/self/attr/current), sway: $(ls -Z $(readlink -f $(command -v sway)))"
ls -la /run/outside /run/systemd/sessions /run/systemd/seats; echo "session $s:"; cat /run/systemd/sessions/$s; echo "seat0:"; cat /run/systemd/seats/seat0
l() { busctl --system --timeout=5 "$@"; }; m=org.freedesktop.login1; o=/org/freedesktop/login1
l call $m $o $m.Manager GetSession s "$s"; l call $m $o $m.Manager GetSeat s seat0
p=$(l call $m $o $m.Manager GetSession s "$s" | cut -d'"' -f2); for i in Active State Type Class Scope Leader; do echo "$i: $(l get-property $m "$p" $m.Session $i)"; done
echo "TakeControl:"; l call $m "$p" $m.Session TakeControl b false && echo yes
echo "the bus:"; l --no-legend list | cut -c1-60
ls -la /dev/dri /sys/class/drm/ /dev/input; ls /run/udev /run/udev/data | head -20; grep -E ' /(sys|dev|run)' /proc/self/mountinfo | cut -d' ' -f4-20
echo "--- the seat, end"
