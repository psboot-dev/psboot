# In the VM: NixOS "one" started by psboot, a switch to "two", back to "one", and a start of each
cd /var/t; n=$(cat n 2>/dev/null || echo 0); n=$((n + 1)); echo $n > n; sync
ok() { local w=$1; shift; if eval "$*"; then echo "PASS: $w"; else echo "FAIL: $w"; fi; }
echo "--- start $n: $(hostname), up $(cut -d' ' -f1 /proc/uptime) s"; cat /proc/cmdline; findmnt -no SOURCE,OPTIONS /; systemctl --failed --no-legend --plain
ok "$n: no unit failed" '[ -z "$(systemctl --failed --no-legend --plain)" ]'
ls -d /sys/firmware/efi && { ls /sys/firmware/efi/efivars | grep ^Loader; bootctl status --no-pager 2>&1 | head -40; }
p=/nix/var/nix/profiles/system
case $n in
1) ok "psboot starts one" '[ $(hostname) = one ]'; nix-env -p $p --set $(cat two); $(cat two)/bin/switch-to-configuration boot ;;
2) ok "after the update, two" '[ $(hostname) = two ]'; nix-env -p $p --rollback; $p/bin/switch-to-configuration boot ;;
3) ok "after the rollback, one" '[ $(hostname) = one ]'; bootctl set-oneshot nixos-generation-2.conf ;;
4) ok "asked for once by name, generation 2" '[ $(hostname) = two ]' ;;
5) ok "then the default again" '[ $(hostname) = one ]' ;;
esac
head -50 /boot/loader/entries/*; ls -la /boot
ok "$n: entries name files that are there" 'for f in $(sed -n "s/^\(linux\|initrd\) //p" /boot/loader/entries/*.conf); do [ -e $f ] || exit 1; done'
[ $n -lt 5 ] || { echo "##### all done"; sync; systemctl poweroff; exit; }
sync; systemctl reboot
