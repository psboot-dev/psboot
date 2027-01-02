# Sourced by guest.sh: locking and unlocking, with the passwords checked by the host's systemd-homed
hinted() { loginctl show-session "$(sess $1)" -p LockedHint --value; }
secret() { check "$1: no password in the journal" "! journalctl -b -o export --since '$t2' | grep -a -E 'wrong1|pass1'"; }
# tries <user>: how often homed was asked for a password; it refuses after 30 in a minute
tries() { homectl inspect $1 --json=pretty --no-pager | grep -E 'rateLimit|[aA]uthenticationCounter' | tr -s ' \t\n' ' '; }
# locked <user>: sway with swaylock, a terminal is open
locked() {
    t2=$(date '+%F %T'); echo "--- lock: $1"; in_ $1 'grep -r systemd_home /etc/pam.d; rpm -q systemd-pam swaylock; cat /etc/pam.d/swaylock; getent passwd $(id -u); ls /run/systemd/userdb'
    check "$1: no homed of its own runs in there" "! pgrep -u $1 -a 'systemd-home|systemd-userdb'"; echo "FACT: $1, homed before: $(tries $1)"
    loginctl lock-session "$(sess $1)"; sleep 4; check "$1: loginctl lock-session locks sway" "pgrep -u $1 -ax swaylock"
    pgrep -u $1 -x swaylock > /dev/null || { in_ $1 'swaymsg -s $XDG_RUNTIME_DIR/sway-ipc.*.sock exec "swaylock -f"'; sleep 3; }
    if pgrep -u $1 -x swaylock > /dev/null; then
        host shot $1-lock; host type wrong1; s=$SECONDS; host key ret; for i in $(seq 40); do journalctl -b -o cat --since "$t2" | grep -q 'pam_authenticate failed' && break; sleep 1; done
        host shot $1-lock-wrong; check "$1: a wrong password leaves it locked" "pgrep -u $1 -x swaylock"; echo "FACT: $1, homed after one wrong password, $((SECONDS - s)) s: $(tries $1)"; homectl inspect $1 --no-pager | grep -iE 'state|auth|try'
        homectl authenticate $1 < /dev/null; echo "FACT: $1, homed takes the right password then: exit $?"
        host type pass1; s=$SECONDS; host key ret; for i in $(seq 40); do pgrep -u $1 -x swaylock > /dev/null || break; sleep 1; done
        host shot $1-lock-right; check "$1: the right password unlocks" "! pgrep -u $1 -ax swaylock"; echo "$((SECONDS - s)) s"
    else echo "FAIL: $1: swaylock runs"; fi
    line 'cp /etc/os-release unlocked'; typed $1 unlocked; secret $1
    if pgrep -u $1 -x swaylock > /dev/null; then pkill -USR1 -u $1 -x swaylock; echo "opened by force"; fi # its own signal for unlocking
    journalctl -b --no-pager -o short-monotonic --since "$t2" | grep -vE 'audit' | grep -E 'swaylock|swayidle|pam_|homed|homework|avc: ' | cut -c1-230 | tail -50
}
# asked: GNOME opened a talk with GDM about the password, so there is a field for it
asked() { local i; for i in $(seq 8); do journalctl -b -o cat --since "$t2" | grep -q "_pam_init_handlers" && return; sleep 1; done; return 1; } # each time that GDM starts to ask
# gnomelocked <user>: a terminal is open
gnomelocked() {
    t2=$(date '+%F %T'); echo "--- lock: $1, GNOME"; in_ $1 'gnome-shell --version; ls -la /run/gdm; busctl --system get-property org.gnome.DisplayManager /org/gnome/DisplayManager/Manager org.gnome.DisplayManager.Manager Version'; echo "LockedHint before: $(hinted $1)"
    loginctl lock-session "$(sess $1)"; sleep 6; host shot $1-lock; check "$1: loginctl lock-session locks GNOME" "hinted $1; [ \"\$(hinted $1)\" = yes ]"
    [ "$(hinted $1)" = yes ] || { host key meta_l-l; sleep 5; host shot $1-lock-key; echo "LockedHint after Super+L: $(hinted $1)"; }
    if [ "$(hinted $1)" = yes ]; then
        host key ret
        check "$1: the lock screen asks for the password, at the first key" asked; asked || { host key esc; host key ret; asked || { loginctl unlock-session "$(sess $1)"; sleep 4; loginctl lock-session "$(sess $1)"; sleep 6; host key ret; }; }; sleep 3; host shot $1-lock-prompt; host type wrong1; host key ret; sleep 7; host shot $1-lock-wrong; check "$1: a wrong password leaves it locked" "[ \"\$(hinted $1)\" = yes ]"
        host type pass1; host key ret; for i in $(seq 20); do [ "$(hinted $1)" != no ] || break; sleep 1; done; host shot $1-lock-right; check "$1: the right password unlocks" "[ \"\$(hinted $1)\" = no ]"
        line 'cp /etc/os-release unlocked'; typed $1 unlocked
    fi
    ls -la /run/gdm/dbus; secret $1; echo "--- what GNOME asked GDM"; journalctl -b --no-pager -o short-monotonic --since "$t2" | grep -E 'gdm|GdmSession|GdmManager|homed' | cut -c1-230 | head -150
    echo "--- what GNOME said"; journalctl -b --no-pager -o short-monotonic --since "$t2" _UID=$(id -u $1) | grep -iE 'gdm|lock|auth|verif|JS ERROR' | cut -c1-230 | tail -30
}
# flushed: GDM runs with the fix of base/gdm-flush.c
flushed() { grep -m1 gdm-flush.so /proc/$(pgrep -xo gdm)/maps; }
# busylock <user>: in GNOME. The lock again and again while the machine is busy: with a stock GDM, 22 of 30 had no field (run 29)
busylock() {
    local i k a ok=0 l=; check "GDM has the fix for lost answers in it, after the restart" flushed
    for i in 1 2 3 4; do timeout 300 sh -c 'while :; do :; done' & l+=" $!"; done
    for i in 1 2 3 4 5 6; do
        t2=$(date '+%F %T'); a=; loginctl lock-session "$(sess $1)"; for k in $(seq 10); do [ "$(hinted $1)" != yes ] || break; sleep 1; done; sleep 1; host key ret
        if asked; then a=1; WAIT=1 host type pass1; host key ret; for k in $(seq 10); do [ "$(hinted $1)" != no ] || break; sleep 1; done; else host shot $1-busy-$i; fi
        if [ "$a$(hinted $1)" = 1no ]; then ok=$((ok + 1)); else echo "try $i: opened by loginctl"; loginctl unlock-session "$(sess $1)"; fi; sleep 4
    done; kill $l; wait $l 2> /dev/null
    check "$1: unlocks with the password each time while the machine is busy" "echo '$ok of 6'; [ $ok = 6 ]"; echo "FACT: gdm: also in $(grep -l gdm-flush.so /proc/[0-9]*/maps 2> /dev/null | cut -d/ -f3 | xargs -n1 ps -o comm= -p | sort | uniq -c | xargs)"
}
# GDM from a ready image, with nothing installed on the host: base/gnome-lock.sh
gdmc() {
    echo "--- GDM in a container"; etc > /var/t/etc.gdm; df -h --output=used /var | tail -1; :
    s=$SECONDS; /etc/desktop/desktop gnome-lock 2>&1 | cat > /var/t/gdm.log; r=${PIPESTATUS[0]}; echo "FACT: gdm: made in $((SECONDS - s)) s"; tail -30 /var/t/gdm.log | cut -c1-300; sleep 5; check "gnome-lock ran to its end, with the fix in GDM" "[ $r = 0 ] && flushed"; df -h --output=used /var | tail -1; podman images
    check "GDM runs in its container, without a login screen of its own" "systemctl is-active gdm && pgrep -ax gdm && busctl status org.gnome.DisplayManager | grep -E '^(PID|Comm|Label)' && systemctl is-enabled greetd"; [ "$(systemctl is-active gdm)" = active ] || gdmwhy
    podman logs gdm 2>&1 | head; check "homed is in the PAM of that container" "podman exec gdm cat /etc/pam.d/gdm-password | tee /var/t/pam; grep systemd_home /var/t/pam"; cat /var/t/pam
    if podman exec gdm getent passwd $1; then echo "FACT: gdm: getent finds $1 in there, by the sockets of homed"; else
        echo "FACT: gdm: getent does not find $1 in there"; podman exec gdm sh -c "cat /etc/machine-id; grep passwd: /etc/nsswitch.conf; ls -l /run/systemd/userdb; SYSTEMD_LOG_LEVEL=debug userdbctl --multiplexer=no --with-nss=no user $1" 2>&1 | cut -c1-300 | head -60; cat /etc/machine-id; fi
    echo "FACT: gdm: mounted: $(grep ^Volume= /etc/containers/systemd/gdm.container | cut -d= -f2 | cut -d: -f1 | xargs)"
    etc | comm -13 /var/t/etc.gdm - | awk '{print "HOST: /etc/" $2}'; echo "HOST: /run/gdm/dbus (made by the unit)"; echo "HOST: the image, in root's podman"
}
gdmwhy() { echo "--- why, GDM"; systemctl status gdm --no-pager -l | head -20; podman ps -a; journalctl -b --no-pager -o short-monotonic --since "${2:--5min}" | grep -E 'gdm|dbus-broker-launch|su\[|pam_|run-[pu]' | cut -c1-260 | tail -${1:-60}; denied; }
# gdmlocked <user>: in GNOME, a terminal is open
gdmlocked() {
    gnomelocked $1; echo "FACT: $1, homed after a wrong and a right password: $(tries $1)"; p="$(journalctl -b -o cat --since "$t2" | grep -oE 'GdmSessionWorker: state [A-Z_]+' | cut -d' ' -f3 | uniq | xargs)"
    echo "FACT: gdm: $1, the phases of PAM: $p"
    if [ "$(hinted $1)" = no ]; then echo "FACT: gdm: $1 unlocks"; else echo "FACT: gdm: $1 does not unlock"; gdmwhy 250 "$t2"; loginctl unlock-session "$(sess $1)"; sleep 3; echo "opened by force: $(hinted $1)"; fi
}
