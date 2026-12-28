#!/bin/sh
# In the initramfs: the directories named in the file beside this one, at the top of the root on $1, else /sysroot.
root=${1:-/sysroot} work=/run/bootc-ext-mkdir
read -r names < "${0%/*}/names"
new=
for d in $names; do [ -d "$root/$d" ] || new="$new $d"; done
[ "$new" ] || exit 0
# The mount on top, and the directories with mounts of their own or below, with /usr and /opt: system extensions' overlay
# cannot be on one that is on another.
from="usr opt"
while read -r s t f o _; do
    case $t in
        "$root") src=$s type=$f opts=$o ;;
        "$root"/*)
            d=${t#"$root"/} d=${d%%/*}
            case " $from " in *" $d "*) ;; *) from="$from $d" ;; esac
            ;;
    esac
done < /proc/mounts

make() {
    made=0
    for d in $new; do mkdir -p "$1/$d" || made=1; done
    return $made
}
case $type,$opts, in
    overlay,ro,* | erofs,* | squashfs,*) ;;
    *,ro,*) # mounted so until the system's fstab is read, else on a device that is read-only itself
        if mount -o remount,rw "$root"; then
            make "$root"
            mount -o remount,ro "$root"
            exit $made
        fi
        ;;
    *) make "$root"; exit ;;
esac

set -e
mkdir -p $work/top $work/root
make $work/top
# Named as the root's own, which bootc reads the image from.
mount -t overlay -o "ro,lowerdir=$root:$work/top" "$src" $work/root
for d in $from; do
    [ -L "$root/$d" ] || [ ! -d "$root/$d" ] || mount --rbind "$root/$d" "$work/root/$d"
done
mount --rbind $work/root "$root"
mount --make-rprivate $work/root
umount -l $work/root
