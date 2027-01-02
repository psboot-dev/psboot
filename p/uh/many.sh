# Sourced by guest.sh, modes many and more: ua has several systems, adds, renames and deletes them on the login screen
# t1 to t7: only the installation of each, and its desktop
F=quay.io/fedora-ostree-desktops A=quay.io/almalinuxorg/atomic-desktop L=docker.io/library M="cage foot"
# image | name to type, or nothing for the suggested one | its program | its ID
case $mode in
    many) W="$F/silverblue:45|gnome|gnome-shell|fedora;$F/kinoite:45|kde|kwin_wayland|fedora;nixos sway||sway|nixos" ;;
    more) W="$F/cosmic-atomic:45||cosmic-comp|fedora;$L/almalinux:10 @gnome-desktop||gnome-shell|almalinux" ;;
    t1) W="$A-gnome:10||gnome-shell|almalinux;$A-kde:10||kwin_wayland|almalinux" ;;
    t2) W="quay.io/fedora/fedora:45 $M||foot|fedora;quay.io/fedora/fedora:45 @gnome-desktop||gnome-shell|fedora;quay.io/fedora/fedora:45 @kde-desktop||kwin_wayland|fedora" ;;
    t3) W="$L/debian:trixie $M||foot|debian;$L/debian:trixie task-gnome-desktop||gnome-shell|debian;$L/debian:trixie task-kde-desktop||kwin_wayland|debian" ;;
    t4) W="$L/ubuntu:26.04 $M||foot|ubuntu;$L/ubuntu:26.04 ubuntu-desktop-minimal||gnome-shell|ubuntu;$L/ubuntu:26.04 kde-plasma-desktop||kwin_wayland|ubuntu" ;;
    t5) W="$L/alpine:latest $M font-noto||foot|alpine;$L/alpine:latest sway foot font-noto||sway|alpine;$L/archlinux:latest $M noto-fonts||foot|arch;$L/archlinux:latest sway foot noto-fonts xdg-desktop-portal-wlr||sway|arch;$L/ghcr.io/archlinux/archlinux:latest gnome noto-fonts||gnome-shell|arch;$L/ghcr.io/archlinux/archlinux:latest plasma-meta konsole dolphin noto-fonts||kwin_wayland|arch" ;;
    t6) W="nixos gnome||gnome-shell|nixos;nixos kde||kwin_wayland|nixos" ;;
    w5) W="nixos gnome||gnome-shell|nixos" ;;
    t7) W="nixos minimal||foot|nixos;nixos cosmic||cosmic-comp|nixos;nixos-unstable sway||sway|nixos" ;;
    t8) W="ghcr.io/ublue-os/aurora:stable||kwin_wayland|fedora;ghcr.io/ublue-os/bluefin:stable||gnome-shell|fedora" ;;
    t9) W="ghcr.io/ublue-os/bazzite:stable||kwin_wayland|fedora;ghcr.io/ublue-os/bazzite-gnome:stable||gnome-shell|fedora" ;;
    u1) C=docker.io/cachyos/cachyos:latest; W="$C $M noto-fonts||foot|cachyos;$C plasma-meta konsole dolphin noto-fonts cachyos-kde-settings||kwin_wayland|cachyos;$C gnome noto-fonts||gnome-shell|cachyos" ;;
    u2) K=docker.io/kalilinux/kali-rolling:latest; W="$K kali-desktop-xfce labwc||xfce4-session|kali;$K $M||foot|kali;$K kali-desktop-gnome||gnome-shell|kali;$K kali-desktop-kde||kwin_wayland|kali" ;;
    u4) D=docker.io/linuxmintd/mint27-amd64:latest; W="$D mint-meta-cinnamon||cinnamon|ubuntu;$D $M||foot|ubuntu;debian:trixie $M||foot|debian" ;;
    u3) O=registry.opensuse.org/opensuse/tumbleweed:latest; W="$O||foot|opensuse-tumbleweed;$O patterns-gnome-gnome||gnome-shell|opensuse-tumbleweed;$O patterns-kde-kde_plasma||kwin_wayland|opensuse-tumbleweed" ;;
    w1) W="ghcr.io/ublue-os/bluefin:stable||gnome-shell|fedora" ;;
    w3) W="ghcr.io/archlinux/archlinux:latest gnome noto-fonts||gnome-shell|arch" ;;
    w4) W="ghcr.io/archlinux/archlinux:latest plasma-meta konsole dolphin noto-fonts||kwin_wayland|arch" ;;
    w2) W="debian:trixie||foot|debian;file:/iso||foot|debian" ;;
    v7) W="$F/kinoite:45|kde|kwin_wayland|fedora" ;;
    v1) W="https://iso.pop-os.org/24.04/amd64/intel/20/pop-os_24.04_amd64_intel_20.iso||cosmic-comp|pop" ;;
    v2) W="https://cdimage.debian.org/debian-cd/current-live/amd64/iso-hybrid/debian-live-13.8.0-amd64-gnome.iso||gnome-shell|debian" ;;
    v3) W="https://download.opensuse.org/tumbleweed/iso/openSUSE-Tumbleweed-KDE-Live-x86_64-Current.iso||kwin_wayland|opensuse-tumbleweed" ;;
    v4) W="https://releases.ubuntu.com/26.04/ubuntu-26.04.1-desktop-amd64.iso||gnome-shell|ubuntu" ;;
    v5) W="https://dl.fedoraproject.org/pub/fedora/linux/releases/45/KDE/x86_64/iso/Fedora-KDE-Desktop-Live-45-1.4.x86_64.iso||kwin_wayland|fedora" ;;
    v6) W="https://mirrors.kernel.org/linuxmint/stable/27/linuxmint-27-cinnamon-64bit.iso||cinnamon|linuxmint" ;;
