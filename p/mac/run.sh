# p/mac/run.sh CONFIGURATION: builds the host for a Mac, with the packages of Aurora's cache
set -ex; df -h / /mnt; cp -r p/mac /tmp/mac; cd /tmp/mac
curl -sSfL https://nixos.org/nix/install -o /tmp/install; sh /tmp/install --daemon --yes > /tmp/nix.log 2>&1 || { tail -30 /tmp/nix.log; exit 1; }
export PATH=$PATH:/nix/var/nix/profiles/default/bin
n() { sudo env PATH=$PATH nix --extra-experimental-features 'nix-command flakes' --option extra-substituters 'https://pkgs.aurorasilicon.org/nixos-aurora/cache https://nixos-selinux.cachix.org' --option extra-trusted-public-keys 'aurora-nixos-1:ZxmPNEWsrzgXai+W+dlTE8cachb1xaatfXKK8X8go14= nixos-selinux.cachix.org-1:wWf/bzd9aI5cugC+gBQiiQVGjwT9FEQwBQdTUmIVLxA=' "$@"; }
n build --no-write-lock-file --dry-run .#nixosConfigurations.$1.config.system.build.toplevel > /tmp/dry 2>&1 || { grep -v '^ *…' /tmp/dry | tail -60; exit 1; }
sed '/will be fetched/,$d' /tmp/dry | tail -150 | cut -c1-160; grep 'will be' /tmp/dry
time n build -L --no-write-lock-file --out-link /tmp/top .#nixosConfigurations.$1.config.system.build.toplevel > /tmp/build.log 2>&1 || { tail -80 /tmp/build.log | cut -c1-300; echo "FAIL: $1"; exit 1; }
echo "PASS: $1 builds"; n path-info -Sh /tmp/top; df -h /; ls /tmp/top/ /tmp/top/etc/desktop /tmp/top/etc/containers/systemd/users; cat /tmp/top/kernel-params
find -L /tmp/top/etc/systemd/user /tmp/top/etc/systemd/system -maxdepth 2 \( -name '*pipewire*' -o -name '*speaker*' -o -name 'greetd*' \) | sort; cat /tmp/top/etc/systemd/user/pipewire.s*
