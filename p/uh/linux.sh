# Sourced by guest.sh in the modes linux-debian, linux-ubuntu, linux-arch, linux-fedora: ul has that ordinary distribution as their system
n=${mode#linux-}; case $n in debian | ubuntu) c=gnome-shell ;; fedora) c=kwin_wayland ;; *) c=sway ;; esac
id=$n; case $n in debian) w='Debian	GNOME' ;; ubuntu) w='Ubuntu	GNOME' ;; fedora) w='Fedora	KDE Plasma' ;; arch) w='Arch Linux	Sway' ;; alpine) w='Alpine	Sway' ;; esac; say='cowsay hello'; tool=cowsay; service=at; [ $n != arch ] || tool='cowsay libpulse'; start='systemctl enable --now atd.service'; active='sudo systemctl is-active atd' # the line of the question
case $n in debian) image="debian:trixie task-gnome-desktop" ;; ubuntu) image="ubuntu:26.04 ubuntu-desktop-minimal" ;; fedora) image="quay.io/fedora/fedora:45 @kde-desktop" ;; arch) image="archlinux:latest sway foot noto-fonts xdg-desktop-portal-wlr" ;; alpine) image="alpine:latest sway foot font-noto" ;; esac; echo "image: $image"
# in_ ul <command>: as a terminal of the session has it: the mounts and the variables of their systemd --user
in_() { me ul timeout ${T:-60} podman exec -u 0 desktop sh -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env HOME=/home/ul XDG_RUNTIME_DIR=/run/user/$1 systemd-run --user --quiet --collect --pipe --wait bash -lc "$2"' - "$(id -u ul)" "$2"; }
if [ $n = alpine ]; then
    say='figlet -f term hello' tool='figlet pipewire-tools'; service=cups; start='sh -c "rc-update add cupsd default; rc-service cupsd start"'; active='sudo rc-service cupsd status | grep -q started && echo active'
    in_() { me ul timeout ${T:-60} podman exec -u 0 -w /home/ul desktop sh -c 'p=$(pgrep -x sway | head -1); while IFS= read -r -d "" v; do case $v in HOME=* | XDG_* | DBUS_* | WAYLAND_* | SWAYSOCK=* | PATH=*) export "$v" ;; esac; done < /proc/$p/environ; exec nsenter -m -t $p su -s /bin/bash -c "$1" ul' - "$2"; }
fi
state() { as ul 'podman exec desktop systemctl --no-pager status | head -60; podman exec desktop systemctl --failed --no-legend --plain'; }
ij() { local f; for f in /home/ul.host/system/linux/journal/*/; do journalctl -D $f --no-pager -o short-monotonic -b "$@" | grep -v pids.max | cut -c1-260; done; }
why() {
    echo "--- why, $n"; local k h=/home/ul.host/system/linux; k=$(at ul); [ "$k" = active ] || homectl activate ul < /dev/null; systemctl start user@$(id -u ul)
    as ul '/etc/desktop/desktop systems; cat $XDG_RUNTIME_DIR/linux/unit; ls -la ~/system/linux; systemctl --user cat linux.service | grep -E "^(#|ExecStart)" | cut -c1-3000; systemctl --user status --no-pager -l linux.service; podman ps -a; podman logs desktop 2>&1 | tail -30'
    echo "journal of linux.service, the installation too"; journalctl -b --no-pager -o short-monotonic _SYSTEMD_USER_UNIT=linux.service + USER_UNIT=linux.service | cut -c1-300 | tail -60
    echo "its session"; ij _SYSTEMD_USER_UNIT=session.service | tail -120; echo "its user@"; ij -u "user@$(id -u ul)" | tail -60; echo "all"; ij | tail -260
    echo "the login"; loginctl list-sessions --no-legend; journalctl -b --no-pager -o short-monotonic -t greetd -t greeter -t systemd-logind | grep -v drm.c | cut -c1-260 | tail -30
    [ -d $h ] || { echo '--- the install by hand'; as ul "/etc/desktop/desktop install '$image'" 2>&1 | tail -60; }; du -sh $h/* $h.new/*; df -h /home/ul.host | tail -1; denied; coredumpctl info --no-pager 2>&1 | grep -v 'Module ' | cut -c1-200 | head -40
    [ "$k" = active ] || { systemctl stop user@$(id -u ul); homectl deactivate ul; }
} 2>&1
kwins() { echo "--- kwin"; homectl activate ul < /dev/null; for i in /home/ul.host/system/linux/journal/*/; do journalctl -D $i --no-pager -b -o short-monotonic | grep -iE 'kwin|startplasma|dump|plasma-' | cut -c1-300 | head -150; done; coredumpctl list --no-pager | tail; }
# ktrials: kwin ended. One login in which the system stays without it: kwin by hand, each time with one thing changed
ktrials() {
    local u=/home/ul.host/home/.config/systemd/user/session.service.d/ e='set -a; . /run/outside/login/env; export QT_LOGGING_TO_CONSOLE=1 QT_FORCE_STDERR_LOGGING=1 QT_LOGGING_RULES="kwin_*.debug=true"'; echo "--- trials"
    homectl activate ul < /dev/null; printf '[Unit]\nFailureAction=none\nSuccessAction=none\n' > $u/keep.conf; homectl deactivate ul; enter ul kwin_wayland ul-t; sleep 30; kwins; in_ ul 'rpm -q kwin plasma-workspace mesa-dri-drivers; id; cat /run/outside/login/env; systemctl --user show-environment; ls -l /dev/dri /dev/input; cat /run/systemd/seats/* /run/systemd/sessions/*'
    T=200 in_ ul 'sudo dnf -y install strace' | tail -2
    for i in "KWIN_COMPOSE=Q" "A=1" "LIBGL_ALWAYS_SOFTWARE=1" "KWIN_COMPOSE=O2"; do echo "--- trial: $i"; in_ ul "$e; export $i; timeout 10 kwin_wayland --drm --no-lockscreen --socket wayland-t 2>&1 | head -70; echo \${PIPESTATUS[0]}" | cut -c1-260; done
    echo "--- strace"; in_ ul "$e; timeout 15 strace -f -e trace=openat,connect,ioctl,sendmsg,recvmsg,exit_group -s 200 kwin_wayland --drm --no-lockscreen --socket wayland-t 2>&1 | grep -v ENOENT.*so | tail -80" | cut -c1-260
    rm_keep=1; loginctl terminate-session "$(sess ul)"; sleep 5; again; homectl activate ul < /dev/null; mv $u/keep.conf /home/ul.host/keep.conf; homectl deactivate ul
}
prepare() {
    user ul 30G; local u=/home/ul.host/home/.config/systemd/user/session.service.d; mkdir -p $u
    printf '[Service]\nEnvironment=WLR_RENDERER=pixman\n' > $u/vm.conf; chown -R ul: /home/ul.host/home; restorecon -RF /home/ul.host/home # no GPU here
    [ $c != gnome-shell ] || gdmc ul; away ul "before the first login"; echo "--- restart"; semodule -DB; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
lout() {
    case $c in sway) in_ ul 'swaymsg -s $XDG_RUNTIME_DIR/sway-ipc.*.sock exit' ;; gnome-shell) in_ ul 'gnome-session-quit --logout --no-prompt --force' ;; *) in_ ul 'busctl --user call org.kde.Shutdown /Shutdown org.kde.Shutdown logout' ;; esac
    for i in $(seq 20); do [ -n "$(sess ul)" ] || break; sleep 2; done; greeter ul; [ -z "$(sess ul)" ] || { as ul 'systemctl --user status --no-pager linux.service | head -40; podman logs desktop | tail'; ij | tail -60; loginctl terminate-session "$(sess ul)"; again; }; closes ul "$1"
}
well() {
    if [ $n = alpine ]; then check "$1: PID 1 is small, and no service crashed" "in_ ul 'cat /proc/1/comm; sudo rc-status -a' | tee /var/t/n; ! grep -i crashed /var/t/n"; in_ ul 'ps -o user,pid,args' | head -40; return; fi
    check "$1: its own systemd, and nothing failed" "in_ ul 'sudo systemctl is-system-running; sudo systemctl --failed --no-legend --plain; systemctl --user --failed --no-legend --plain' | tee /var/t/n; ! grep failed /var/t/n"
    for i in $(in_ ul 'sudo systemctl --failed --no-legend --plain' | awk '{print $1}'); do echo "-- $i"; in_ ul "sudo journalctl -b -u $i --no-pager -o cat | tail -8"; done; for i in $(in_ ul 'systemctl --user --failed --no-legend --plain' | awk '{print $1}'); do echo "-- user: $i"; in_ ul "sudo journalctl -b --no-pager -o cat _SYSTEMD_USER_UNIT=$i + USER_UNIT=$i | tail -20"; done
    in_ ul 'sudo systemctl list-units --type=service --state=running --no-legend --plain' | awk '{print $1}' | xargs; in_ ul 'systemctl --user list-units --type=service --state=running --no-legend --plain' | awk '{print $1}' | xargs
}
add() { case $n in debian | ubuntu) echo "apt-get update -q && sudo apt-get install -yq $*" ;; arch) echo "pacman -S --noconfirm $*" ;; alpine) echo "apk add $*" ;; fedora) echo "dnf -y install $*" ;; esac; }
up() { case $n in debian | ubuntu) echo "apt-get -yq dist-upgrade" ;; arch) echo "pacman -Syu --noconfirm" ;; alpine) echo "apk upgrade --update-cache" ;; fedora) echo "dnf -y upgrade" ;; esac; }
first() {
    check "the first login installed it by itself" "ls -la /home/ul.host/system/linux; cat /home/ul.host/system/linux/image; ! as ul 'podman images -q' | grep ."; echo "FACT: $n: the system: $(as ul 'podman unshare du -sh ~/system/linux' | cut -f1)"
    hint ul; check "an active wayland session of class user on seat0" "[ \"\$(hint ul)\" = 'Active=yes Class=user Seat=seat0 Type=wayland' ]"; p=$(pgrep -u ul -x $c | head -1); ps -o user:12,pid,context:60,cgroup:150,args -p $p | cut -c1-330
    check "$c runs in $n, rootless" "in_ ul 'cat /etc/os-release' | grep -E '^(ID|PRETTY_NAME)=' | tee /var/t/n; grep -qx ID=$id /var/t/n && cat /proc/$p/uid_map /proc/$p/gid_map && ! grep -qE '^ +[0-9]+ +0 +' /proc/$p/uid_map"
    well first; sudoer ul; names
    if [ $n = alpine ]; then check "the desktop has the filtered bus of the host" "in_ ul 'ping() { dbus-send --system --print-reply --dest=\$1 / org.freedesktop.DBus.Peer.Ping; }; ping org.freedesktop.home1 && ! ping org.projectatomic.rpmostree1'"; else
    check "the desktop has the filtered bus of the host, sudo the own one" "in_ ul 'busctl --system call org.freedesktop.home1 / org.freedesktop.DBus.Peer Ping' && ! in_ ul 'busctl --system call org.projectatomic.rpmostree1 / org.freedesktop.DBus.Peer Ping' && { [ $n = ubuntu ] || in_ ul 'sudo busctl --system status org.freedesktop.systemd1' | grep -x PID=1; }"; fi
    check "its package manager adds a program and a service" "T=300 in_ ul 'sudo $(add $tool $service)' > /var/t/add 2>&1; tail -5 /var/t/add | cut -c1-200; in_ ul 'PATH=\$PATH:/usr/games; $say; sudo $start; $active' | tee /var/t/n; grep -q hello /var/t/n && grep -qx active /var/t/n && ! systemctl cat $service"
    check "its package manager updates all" "T=900 in_ ul 'sudo $(up)' > /var/t/add 2>&1; r=\$?; tail -5 /var/t/add | cut -c1-200; [ \$r = 0 ]"
    [ $n = alpine ] || plug ul; tones
}
names() { check "names resolve" "in_ ul 'ls -l /etc/resolv.conf; getent hosts quay.io; cat /etc/hosts; uname -n'"; }
tones() {
    cp /var/t/tone1000.wav /home/ul/t.wav; chown ul: /home/ul/t.wav; in_ ul 'ls -l $XDG_RUNTIME_DIR/pipewire-0 $XDG_RUNTIME_DIR/pulse; command -v pw-play paplay wpctl pactl'
    check "sound, from the PipeWire of the host" "as ul 'systemctl --user is-active sound.service' && T=40 in_ ul 'if command -v paplay; then paplay ~/t.wav; else pw-play ~/t.wav; fi'"; check "no PipeWire of its own runs" "! in_ ul 'systemctl --user cat pipewire.service pipewire-pulse.service wireplumber.service; systemctl --user is-active pipewire.socket pipewire-pulse.socket' | grep -xE 'active|ExecStart=/.*'"
}
terminal() { # so that what is typed reaches one
    case $c in
        sway) host key meta_l-ret; sleep 5 ;;
        gnome-shell) host key esc; over ul; in_ ul 'systemd-run --user --quiet $(command -v ptyxis kgx gnome-terminal | head -1)'; sleep 12 ;;
        *) in_ ul 'systemd-run --user --quiet konsole'; sleep 10 ;;
    esac; host shot ul-terminal; ready ul; line 'cp /etc/os-release typed'; typed ul typed
}
screenlock() {
    t2=$(date '+%F %T'); in_ ul 'grep -rl systemd_home /etc/pam.d'
    case $c in
        gnome-shell) gdmlocked ul ;;
        *)
            local k=swaylock; [ $c = sway ] || k=kscreenlocker_g
            if [ $c = sway ]; then T=200 in_ ul 'command -v swaylock || sudo pacman -S --noconfirm swaylock'; in_ ul 'swaymsg -s $XDG_RUNTIME_DIR/sway-ipc.*.sock exec "swaylock -f"'; else loginctl lock-session "$(sess ul)"; fi; sleep 6; host shot ul-lock
            check "it locks" "pgrep -u ul -ax $k"; host type wrong1; host key ret; sleep 14; host shot ul-lock-wrong; check "a wrong password leaves it locked" "pgrep -u ul -x $k"; echo "FACT: homed: $(tries ul)"
            [ $c = sway ] || host key ctrl-a # homed asks again in the same conversation, and the field of KDE keeps the wrong one
            host type pass1; host key ret; for i in $(seq 40); do pgrep -u ul -x $k > /dev/null || break; sleep 1; done; host shot ul-lock-right; check "the right password unlocks" "! pgrep -u ul -ax $k"
            ij --since "$t2" | grep -iE "$k|pam_|homed" | tail -20; line 'cp /etc/os-release unlocked'; typed ul unlocked ;;
    esac
}
run() {
    shots=0 rk=0; greets "after a restart" || greeterwhy
    if TRIES=700 enter ul $c ul-1; then
        [ $n != fedora ] || { sleep 15; kwins; }
        as ul 'systemctl --user show linux.service -p ExecMainStartTimestamp -p ActiveEnterTimestamp; journalctl --user -b -o short-monotonic | grep -iE "Installing |Started linux" | head'; first; terminal; [ $n = alpine ] || screenlock; host shot ul-desktop; lout "after logout"; away ul "after logout"
        if enter ul $c ul-2; then check "the next login has the program, and its service runs" "in_ ul 'PATH=\$PATH:/usr/games; $say; $active' | tee /var/t/n; grep -qx active /var/t/n"; well "the next login"; sudoer ul; lout "after the second"; homectl activate ul < /dev/null; systemctl start user@$(id -u ul)
            check "it can be deleted" "as ul '/etc/desktop/desktop delete 1; ls -a systems' | tee /var/t/n; ! grep 1 /var/t/n"; systemctl stop user@$(id -u ul); homectl deactivate ul; else again; fi
    else again; [ $n != fedora ] || { kwins; homectl deactivate ul; ktrials; }; fi
    echo "--- the host"; systemctl --failed --no-legend --plain; denied 40; homed 20; df -h /var | tail -1; echo "##### all done"; sync; systemctl poweroff
}
