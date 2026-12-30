#!/bin/sh
# On x86_64: gcc, and the libraries that static C programs take in, for every x86-64 CPU. The runner has Ubuntu's
# amd64v3 packages: their gcc builds for a CPU with AVX2 (2013) by default, and their libc.a and libgcc.a need one.
# Usage: .github/baseline.sh, after apt.sh's last install
set -eu
[ "$(uname -m)" = x86_64 ] || exit 0
echo 'APT::Architecture-Variants "";' | sudo tee /etc/apt/apt.conf.d/99zz-baseline > /dev/null
sudo apt-get update -qq
v=$(gcc -dumpversion)
log=$(mktemp)
# shellcheck disable=SC2024,SC2046 # the log is ours; a list of packages
sudo apt-get install -y -qq --reinstall --allow-downgrades $(dpkg-query -W -f '${Architecture-Variant} ${Package}\n' |
    sed -nE "s/^amd64v3 ((gcc|cpp)-$v(-x86-64-linux-gnu)?|libgcc-$v-dev|musl.*|lib(c6|nl-3|nl-genl-3|ssl|zstd)-dev|zlib1g-dev)$/\1/p") \
    > "$log" 2>&1 || { cat "$log"; exit 1; }
march=$(gcc -Q --help=target | awk '$1 == "-march=" { print $2 }')
[ "$march" = x86-64 ] || { echo "gcc builds for $march" >&2; exit 1; }
