# mode old: a host with the version before `base`, one update, a restart: is there a login screen? No user is needed for that
REPO=10.0.2.2:5000/isolated
state() { ls -la /var/lib/desktop /var/lib/desktop/base 2>&1 | head -30; cat /etc/desktop/from; podman images; }
fin() { systemctl --failed --no-legend --plain; echo "##### all done"; sync; systemctl poweroff; sleep 60; }
screen() { for i in $(seq 200); do ! greeting > /dev/null || break; sleep 3; done; echo "FACT: $1: after $(cut -d. -f1 /proc/uptime) s of uptime"; greets "$1" || greeterwhy; }
if [ ! -e /var/t/ready ]; then
    check "the old version is set up" "podman run --rm --security-opt label=disable -v /etc:/host/etc 10.0.2.2:5000/old:host && restorecon -R /etc/desktop /etc/containers && /etc/desktop/desktop setup 2>&1 | tail -3"
    echo $REPO > /etc/desktop/from; echo 'export WLR_RENDERER=pixman GSK_RENDERER=cairo' > /etc/profile.d/vm.sh; mkdir -p /etc/containers/systemd/greetd.container.d
    printf '[Container]\nVolume=/etc/profile.d/vm.sh:/etc/profile.d/vm.sh:ro\nEnvironment=WLR_RENDERER=pixman GSK_RENDERER=cairo\n' > /etc/containers/systemd/greetd.container.d/vm.conf; restorecon -R /etc/containers /etc/profile.d; systemctl daemon-reload
    check "it is the old one" "grep -q localhost/greetd /etc/containers/systemd/greetd.container && [ ! -e /var/lib/desktop/base ]"; state
    systemctl start desktop-update; check "one update by the unit ends well" "systemctl show -P Result desktop-update | grep -x success"; journalctl -b -o cat -u desktop-update | tail -20 | cut -c1-200
    check "as feared: the new login screen, and no base" "grep -q desktop/base /etc/containers/systemd/greetd.container && [ ! -e /var/lib/desktop/base/usr ]"; state
    touch /var/t/ready; sync; systemctl reboot; sleep 90
elif [ ! -e /var/t/again ]; then
    screen "after one update"; journalctl -b -o short-monotonic --no-pager -u greetd | head -30 | cut -c1-220; state; touch /var/t/again; sync; systemctl reboot; sleep 90
else
    screen "after one more restart"; check "a second update finds nothing to do" "/etc/desktop/desktop update 2>&1 | tail -5; [ ! -e /var/lib/desktop/base.new ]"; denied; fin
fi