esac
IFS=';' read -ra W <<< "$W"
prepare() {
    swayimage; user ua 45G sway $I; local o=/home/ua.host/home; mkdir -p $o/.config/systemd/user/session.service.d
    printf '[Service]\nEnvironment=WLR_RENDERER=pixman\n' > $o/.config/systemd/user/session.service.d/vm.conf; echo mine > $o/file; chown -R ua: $o; restorecon -RF $o # no GPU here
    away ua "before the first login"; echo "--- restart"; semodule -DB; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
key() { WAIT=${2:-1} host key $1; }
down() { local i; for ((i = $1; i > 1; i--)); do key down; done; }
os() { in_ ua '. /etc/os-release; for i in $ID $ID_LIKE; do echo ID=$i; done'; }
names() { cat /var/lib/desktop/names/$(id -u ua)/systems; }
is() { pgrep -u ua -a "^[.]?${c:0:12}"; } # NixOS wraps its programs
gone() { # <picture>: ends the desktop, by itself if it can
    case $c in gnome-shell) in_ ua 'PATH=$PATH:/run/current-system/sw/bin XDG_RUNTIME_DIR=/run/user/$(id -u) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u)/bus gnome-session-quit --logout --no-prompt --force' ;; kwin_wayland) in_ ua 'PATH=$PATH:/run/current-system/sw/bin DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u)/bus busctl --user call org.kde.Shutdown /Shutdown org.kde.Shutdown logout' ;; *) pkill -TERM -u ua "^[.]?${c:0:12}" ;; esac
    for i in $(seq 30); do [ -n "$(sess ua)" ] || break; sleep 1; done; [ -z "$(sess ua)" ] || { echo "FACT: $1: $c does not log out by itself"; loginctl terminate-session "$(sess ua)"; }
    greeter ua; closes ua "$1"; echo "the login screen: $(rows | xargs)"; names
}
# wait_ <kind> <seconds>
wait_() { local i; for i in $(seq $2); do ! asks ua $1 > /dev/null || { sleep 2; return 0; }; sleep 1; done; return 1; }
ask_() { logs ua more; wait_ "(list|install)" 60; host shot $1-question; check "$1: the question comes" "asks ua '(list|install)'" || { log ua 40; login 40; }; }
# runs <picture> <compositor, or nothing for GNOME> <ID>: the desktop is there
runs() {
    c=$2; local i s=$SECONDS
    for i in $(seq 150); do ! is > /dev/null || break; ! asks ua say > /dev/null || { host shot $1-says; asks ua say; log ua 60; key ret; }; [ $((i % 60)) != 0 ] || { echo "still waiting for $c"; host shot $1-wait$i; }; [ $i -lt 10 ] || [ -n "$(sess ua)" ] || break; sleep 2; done
    echo "FACT: $1: $c after $((SECONDS - s)) s; the home: $(df -h --output=used /home/ua.host | tail -1)"; sleep 20; host shot $1
    check "$1: $c of $3 runs, with ua's file, and it is the one in use" "os | tee /var/t/n; grep -x 'ID=\"*$3\"*' /var/t/n && grep mine /home/ua/file && readlink /home/ua.host/system && is" || { log ua 80; root_ ua 'systemctl list-jobs --no-pager; systemctl --failed --no-pager --plain --no-legend; systemctl status --no-pager user@* session* | head -60; journalctl -b --no-pager -o short-monotonic' | grep -v "audit\|pids.max" | tail -160 | cut -c1-230; login 40; state ua; denied; [ -n "$(sess ua)" ] || { inside; echo "--- once more"; greeter ua; logs ua; sleep 50; host shot $1-again; is; root_ ua 'journalctl --no-pager --since -8min -o short-monotonic' | grep -v "audit\|pids.max" | tail -150 | cut -c1-230; }; }
}
# inside: what the systems of ua wrote into their own journal, read while they do not run
inside() {
    local d; sleep 15; homectl activate ua < /dev/null; for d in $(find /home/ua.host/systems -maxdepth 9 -type d -name journal -path '*[sv][a-z]*/journal' 2> /dev/null | head -4); do echo "--- $d"; journalctl -D $d --no-pager -b -o short-monotonic | grep -v "audit\|pids.max\|Ignoring dup\|eavesdr\|build-id" | tail -260 | cut -c1-230; done; homectl deactivate ua
}
# short <image>: for a picture and a file
short() { local s=${1##*/}; sed 's@:latest@@; s@[^a-z0-9]\+@-@g' <<< "$s" | cut -c1-44; }
# add <image> <name> <program> <ID>
add() {
    local p n; p=$(short "$1"); n=$(names | wc -l); ask_ $p; [ $n = 0 ] || { down $((n + 1)); host shot $p-row; key ret 3; }; go $p "$1" ua "$2"
    runs $p $3 $4; root_ ua "echo $p > /etc/mine"; gone "after-$p"
}
act() { down $1; key ret 3; host shot $3-what; down $2; key ret 3; host shot $3; } # <row of the system> <1 start, 2 rename, 3 delete> <picture>
remove_() { act 1 3 delete$1; check "it asks once more before it deletes" "asks ua confirm"; key tab; host shot delete$1-yes; key ret 5; for i in $(seq 120); do ! asks ua progress > /dev/null || { sleep 1; continue; }; break; done; wait_ "(list|install)" 20; host shot deleted$1; }
run() {
    shots=0 rk=0; greets "after a restart" || greeterwhy; host shot first; c=none; names; check "ua has no system yet" "[ \"\$(rows)\" = 'ua more' ]"
    local w n=0 i; for w in "${W[@]}"; do IFS='|' read -r i m p o <<< "$w"; add "$i" "$m" $p $o; n=$((n + 1)); check "$i: $n systems, the new one first" "names | tee /var/t/n; [ \$(wc -l < /var/t/n) = $n ] && head -1 /var/t/n | grep ^$n"; done
    case $mode in [tuv]*) host shot names; denied 30; homed 10; echo "##### all done"; sync; systemctl poweroff; return ;; esac
    echo "--- picked by name"; n=0; for w in "${W[@]}"; do IFS='|' read -r i m p o <<< "$w"; n=$((n + 1)); logs ua $n; i=$(short "$i"); runs again-$n $p $o; check "$i: it is as ua left it" "root_ ua 'cat /etc/mine' | grep -x -- '$i'"
        [ $n != 2 ] || check "a new name, from a terminal of the host" "as ua '/etc/desktop/desktop rename 2 \"KDE 업무용\"; /etc/desktop/desktop systems'; names | grep 업무용"; gone again-$n; done
    echo "--- back, without a choice"; ask_ back; key esc 3; c=none; gone back; check "back leads to the login screen, and nothing starts" "greeting && [ -z \"\$(sess ua)\" ]"
    echo "--- a new name on the login screen"; ask_ rename; act 1 2 rename; check "it asks for the new name" "asks ua entry"; key ctrl-a; host type renamed; key ret 5; wait_ list 20; host shot renamed; check "the name is new" "names | tee /var/t/n; head -1 /var/t/n | grep renamed"
    echo "--- all deleted, one after the other"; for i in $(seq ${#W[@]}); do remove_ $i; names; echo "FACT: the home: $(df -h --output=used /home/ua.host | tail -1)"; done
    check "nothing is left of them, the files are there" "[ -z \"\$(names)\" ] && ls -la /home/ua.host /home/ua.host/systems && [ -z \"\$(ls /home/ua.host/systems)\" ] && cat /home/ua/file"
    wait_ install 60; sleep 8; host shot without; inl ua "gnome-session-quit --logout --no-prompt --force"; c=none; gone "without-a-system"; check "the login screen offers the question" "[ \"\$(rows)\" = 'ua more' ]"
    ask_ anew; go anew $F/sway-atomic:45; runs anew sway fedora; gone anew
    echo "--- the host"; systemctl --failed --no-legend --plain; denied 40; homed 20; away ua "at the end"
    echo "--- a user more, while the login screen is there"; /etc/desktop/desktop user uz $(store 1G) --enforce-password-policy=no < /dev/null; sleep 3; host shot two-users
    logs ua more wrong1; sleep 8; host shot wrong; check "a wrong password opens nothing" "[ -z \"\$(sess ua)\" ] && [ \"\$(at ua)\" = inactive ]"
    echo "##### all done"; sync; trap 'echo "PASS: the button powers the machine off"; exit' TERM; key tab; key tab; key tab; key tab 2; host shot power; key ret; sleep 40 & wait $!; trap - TERM; echo "FAIL: the button powers the machine off"; login 30; systemctl poweroff
}
