# shellcheck shell=bash
# By the system's bash, its init script "$1": the bundle's files are in the /run that made when it starts systemd.
run="${0%/psboot-kernel/*}"
exec() {
	for f in "$run"/*; do
		[ "$f" = "$run/psboot-kernel" ] || cp -a "$f" /run/
	done
	mkdir /run/psboot-kernel
	mount --bind "$run/psboot-kernel" /run/psboot-kernel
	# bash has start.sh open.
	umount -l "$run"
	rmdir "$run"
	# Before any unit: this system's own load modules without waiting for psboot-kernel.service.
	"$BASH" /run/psboot-kernel/os.sh || :
	builtin exec "$@"
}
# shellcheck source=/dev/null
. "$1"
