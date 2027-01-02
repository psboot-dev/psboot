# Sourced by guest.sh, mode update: "bootc upgrade" on the host brings new containers; ua, with sway, is logged in meanwhile. p/run.sh has put a newer host image into the registry
ids() { for i in gdm cockpit; do echo "$i $(podman inspect -f '{{.Image}}' $i | cut -c1-12) of $(podman image inspect -f '{{.Id}} {{index .RepoTags}}' localhost/$i localhost/$i:before 2> /dev/null | cut -c1-12 | xargs)"; done; echo "base $(inode)"; cat /var/lib/desktop/base.digest; ls -la /var/lib/desktop; }
inode() { stat -c %i /var/lib/desktop/base$1; }
image() { podman image inspect -f '{{.Id}}' localhost/$1; }
runs() { podman inspect -f '{{.Image}}' $1; }
plays() { cp /var/t/tone$1.wav /home/ua/t.wav; chown ua: /home/ua/t.wav; check "ua, $2: sound" "as ua 'systemctl --user is-active sound.service'; T=40 in_ ua 'pw-play ~/t.wav'"; }
updated() { # what the unit did
    for i in $(seq 180); do [ -e /var/lib/desktop/unfinished ] || break; sleep 5; [ $((i % 24)) != 0 ] || echo "still at it: $(journalctl -b -o cat --no-pager -u desktop-update | tail -1 | cut -c1-150)"; done
    systemctl show desktop-update.service -p Result -p ActiveState -p ExecMainStartTimestamp -p ExecMainExitTimestamp -p TriggeredBy
    check "$1: desktop-update.service ran to its end" "[ ! -e /var/lib/desktop/unfinished ] && [ \"\$(systemctl show -P Result desktop-update)\" = success ]" || :
    [ ! -e /var/lib/desktop/unfinished ] || { journalctl -b --no-pager -u desktop-update -u desktop-update.path | tail -40 | cut -c1-250; denied; }
    ids; podman images -a; df -h /var | tail -1
}
prepare() {
    swayimage; user ua 14G sway $I; check "gnome-lock ran to its end" "/etc/desktop/desktop gnome-lock > /var/t/gdm.log 2>&1 || { tail -20 /var/t/gdm.log; false; }"
    echo $I > /var/t/choice; check "setup has not started an update by itself" "systemctl is-active desktop-update.path desktop-update.timer && ! journalctl -b -o cat -u desktop-update.service | grep ."; systemctl list-timers --no-pager desktop-update.timer
    away ua "before the first login"; ids; inode > /var/t/first; echo $REPO-2 > /etc/desktop/from; echo 1 > /var/t/phase; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
end() { systemctl --failed --no-legend --plain; denied; echo "##### all done"; sync; systemctl poweroff; sleep 60; }
run() {
    shots=0 rk=0; phase=$(cat /var/t/phase); echo "--- phase $phase"; chmod a+r /var/t/*.wav; ids; greets "phase $phase" || { greeterwhy; end; }
    TRIES=250 enter ua sway ua-$phase || end
    sleep 6; phase$phase; end
}
phase1() {
    plays 1000 "before"; p=$(pgrep -u ua -x sway); g=$(inode)
    check "the host is the first version" "bootc status --booted; [ ! -e /usr/share/host-2 ]"; [ -e /run/ostree/staged-deployment ] && echo "staged already"
    check "bootc upgrade" "bootc upgrade 2>&1 | tail -5; ls -l /run/ostree/staged-deployment"; sleep 5
    check "it started the update of the containers" "systemctl is-active desktop-update.service | grep activating; ls /var/lib/desktop/unfinished"
    t=$SECONDS; updated "with bootc upgrade"; echo "FACT: the update of all containers took $((SECONDS - t)) s"
    check "there are new ones, and the old ones still run" "[ $g = \$(inode) ] && [ \$(runs gdm) != \$(image gdm) ] && [ \$(runs cockpit) != \$(image cockpit) ] && [ -d /var/lib/desktop/base.new ]"
    awake; check "the desktop went on" "[ \"\$(pgrep -u ua -x sway)\" = $p ]"; host key meta_l-ret; sleep 5; line 'cp /etc/os-release typed'; typed ua typed; plays 1500 "after the update"
    inode .new > /var/t/new; out ua; closes ua "after the update"
    echo "--- once more, and the machine restarts in the middle"; systemctl start --no-block desktop-update; sleep 25; ls /var/lib/desktop; echo 2 > /var/t/phase; sync; systemctl reboot; sleep 90
}
phase2() {
    check "the host is the second version" "ls /usr/share/host-2"; check "the login screen is the new one, the sound too" "[ \$(inode) = \$(cat /var/t/new) ] && [ -d /var/lib/desktop/base.old ]"
    check "the update that was cut off goes on" "journalctl -b -o short-monotonic --no-pager -u desktop-update | head -5 | cut -c1-150 | grep ."; updated "after the restart"
    plays 2000 "with new containers"; out ua; closes ua "with new containers"; inode > /var/t/before
    check "update back" "/etc/desktop/desktop back"; echo 3 > /var/t/phase; sync; systemctl reboot; sleep 90
}
phase3() { check "the ones before are back" "[ \$(inode) = \$(cat /var/t/first) ]"; plays 2500 "with those before"; out ua; closes ua "at the end"; }
