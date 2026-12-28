exec > /dev/ttyS1 2>&1
export HOME=/root PATH=/usr/sbin:/usr/bin
s=$(cat /var/t/stage 2>/dev/null || echo 1)
image() { bootc status --format json | jq -r '.status.booted.image.image.image'; }
end() { echo "##### all done: $1"; sync; systemctl poweroff; exit; }
next() { echo "$1" > /var/t/stage; sync; systemctl reboot; exit; }
echo "##### stage $s: two=$(cat /usr/share/two 2>/dev/null) $(getenforce) $(systemctl --version | head -1) $(bootc --version) $(image)"
findmnt -no SOURCE,FSTYPE,OPTIONS / | cut -c1-160
if [ "$s" != 1 ]; then
    ls -ldZ /nix || { journalctl -b -o cat | grep -i "credential\|bootc-ext\|parse-etc\|debug-gen" | head; ls -l /run/credentials/@system; end "no /nix in stage $s"; }
    mkdir -p /var/nix && mount --bind /var/nix /nix && touch /nix/$s && echo "nix has $(ls /nix | xargs)"
    touch /x 2>/dev/null && echo "ROOT WRITABLE" || echo "root read-only"
    # a system extension on top
    x=/run/extensions/t; mkdir -p $x/usr/lib/extension-release.d; echo ID=_any > $x/usr/lib/extension-release.d/extension-release.t; echo hi > $x/usr/lib/from-ext
    chcon -R --reference=/usr $x/usr; systemd-sysext refresh; echo "extension: $(cat /usr/lib/from-ext)"; systemd-sysext unmerge
    echo "denials: $(journalctl -b -o cat | grep 'avc:  denied' | grep -vc 'permissive=1')"; journalctl -b -o cat | grep 'avc:  denied' | head -5
    echo "failed: $(systemctl list-units --failed --no-legend --plain | xargs)"
fi
case $s in
1) ls -d /nix; sh /var/t/bootc-ext mkdir /nix || end "not set up"; next 2 ;;
2) sh /var/t/bootc-ext switch 10.0.2.2:5000/t:2 || end "switch fails"; next 3 ;;
3) [ "$(image)" = 10.0.2.2:5000/t:2 ] || end "not switched"; bootc rollback || end "rollback fails"; next 4 ;;
4) [ "$(image)" = 10.0.2.2:5000/t:1 ] || end "not rolled back"; end works ;;
esac
