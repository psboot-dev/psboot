# In a container of Fedora: polkitd $1 with the patch, to /out: from Fedora's source, or if that fails from the tag
set -x
dnf install -y -q dnf5-plugins rpm-build git-core patch meson gcc gcc-c++ perl-interpreter gettext-devel expat-devel pam-devel systemd-devel dbus-devel 'pkgconfig(gio-unix-2.0)' 'pkgconfig(duktape)' || exit
mkdir /src; cd /src || exit
{ dnf download --srpm "polkit-$1" || dnf download --srpm polkit; } && rpm -i ./*.src.rpm && { dnf builddep -y -q ~/rpmbuild/SPECS/polkit.spec; rpmbuild -bp --nodeps ~/rpmbuild/SPECS/polkit.spec; }
curl -sSfL "https://github.com/polkit-org/polkit/archive/refs/tags/${1%%-*}.tar.gz" | tar xz
for c in $(find ~/rpmbuild/BUILD /src -name pkttyagent.c); do
    cd "${c%/src/programs/*}" && patch -p1 < /p/polkit-pidfd.patch &&
        meson setup o --prefix=/usr --sysconfdir=/etc --localstatedir=/var -Dos_type=redhat -Dintrospection=false -Dsession_tracking=logind -Dpolkitd_user=polkitd &&
        ninja -C o src/polkitbackend/polkitd && install o/src/polkitbackend/polkitd /out/ && echo "built from $c" && exit
done
exit 1
