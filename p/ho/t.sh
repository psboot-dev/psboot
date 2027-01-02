ok() { local w=$1; shift; if eval "$*"; then echo "PASS: $w"; else echo "FAIL: $w"; fi; }
sleep 10; export NEWPASSWORD=Korvid-71-lamprey-oak PASSWORD=Korvid-71-lamprey-oak; time timeout 200 bash -x /etc/nixos/home.sh alice 3G < /dev/null 2>&1 | tr '\r' '\n'
homectl activate alice; h=/home/alice.host/home; ls -la $h $h/Documents; stat -c '%U %a %n' $h $h/Documents/a
ok "the files are in the new home, without the caches" '[ "$(cat /home/alice/Documents/a)" = hello ] && [ $(stat -c %U $h/Documents/a) = alice ] && [ ! -e $h/.cache/b ] && [ ! -e $h/.local/share/containers ]'
homectl deactivate alice; homectl inspect alice --no-pager | head -40; ls -la /home
journalctl -b -u greetd -u systemd-homed --no-pager | tail -40; ls -l /dev/dri
systemctl --failed --no-legend --plain; echo "all done"; sync; systemctl poweroff
