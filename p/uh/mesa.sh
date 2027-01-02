# Sourced by guest.sh in the modes mesa-debian and mesa-silverblue: the Mesa of the host in the login screen, a desktop and a flatpak
n=${mode#mesa-}; M=/run/mesa/own/libgallium
case $n in debian) U=ul image='docker.io/library/debian:trixie task-gnome-desktop' ;; nixos) U=un ;; *) U=ub ;; esac; c=gnome-shell; [ $n != nixos ] || c=sway
# ses <command>: as a program of the desktop has it: started by their systemd --user
ses() {
    if [ $U = ul ]; then me $U timeout ${T:-60} podman exec -u 0 desktop sh -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env HOME=/home/ul XDG_RUNTIME_DIR=/run/user/$1 systemd-run --user --quiet --collect --pipe --wait bash -lc "$2"' - "$(id -u $U)" "$1"
    elif [ $U = un ]; then me un timeout ${T:-60} podman exec -u 0 -e PATH=/run/wrappers/bin:/run/current-system/sw/bin desktop sh -c 'p=$(systemctl show -P MainPID user@$1); exec nsenter -m -t $p setpriv --reuid=$1 --regid=$1 --init-groups --inh-caps=-all env XDG_RUNTIME_DIR=/run/user/$1 systemd-run --user --quiet --collect --pipe --wait bash -lc "$2"' - "$(id -u un)" "$1"
    else me $U timeout ${T:-60} podman exec -u $(id -u $U):$(id -g $U) desktop sh -c 'XDG_RUNTIME_DIR=/run/user/$(id -u) exec systemd-run --user --quiet --collect --pipe --wait bash -lc "$1"' - "$1"; fi
}
[ $U != ul ] || in_() { ses "$2"; }
maps() { for i in $(pgrep "$@"); do grep -ohE '/[^ ]*(libgallium|libEGL_mesa|libGLX_mesa|dri_gbm|libgbm|libvulkan_|libwl-fixes)[^ ]*' /proc/$i/maps; done | sort -u; }
prepare() {
    time /etc/desktop/desktop update mesa; ls -la /var/lib/desktop /var/lib/desktop/mesa*; podman images | grep mesa; cat /var/lib/desktop/mesa/env
    printf 'export WLR_RENDERER=gles2 WLR_RENDERER_ALLOW_SOFTWARE=1\n' > /etc/profile.d/vm.sh # the login screen draws with GL
    user $U 40G; if [ $n != nixos ]; then gdmc $U; else local o=/home/un.host; mkdir -p $o/home/.config/systemd/user/session.service.d
        printf '[Service]\nEnvironment=WLR_RENDERER=gles2 WLR_RENDERER_ALLOW_SOFTWARE=1\n' > $o/home/.config/systemd/user/session.service.d/vm.conf; chown -R un: $o/home; restorecon -RF $o/home; fi; away $U "before the first login"; echo "--- restart"; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
screen() {
    greets "$1" || greeterwhy; echo "the login screen, cage:"; maps -x cage; echo "gtkgreet:"; maps -f '^[^ ]*desktop-greeter login'; tr '\0' '\n' < /proc/$(pgrep -x cage | head -1)/environ | grep -E 'mesa|WLR|GBM'
    if [ "$2" ]; then check "$1: the login screen draws with the host's Mesa" "maps -f '^[^ ]*(cage|desktop-greeter login)' | grep $M"; else check "$1: the login screen draws with its own Mesa" "maps -f '^[^ ]*(cage|desktop-greeter login)' | grep gallium && ! maps -f '^[^ ]*(cage|desktop-greeter login)' | grep $M"; fi
}
desktop() { # <yes or nothing>
    ses 'printenv | grep mesa; cat /etc/os-release | head -2'; echo "gnome-shell:"; maps -u $U -x gnome-shell; getcap /proc/$(pgrep -u $U -x gnome-shell | head -1)/root/usr/bin/gnome-shell; journalctl -b --no-pager -o cat | grep 'Mesa of the host' | sort | uniq -c
    ses 'systemd-run --user --quiet $(command -v ptyxis kgx gnome-terminal | head -1)'; sleep 12; for i in ptyxis kgx gnome-terminal- Xwayland; do echo "$i:"; maps -u $U -x "$i"; done; host shot $U-terminal
    if [ "$1" ]; then check "GNOME draws with the host's Mesa" "maps -u $U -x gnome-shell | grep -E '$M|dri_gbm' | sort | tee /var/t/n; [ \$(grep -c /run/mesa /var/t/n) = 2 ] && [ \$(wc -l < /var/t/n) = 2 ]"
    else check "GNOME draws with its own Mesa" "maps -u $U -x gnome-shell | grep gallium && ! maps -u $U -x gnome-shell | grep /run/mesa"; fi
}
tools() {
    if [ $n = debian ]; then T=600 ses 'sudo apt-get update -q; sudo apt-get install -yq mesa-utils vulkan-tools flatpak' | tail -2
        ses 'eglinfo -B 2>&1 | grep -E "platform|version string|profile (renderer|version)|failed"; glxinfo -B | grep -E "renderer|version string"; vulkaninfo --summary 2>&1 | grep -iE "driverInfo|deviceName|error"'
        check "GLX, EGL on Wayland and Vulkan are the host's" "[ \$(ses 'glxinfo -B' | grep -c 'Mesa $ver') != 0 ] && ses 'eglinfo -B -p wayland' | grep -F 'Mesa $ver' && ses 'vulkaninfo --summary' | grep -F 'Mesa $ver'"
        check "a Vulkan window on Wayland shows 100 pictures with the host's, 10 times" "T=300 ses 'for i in \$(seq 10); do VK_DRIVER_FILES=/run/mesa/vk/lvp_icd.x86_64.json timeout 20 vkcube --wsi wayland --c 100 > /tmp/o 2>&1 && echo rc 0 || tail -1 /tmp/o; done' | tee /var/t/n; grep -cx 'rc 0' /var/t/n | grep -x 10"
        check "its package manager can still change its own Mesa" "T=300 ses 'sudo apt-get install -yq --reinstall libgl1-mesa-dri libegl-mesa0 libglx-mesa0 libgbm1 mesa-vulkan-drivers mesa-libgallium' | tail -3; [ \${PIPESTATUS[0]} = 0 ]"
    else ses 'cat /usr/lib/systemd/user-environment-generators/* | head -3; rpm -q mesa-dri-drivers glibc'; fi
}
flat() {
    check "a flatpak comes from Flathub" "T=900 ses 'sudo flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo; sudo flatpak remote-modify --enable flathub; sudo flatpak install -y --noninteractive flathub org.gnome.TextEditor' > /var/t/f 2>&1; r=\$?; tail -4 /var/t/f; [ \$r = 0 ]"
    ses 'flatpak list --all --columns=ref,installation; flatpak remote-ls flathub --all --columns=ref | grep -iE "glxinfo|vulkaninfo|mesa-demo|GL.host|GL.nvidia-5" | head; ls -la /var/lib/flatpak/extension/*/*'
    ses 'systemd-run --user --quiet flatpak run org.gnome.TextEditor'; sleep 20; host shot $U-flatpak; echo "the flatpak:"; maps -u $U -x gnome-text-edit
    ses 'flatpak run --command=sh org.gnome.TextEditor -c "ls -la /usr/lib/*/GL /usr/lib/*/GL/host/ /usr/lib/*/GL/*/lib/gbm /usr/lib/*/GL/vulkan/icd.d /usr/lib/*/GL/glvnd/egl_vendor.d; cat /etc/ld.so.conf; env | grep -iE \"gbm|mesa|drirc|vk_|egl\"; command -v eglinfo glxinfo vulkaninfo; ldd -r /usr/lib/*/GL/host/lib/libEGL_mesa.so.0 | grep -E \"not found|undefined\""'
    check "the flatpak draws with $1" "maps -u $U -x gnome-text-edit | grep -E 'gallium|libEGL_mesa' | tee /var/t/n; grep $2 GL/host /var/t/n > /dev/null"
    ses 'flatpak kill org.gnome.TextEditor'
}
nix() {
    ses 'printenv | grep mesa; ls /run/environment.d /run/mesa-needs | head -5'; maps -u un -x sway; if [ "$1" ]; then check "sway of NixOS draws with the host's Mesa" "maps -u un -x sway | grep $M && maps -u un -x sway | grep /run/mesa/lib/gbm"; else check "sway of NixOS draws with its own Mesa" "maps -u un -x sway | grep gallium && ! maps -u un -x sway | grep $M"; fi
    host key meta_l-ret; sleep 6; host shot un-desktop; check "nothing failed in NixOS" "! ses 'sudo systemctl --failed --no-legend' | grep ."
    ses 'swaymsg -s $XDG_RUNTIME_DIR/sway-ipc.*.sock exit'; greeter un; closes un "after logout"
}
run() {
    if [ $n = nixos ]; then
        shots=0 rk=0; screen "after a restart" yes; if TRIES=900 enter un sway un-1; then nix yes; else why un; ses 'journalctl --user -b --no-pager | tail -60'; again; fi
        rm -rf /var/lib/desktop/mesa/* /var/lib/desktop/mesa.*; if enter un sway un-2; then nix; fi; denied; echo "##### all done"; sync; systemctl poweroff; sleep 60
    fi
    shots=0 rk=0; ver=$(ls /var/lib/desktop/mesa/own | sed -n 's/^libgallium-\(.*\)[.]so$/\1/p'); echo "the host's Mesa: $ver"; screen "after a restart" yes
    if TRIES=700 enter $U gnome-shell $U-1; then sleep 15; host key esc; over $U; desktop yes; tools; flat "the host's Mesa" ""; host shot $U-desktop; quit $U; closes $U "after logout"; else why $U; again; fi
    echo "--- without the Mesa of the host"; ls -laR /var/lib/desktop/mesa | grep -v ^total | head -60; rm -rf /var/lib/desktop/mesa/* /var/lib/desktop/mesa.*; systemctl restart greetd; sleep 5; screen "without"
    if enter $U gnome-shell $U-2; then sleep 15; host key esc; over $U; desktop; flat "its own Mesa" -v; quit $U; fi
    echo "--- the host"; systemctl --failed --no-legend --plain; denied 40; df -h /var | tail -1; echo "##### all done"; sync; systemctl poweroff
}
