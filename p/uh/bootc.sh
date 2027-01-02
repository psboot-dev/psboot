# Sourced by guest.sh: the user's system is an ostree sysroot in the home, and "bootc" inside is the real one
R=10.0.2.2:5000/sway # the registry of p/run.sh, on the machine that runs the VM
# swayimage: the name of the stock image, in $I
swayimage() {
    local i; for i in quay.io/fedora-ostree-desktops/sway-atomic:45 quay.io/fedora/fedora-sway-atomic:45; do
        if skopeo inspect -f '{{.Created}}' docker://$i > /var/t/name 2>&1; then echo "FACT: image: $i is there, of $(cat /var/t/name)"; I=${I:-$i}; else echo "FACT: image: no $i: $(tail -1 /var/t/name | cut -c1-200)"; fi
    done; check "there is a stock image with sway" "echo $I; [ '$I' ]"
}
# images: v1 and latest are the stock image, untouched. v2 is what the vendor makes later
images() {
    local i; for i in 1 2 3; do skopeo copy -q docker://$I docker://$R:v1 && skopeo copy -q docker://$R:v1 docker://$R:latest && break; sleep 10; done
    printf "FROM $R:v1\nRUN echo 2 > /usr/share/version; echo 2 > /etc/new\n" > /var/t/v2; mkdir -p /var/t/empty
    for i in 1 2 3; do podman build -q -t v2 -f /var/t/v2 /var/t/empty && podman push -q v2 $R:v2 && break; sleep 10; done
    labels $R:v1; podman rmi -f v2 $R:v1; lacks quay.io/centos-bootc/centos-bootc:stream10; fstrim /var; echo "images done"
}
dig() { skopeo inspect -f '{{.Digest}}' docker://$R:$1; }
# st <user>: the status of bootc; f <staged|booted|rollback> <image|imageDigest>: of it; is <user> <staged|booted|rollback> <tag>: that is this image
st() { in_ $1 'sudo -n bootc status --format=yaml' > /var/t/st 2>&1; local i; for i in staged booted rollback; do echo "$i: $(f $i image) $(f $i imageDigest)"; done; grep '^error' /var/t/st; }
f() { awk -v k=$1: -v x=$2: '/^  [a-z]/{s=$1} s==k && $1==x && $2{print $2; exit}' /var/t/st; }
is() { st $1; [ "$(f $2 imageDigest)" = "$(dig $3)" ]; }
ver() { in_ $1 'cat /usr/share/version 2> /dev/null || echo 1' | grep -x $2; } # what really runs
awake() { WAIT=1 host key shift; ! pkill -USR1 -x swaylock || echo "sway had locked itself"; } # it does after 5 minutes. USR1 is the signal of swaylock for unlocking
space() { echo "FACT: $1, $2: the home: $(used $1); their system $(as $1 'podman unshare du -sh ~/system/sysroot | cut -f1')"; }
# installed <user> <image>: at the first login, by itself
installed() {
    check "$1: the first login installed $2 by itself" "ls -d /home/$1.host/system/sysroot/{own/,}ostree/deploy/default/deploy 2>/dev/null | grep . && ! as $1 'podman images' | grep -E 'sway|silverblue'"
    filecaps $1
    desklog | grep -E 'Installing|Deploy|layers|Started desktop|Starting desktop|authselect' | cut -c1-200 | tail; space $1 "installed"
}
# facts <user>: what the system says of itself
facts() {
    in_ $1 'grep -E "^(VARIANT|OSTREE_V)" /etc/os-release; echo "virt: $(systemd-detect-virt); container: $(systemd-detect-virt -c)"; rpm -q bootc ostree systemd sway swaylock swayidle foot flatpak | xargs; cat /proc/cmdline; sudo -n ostree admin status; sudo -n ostree admin config-diff; grep -r systemd_home /etc/pam.d/ | head; pgrep -a "policykit|polkit"; flatpak remotes' 2>&1 | sed 's/^/    /'
    state $1
}
# flat <user> [application]: what flatpaks need, and a real one, from Flathub
flat() {
    check "$1: the sandbox of flatpak works" "in_ $1 'grep \" /proc\" /proc/self/mountinfo | cut -d\" \" -f5; bwrap --ro-bind / / --unshare-user --unshare-pid --proc /proc --dev /dev echo works' | tee /var/t/bw; grep -qx works /var/t/bw"
    check "$1: the document portal runs" "in_ $1 'systemctl --user start xdg-document-portal; systemctl --user is-active xdg-document-portal && grep fuse.portal /proc/self/mountinfo'" || :
    in_ $1 'systemctl --user is-active -q xdg-document-portal' || journalctl -b -o cat --no-pager _UID=$(id -u $1) | grep -iE 'fuse|document' | tail -5
    echo "FACT: $1: failed units inside: $(in_ $1 'systemctl --user --failed --no-legend --plain' | grep . | cut -d' ' -f1 | xargs | grep . || echo none)"; [ "$2" ] || return 0
    time T=900 in_ $1 "flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo && flatpak install --user -y --noninteractive flathub $2" > /var/t/flat 2>&1 || { echo "FACT: $1: $2 could not be installed: $(tail -3 /var/t/flat | xargs)"; awake; return 0; }
    awake; check "$1: a real flatpak runs, $2" "in_ $1 'systemd-run --user --quiet --pipe --wait flatpak run --command=sh $2 -c \"cat /.flatpak-info; echo in the sandbox\"' | tee /var/t/fp; grep -qx 'in the sandbox' /var/t/fp && grep '^name=$2' /var/t/fp"
    in_ $1 "systemd-run --user --quiet flatpak run $2 --idle --force-window"; sleep 10; host shot $1-flatpak; echo "FACT: $1: its window: $(in_ $1 'flatpak ps --columns=application,runtime' | xargs)"; in_ $1 "flatpak kill $2"; space $1 "with a flatpak"
}
# rights <user>: bootc needs CAP_SYS_ADMIN of the container. What that gives, and that the host does not trust the sysroot
rights() {
    local v=/sysroot/ostree/deploy/default; echo "FACT: $1: the rights of a program of the desktop: $(in_ $1 'grep -E "Cap(Eff|Bnd)|Seccomp:" /proc/self/status' | xargs); with sudo: $(in_ $1 'sudo -n grep CapEff /proc/self/status' | xargs)"
    check "$1: with sudo it can mount, and the host does not see it" "in_ $1 'sudo -n sh -c \"mkdir -p /run/m; mount -t tmpfs uhmark /run/m; grep uhmark /proc/self/mountinfo\"' && ! grep -l uhmark /proc/1/mountinfo; in_ $1 'sudo -n umount /run/m'"
    check "$1: it cannot change the kernel's settings, nor see its log" "! in_ $1 'sudo -n sh -c \"echo x > /proc/sys/kernel/core_pattern\"' && ! in_ $1 'sudo -n dmesg | grep .'"
    in_ $1 "sudo -n sh -c 'mv $v/var $v/var2 && ln -s ../../../../.config $v/var'"; check "$1: a link to the host's side of the home, planted in the sysroot, is refused" "! as $1 '/etc/desktop/desktop start desktop' && as $1 '/etc/desktop/desktop start desktop' 2>&1 | grep 'leads out'"
    in_ $1 "sudo -n sh -c 'unlink $v/var && mv $v/var2 $v/var'"; check "$1: and without it all is well" "as $1 '/etc/desktop/desktop start desktop'"
}
# first <user>: version 1 runs, the registry gets version 2
first() {
    echo "--- bootc, for real"; in_ $1 "printf '[[registry]]\nlocation=\"${R%%/*}\"\ninsecure=true\n' | sudo -n tee /etc/containers/registries.conf.d/t.conf" # this registry has no TLS
    check "$1: bootc says that the image is booted" "is $1 booted v1 && [ \"\$(f booted image)\" = $R:latest ]"; [ "$(f booted image)" ] || in_ $1 'sudo -n bootc status; ls -la /run/ostree-booted /sysroot /boot'
    line 'sudo bootc status'; host shot bootc
    check "$1: bootc upgrade, nothing new" "in_ $1 'sudo -n bootc upgrade' | tee /var/t/up; grep -E 'No (changes|update)' /var/t/up"
    in_ $1 'sudo -n sh -c "echo \"# mine\" >> /etc/profile"'; skopeo copy -q docker://$R:v2 docker://$R:latest; awake
    check "$1: bootc upgrade gets version 2" "T=600 in_ $1 'time sudo -n bootc upgrade'"; check "$1: it is staged, and version 1 still runs" "is $1 staged v2 && ver $1 1"; awake
}
# next <user>: the logins after it
next() {
    if enter $1 sway $1-2; then
        check "$1: the next login is version 2, and version 1 is the one to roll back to" "ver $1 2 && is $1 booted v2 && is $1 rollback v1"
        check "$1: /etc has the news and what the user changed, /var is kept" "in_ $1 'cat /etc/new /etc/mine /var/mine; tail -1 /etc/profile' | xargs | tee /var/t/c4; grep -x '2 $1 $1 # mine' /var/t/c4"; space $1 "two versions"
        ckunit; awake
        check "$1: bootc rollback" "in_ $1 'sudo -n bootc rollback'"; out $1; closes $1 "after version 2"; greets "after version 2"
    else greeterwhy; again; fi
    if enter $1 sway $1-3; then
        check "$1: version 1 again" "ver $1 1 && is $1 booted v1"
        check "$1: a switch to an image that does not exist changes nothing" "! in_ $1 'sudo -n bootc switch $R:none' && is $1 booted v1 && [ -z \"\$(f staged image)\" ]"
        check "$1: bootc switch to another tag" "T=600 in_ $1 'sudo -n bootc switch $R:v2' && is $1 staged v2 && [ \"\$(f staged image)\" = $R:v2 ]"; out $1; closes $1 "after the switch"; greets "after the switch"
    else greeterwhy; again; fi
}
# stock <user>: the default of the base, by its real name
stock() {
    echo "--- a stock image: $1"; st $1; check "$1: runs the stock image" "grep -A40 '^  booted:' /var/t/st | grep -F silverblue"
    check "$1: bootc upgrade works" "T=900 in_ $1 'sudo -n bootc upgrade' | tee /var/t/up; grep -E 'No (changes|update)|Queued' /var/t/up"
}
desklog() { journalctl -b --no-pager -o short-monotonic --since "${2:-today}" _SYSTEMD_USER_UNIT=desktop.service + SYSLOG_IDENTIFIER=desktop | grep -v " syncfs" | cut -c1-600 | tail -${1:-200}; } # by unit: the install runs as subordinate IDs, so _UID=<the user> hides what it says
# filecaps <user>: which programs of their system ask for capabilities
filecaps() { echo "FACT: $1: file capabilities: $(getcap -r /home/$1.host/system/sysroot/ostree/deploy/default/deploy/*.?/usr 2> /dev/null | sed "s|.*deploy/[^/]*||" | sort -u | tr "\n" ";")"; }
# installwhy <user>: why there is no system yet. Opens the home if it has to
installwhy() {
    echo "--- the whole journal of desktop.service"; desklog 300 "$t0"; [ "$(at $1)" = active ] || homectl activate $1 < /dev/null; systemctl start user@$(id -u $1)
    local s=/home/$1.host/system/sysroot; df -h /home/$1.host; df -i /home/$1.host | tail -1; ls -la /home/$1.host; [ ! -d $s.new ] || { echo "left in sysroot.new"; du -sh $s.new; ls -la $s.new $s.new/ostree $s.new/ostree/deploy/default/deploy; cat $s.new/ostree/repo/config; }
    [ ! -d $s ] || filecaps $1
    [ -d $s ] || [ "$byhand" ] || { byhand=1; echo "--- the install once more, by hand"; as $1 "cd /; time RUST_LOG=info RUST_BACKTRACE=1 /etc/desktop/desktop install '$(want $1)'" > /var/t/byhand 2>&1; echo "exit $?"; tail -c 9000 /var/t/byhand | tr '\r' '\n' | cut -c1-600; denied; }
}
# labels <image>: the script of the base, for the image of a user
labels() {
    check "labels: the script of the base takes $1" "/etc/desktop/desktop labels $1; cat /etc/desktop/desktop.cil"; local t; t=$(sed -n "3s/(type \([^)]*\)).*/\1/p" /etc/desktop/desktop.cil)
    [ "$t" ] || { echo "FACT: labels: the host knows them all"; return 0; }
    chc() { as ua "touch ~/label; unshare -r chcon -t $t ~/label; r=\$?; ls -Z ~/label; rm ~/label; exit \$r"; }; check "labels: a user can write $t" chc
    echo "FACT: labels: semanage.conf: $(grep -vE "^(#|$)" /etc/selinux/semanage.conf | xargs)"; sed -n 3p /etc/desktop/desktop.cil > /var/t/later.cil
    check "labels: if a later policy of the host has $t too, it can still be built" "semodule -i /var/t/later.cil && semodule -N --refresh && semodule -l | grep -E 'later|desktop'"; semodule -r later
    check "labels: without them the policy is as before" "semodule -r desktop && ! chc && semodule -i /etc/desktop/desktop.cil && chc"
}
# lacks <image>: how many of its labels the host does not know, module included. Changes nothing
lacks() {
    local t; podman pull -q $1; podman run --rm --network none --entrypoint sh $1 -c "cat /etc/selinux/*/contexts/files/file_contexts" | grep -oE "object_r:[a-zA-Z0-9_]+" | cut -d: -f2 | sort -u > /var/t/lacks
    podman rmi $1
    while read -r t; do printf %s "system_u:object_r:$t:s0" 2> /dev/null > /sys/fs/selinux/context || echo $t; done < /var/t/lacks 2> /dev/null > /var/t/lacks.new; echo "FACT: labels: $1 has $(wc -l < /var/t/lacks), the host does not know $(wc -l < /var/t/lacks.new): $(head -80 /var/t/lacks.new | xargs)"
}
