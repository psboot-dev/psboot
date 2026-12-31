#!/bin/sh
# psboot's source RPM of packaging/source.sh's files, for COPR or rpmbuild --rebuild without network.
# Usage: packaging/rpm/srpm.sh <outdir>   (needs what source.sh needs, and rpmbuild)
set -eu
mkdir -p "$1"
out=$(realpath "$1")
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
sh "$(dirname "$0")/../source.sh" "$t" rpm
rpmbuild -bs --define "_sourcedir $t" --define "_srcrpmdir $out" "$t/psboot.spec"
