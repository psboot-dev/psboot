# Sourced by guest.sh: run 13, polkit with polkit-pidfd.patch on both sides, so that run0 inside can ask on the terminal
# phost: build the polkitd of the host; puse: run it, or stay with Fedora's
phost() {
    mkdir -p /var/lib/polkit-test
    for i in 1 2 3; do podman pull -q quay.io/fedora/fedora:45 && break; sleep 15; done > /dev/null 2>&1
    timeout 1000 podman run --rm --security-opt label=disable -v $d:/p:ro -v /var/lib/polkit-test:/out quay.io/fedora/fedora:45 bash /p/polkit/host.sh "$(rpm -q --qf '%{VERSION}-%{RELEASE}' polkit)" > /var/t/phost.log 2>&1; echo "the host's polkitd: exit $?"
}
puse() {
    local n=/var/lib/polkit-test/polkitd f=/etc/systemd/system/polkit.service.d/vm.conf o r=0
    if [ -x $n ]; then grep '^built from' /var/t/phost.log; else echo "FACT: polkit: the host's polkitd was not built, stays Fedora's"; cat /var/t/phost.log; return; fi
    o=$(sed -n 's/^ExecStart=\(\/[^ ]*\).*/\1/p' $f); chcon --reference=$o $n; cp $f /var/t/vm.conf; sed -i "s|^ExecStart=/[^ ]*|ExecStart=$n|" $f; systemctl daemon-reload; systemctl restart polkit
    sleep 2; systemctl is-active polkit && pkcheck --action-id org.freedesktop.policykit.exec --process $$ || r=1
    ps -o pid,user,context,args -C polkitd; ls -lZ $o $n
    if [ $r = 0 ]; then echo "PASS: polkit: the patched polkitd answers"; echo "HOST: only for run 13: $n, and ExecStart= in $f"
    else echo "FAIL: polkit: the patched polkitd answers"; journalctl -b -o cat -u polkit | tail -20; denied; cat /var/t/vm.conf > $f; systemctl daemon-reload; systemctl restart polkit; echo "FACT: polkit: back to Fedora's: $(systemctl is-active polkit)"; fi
}
# pguest <user>: their image, then the patched pkttyagent on top of it
pguest() {
    local r; mkdir -p /home/$1.host/polkit; cp $d/polkit/Containerfile $d/polkit-pidfd.patch /home/$1.host/polkit/; chown -R $1: /home/$1.host/polkit
    as $1 'podman tag desktop desktop:plain && time podman build -t desktop ~/polkit' > /var/t/pguest.log 2>&1; r=$?; echo "$1, patched image: exit $r"
    [ $r != 0 ] || as $1 'podman image prune -f > /dev/null; time podman create --userns keep-id:size=65534 --name warm desktop true; podman rm warm' > /var/t/$1.warm 2>&1
    return $r
}
pguestlog() { if grep -q '^real' /var/t/pguest.log && as $1 '[ "$(podman image inspect -f "{{.Id}}" desktop)" != "$(podman image inspect -f "{{.Id}}" desktop:plain)" ]'; then echo "PASS: polkit: $1 has the patched image"; tail -4 /var/t/pguest.log; else echo "FAIL: polkit: $1 has the patched image"; cat /var/t/pguest.log; fi; }
# ttyroot <user>: a terminal is open, hostroot ran before, with the dialog. Now without its agent: does the terminal ask
ttyroot() {
    echo "--- host root from inside, on the terminal: $1"; in_ $1 'dpkg -V 2>/dev/null | grep -iE "pkttyagent|polkit"; pkttyagent --version'
    pkill -u $1 -f polkit-mate; sleep 2; echo "FACT: tty, $1: agents with a window left: $(pgrep -u $1 -af 'polkit-(mate|gnome|kde)' || echo none)"
    local f=/var/t/by-run0-$1-tty n a; a="run0 sh -c '(grep ^ID= /etc/os-release; id -u; pwd; tty) > $f"
    homectl update $1 --member-of= < /dev/null; echo "wheel: $(getent group wheel)"; r0 $1 ttyno "$a-no'" $f-no
    homectl update $1 --member-of=wheel < /dev/null; echo "wheel: $(getent group wheel)"; pw=wrong1 r0 $1 ttywrong "$a-wrong'" $f-wrong
    r0 $1 ttyyes "$a-yes'" $f-yes
    for n in no wrong yes; do echo "FACT: tty, $1, $n (no: not in wheel; wrong: a wrong password; yes: in wheel, the right one): asked on the terminal: $(grep -c 'AUTHENTICATING FOR' /home/$1/tty$n.tty) times; $(grep -qx 0 $f-$n 2>/dev/null && echo 'host root' || echo refused)"; done
    check "$1: on the terminal, host root for wheel with the right password, and for nobody else" "grep -q 'AUTHENTICATING FOR' /home/$1/ttyyes.tty && grep -qx 0 $f-yes && [ ! -e $f-no ] && [ ! -e $f-wrong ]"
}
