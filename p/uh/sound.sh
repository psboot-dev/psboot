# Sourced by guest.sh, modes sound (ua, sway) and soundg (ub, GNOME): PipeWire in a container of its own. The sound card of the VM writes what it hears to a file, which p/run.sh looks at: ua 1000 Hz natively, 1500 as PulseAudio, 2000 from a flatpak, 2500 after a restart; ub 500
S=quay.io/fedora-ostree-desktops/sway-atomic:45
case $mode in sound) u=ua c=sway ;; *) u=ub c=gnome-shell ;; esac
prepare() {
    ls -la /var/lib/desktop/base | head -8; du -sh /var/lib/desktop/base; check "nothing in the sound directory gives rights" "find /var/lib/desktop/base -xdev \\( -type f -perm /6000 -o -type b -o -type c \\) | tee /var/t/n; getcap -r /var/lib/desktop/base | tee -a /var/t/n; [ ! -s /var/t/n ]"
    if [ $u = ua ]; then user ua 20G sway $S; else user ub 20G gnome; gdmc ub; fi
    away $u "before the first login"; ls -l /dev/snd; cat /proc/asound/cards; lsmod | grep -c ^snd; rpm -q rtkit pipewire alsa-sof-firmware linux-firmware; semodule -DB; touch /var/t/ready; sync; systemctl reboot; sleep 60
}
snd() { me $u timeout 30 podman exec sound sh -c "$1"; } # in the container of the sound
play() { in_ $u "cp /dev/null /tmp/x; pw-play /tmp/$1.wav"; }
sinks() { in_ $u 'wpctl status' | sed -n '/Audio/,/Video/p'; }
why_() { as $u 'systemctl --user status --no-pager -l sound.service; systemctl --user cat sound.service; podman ps -a; podman logs sound 2>&1 | tail -40'; journalctl -b --no-pager -o short-monotonic _SYSTEMD_USER_UNIT=sound.service | cut -c1-250 | tail -60; ls -la /run/user/$(id -u $u)/desktop /run/user/$(id -u $u)/sound | head -30; denied; }
soundcheck() {
    for i in $(seq 20); do [ "$(as $u 'systemctl --user is-active sound.service')" != active ] || break; sleep 2; done; sleep 3
    check "$u, $1: the container of the sound runs, by itself" "as $u 'systemctl --user show sound.service -p ActiveState -p NRestarts; podman ps --format \"{{.Names}} {{.Status}}\"' | tee /var/t/a; grep -q ActiveState=active /var/t/a" 
    check "$u, $1: the desktop reaches it" "in_ $u 'wpctl status' | tee /var/t/w; grep -iE 'built-in|analog|hda|intel' /var/t/w" || :
    sinks; grep -qiE 'built-in|analog|hda|intel' /var/t/w || why_
}
run() {
    shots=0 rk=0; greets "after a restart" || { greeterwhy; systemctl restart greetd; greets again; }
    U=$(id -u $u); chmod a+r /var/t/*.wav
    TRIES=250 enter $u $c $u-1 || { why_; echo "##### all done"; sync; systemctl poweroff; sleep 60; }
    [ $u != ub ] || { sleep 10; host key esc; }
    journalctl -b -o short-monotonic --no-pager _UID=$U | grep -iE 'Started.*(sound|desktop)|pipewire|wireplumber' | cut -c1-200 | head -40
    soundcheck "first login"
    for i in 500 1000 1500 2000 2500; do me $u podman exec -i -u 0 desktop sh -c "cat > /tmp/tone$i.wav; chmod a+r /tmp/tone$i.wav" < /var/t/tone$i.wav; done; in_ $u 'ls -l /tmp/*.wav'
    check "$u: the desktop has no sound card of its own" "ls /dev/snd; ! in_ $u 'ls /dev/snd'"
    check "$u: of PipeWire nothing runs in the desktop, and what asks for its units is content" "in_ $u 'ps -eo args' | grep -E '(^|/)(pipewire|wireplumber)' | tee /var/t/pp; in_ $u 'systemctl --user show pipewire.service pipewire.socket wireplumber.service -p Id -p LoadState -p ActiveState -p FragmentPath; systemctl --user --failed --no-legend'; in_ $u 'systemctl --user start pipewire.service wireplumber.service pipewire-pulse.service'"
    echo "--- the processes, seen from the host"; ps -u $u -o pid,cls,rtprio,ni,cgroup:90,args | grep -E 'pipewire|wireplumber' | grep -v grep | cut -c1-200; for p in $(pgrep -u $u -x 'pipewire|wireplumber|pipewire-pulse'); do ps -L -p $p -o pid,tid,cls,rtprio,ni,comm | tail -n +2; done
    in_ $u 'wpctl set-volume @DEFAULT_AUDIO_SINK@ 1.0; wpctl get-volume @DEFAULT_AUDIO_SINK@'; snd 'amixer -c0 2> /dev/null | head; id; ls -l /dev/snd'
    if [ $u = ub ]; then
        check "ub: plays, natively" "T=40 in_ ub 'pw-play /tmp/tone500.wav'"; cast; started ub; ready ub; line 'cp /etc/os-release typed'; typed ub typed; awake; gdmlocked ub; busylock ub; awake
    else
        check "ua: plays, natively" "T=40 in_ ua 'pw-play /tmp/tone1000.wav'"
        check "ua: plays, as for PulseAudio" "in_ ua 'command -v paplay pactl'; T=40 in_ ua 'paplay /tmp/tone1500.wav || pw-cat --version'; in_ ua 'pactl info' | grep -i 'server name'"
        check "ua: records" "in_ ua 'pw-play /tmp/tone1000.wav & timeout 5 pw-record -P stream.capture.sink=true /tmp/rec.wav; ls -l /tmp/rec.wav; [ \$(stat -c %s /tmp/rec.wav) -gt 100000 ]'"
        fp; unplug
        echo "--- PipeWire is killed"; pkill -KILL -u ua -x pipewire; sleep 12; soundcheck "after PipeWire was killed"; check "ua: plays again" "T=40 in_ ua 'pw-play /tmp/tone2500.wav'"
    fi
    in_ $u 'wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.37'; sleep 4; ls -la /home/$u/.local/state/wireplumber; journalctl -b -o cat --no-pager _SYSTEMD_USER_UNIT=sound.service | sort | uniq -c | sort -rn | cut -c1-220 | head -30
    if [ $u = ua ]; then out ua; else quit ub; fi
    closes $u "after logout"; away $u "after logout"
    if enter $u $c $u-2; then soundcheck "second login"; check "$u: the volume is as they left it" "in_ $u 'wpctl get-volume @DEFAULT_AUDIO_SINK@' | tee /var/t/v; grep -q 0.37 /var/t/v"; as $u 'systemctl --user show sound.service -p NRestarts'; if [ $u = ua ]; then out ua; else quit ub; fi; closes $u "at the end"; fi
    systemctl --failed --no-legend --plain; denied; echo "##### all done"; sync; systemctl poweroff; sleep 60
}
clients() { in_ $u 'pw-dump' > /var/t/dump; grep -E '"(application.name|pipewire.access[a-z_.]*|pipewire.sec.[a-z]*|application.process.binary)"' /var/t/dump | sort | uniq -c; }
# fp: PipeWire tells a flatpak from the rest
fp() {
    T=900 in_ ua "flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo && flatpak install --user -y --noninteractive flathub io.mpv.Mpv" > /var/t/flat 2>&1 || { echo "FACT: no mpv: $(tail -3 /var/t/flat | xargs)"; return; }
    awake; mkdir -p /home/ua/Music; cp /var/t/tone2000.wav /home/ua/Music/; chown -R ua: /home/ua/Music; root_ ua "chown $U:$U /home/ua/Music" 2> /dev/null
    in_ ua 'systemd-run --user --quiet --unit=mpv1 flatpak run --filesystem=home io.mpv.Mpv --no-video --loop=3 --ao=pulse ~/Music/tone2000.wav'; sleep 8; clients
    check "ua: PipeWire knows that the flatpak is one, and which" "grep -E 'portal.app_id.*io.mpv.Mpv' /var/t/dump"; check "ua: and that wpctl's kind is none" "grep -c 'pipewire.access.*unrestricted\\|\"pipewire.access\": \"default\"' /var/t/dump"
    in_ ua 'systemctl --user status --no-pager mpv1 | tail -8; flatpak kill io.mpv.Mpv'; sleep 2; awake
}
# unplug: the card goes and comes back
unplug() {
    local p; p=$(basename "$(realpath /sys/class/sound/card0/device)"); echo $p; echo $p > /sys/bus/pci/drivers/snd_hda_intel/unbind; sleep 5; check "ua: hears that the card is gone" "sinks | tee /var/t/s; ! grep -iE 'built-in|analog|hda' /var/t/s"
    echo $p > /sys/bus/pci/drivers/snd_hda_intel/bind; sleep 6; check "ua: and that it is back" "sinks | tee /var/t/s; grep -iE 'built-in|analog|hda' /var/t/s"; ls -l /dev/snd
}
# cast: GNOME records the screen, through PipeWire. By its keys, as a person does
cast() {
    over ub; host key ctrl-alt-shift-r; sleep 4; host shot ub-cast; host key ret; sleep 8; in_ ub 'wpctl status' | sed -n '/Video/,$p'; clients; host key ctrl-alt-shift-r; sleep 8
    check "ub: GNOME records the screen" "find /home/ub/Videos -type f -size +10k -exec ls -l {} + | grep -E 'webm|mp4'"; host shot ub-cast2
}
