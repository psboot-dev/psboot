# packaging/rpm/srpm.sh fills these four in from git: the commit, its time and hash, the last release (the workspace's
# version) and whether the commit is that release's own tag.
%global commit 0000000000000000000000000000000000000000
%global snapshot 197001010000g0000000
%global base 0.2.0~pre.0
%global tagged 0
# And these from the tree, for the bundled() Provides: kernel/version, build/versions, uefi/u-boot.rev.
%global kernel 0
%global wpa_supplicant 0
%global busybox 0000000
%global dropbear 0000000
%global uboot 0000000
%global openssl 3.5.10
%global libnl 3.12.0
%global musl 1.2.6
%global musl_sha512 1adad96eddb3a2eb0cacb3e363b0046568925fcdd75cf8b0503f2139df1f693d64730779ca0ce8131b7624ab2d37f4247bb1d3393c523de6e30d2b1d7732555c
# Rusts besides srpm.sh's whose std crates (-Z build-std) it vendors too, EL's:
# <version>:<sha256 of rust-src-<version>.tar.xz>.
%global std_rusts 1.97.1:e9a1e616d04c6845895c827a178b9227f7c7199f3f4a80af81ab3aff7b80156b
%global shortcommit %(c=%{commit}; echo ${c:0:7})
%global busybox_short %(c=%{busybox}; echo ${c:0:7})
%global dropbear_short %(c=%{dropbear}; echo ${c:0:7})
%global uboot_short %(c=%{uboot}; echo ${c:0:7})
%global date %(b=%{snapshot}; echo ${b:0:12})
# The images, plugins and static programs go in as psboot's build makes them: not stripped, no debuginfo.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
# Static links (wpa_supplicant, musl) take no hardening flags meant for shared objects.
%undefine _auto_set_build_flags

Name:           psboot
# A release is its own version, with no build id in psboot either; a commit after it sorts after it and before the next.
%if %{tagged}
Version:        %{base}
%global build_id %{nil}
%else
Version:        %{base}^%{date}g%{shortcommit}
%global build_id %{snapshot}
%endif
Release:        1%{?dist}
Summary:        Boot loader that is a small Linux: boot menu, unified kernel images, plugins
# psbootctl and psboot-build: psboot's code, their crates (`cargo tree -e normal -f '{l}'`), musl and libunwind, and
# psboot-build's keyboard layouts (xkeyboard-config's licences).
License:        Apache-2.0 AND MIT AND HPND AND HPND-sell-variant AND X11 AND X11-distribute-modifications-variant AND MIT-open-group AND xkeyboard-config-Zinoviev AND (Apache-2.0 WITH LLVM-exception) AND (MIT OR Apache-2.0) AND (0BSD OR MIT OR Apache-2.0) AND (MIT OR Zlib OR Apache-2.0) AND (Unlicense OR MIT)
URL:            https://github.com/psboot-dev/psboot
Source0:        psboot-%{commit}.tar.gz
Source1:        psboot-%{commit}-vendor.tar.gz
Source2:        psboot-%{commit}-sources.tar
Source3:        openssl-%{openssl}.tar.gz
Source4:        libnl-%{libnl}.tar.gz
Source5:        musl-%{musl}.tar.gz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo rust rust-src lld
%if 0%{?fedora}
%ifarch x86_64
BuildRequires:  rust-std-static-x86_64-unknown-none
%endif
%endif
# EPEL 9 has no musl: built here, as OpenSSL is.
%if 0%{?rhel} != 9
BuildRequires:  musl-gcc musl-libc-static
%endif
BuildRequires:  gcc gcc-c++ make perl glibc-static
BuildRequires:  bc bison flex elfutils-libelf-devel openssl openssl-devel gnutls-devel libuuid-devel
BuildRequires:  python3
BuildRequires:  gnupg2 git-core kmod cpio zstd xz zip pkgconf-pkg-config systemd-rpm-macros
Requires:       kmod
Recommends:     %{name}-images = %{version}-%{release}
Recommends:     busybox
# srpm.sh: the crates of psbootctl and psboot-build
%if 0%{?rhel} == 9
Provides:       bundled(musl) = %{musl}
%endif

%description
psboot is a boot loader built from a Linux kernel and a small initramfs. It
finds Boot Loader Specification entries and unified kernel images on local
disks and starts the chosen one with kexec. This package has psbootctl, which
installs psboot on the ESP and manages its settings, psboot-build, and the
optional systemd units. Nothing is installed on the ESP and the units stay
disabled until you enable them.

%package images
Summary:        psboot's unified kernel images, plugins and U-Boot shim
# Linux, BusyBox, U-Boot, wpa_supplicant with OpenSSL, libnl and glibc, Dropbear, musl, the fonts, Tux, Simple Icons,
# the keyboard layouts (xkeyboard-config's licences)
# and the crates of psboot, its plugins, stub, winpe and uboot-shim: LICENSES in the package names each.
License:        Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND CC0-1.0 AND CDLA-Permissive-2.0 AND GPL-2.0-only AND GPL-2.0-or-later AND ISC AND LGPL-2.1-only AND LGPL-2.1-or-later AND MIT AND OFL-1.1 AND Zlib AND HPND AND HPND-sell-variant AND X11 AND X11-distribute-modifications-variant AND MIT-open-group AND xkeyboard-config-Zinoviev AND LicenseRef-Fedora-Public-Domain AND (Apache-2.0 WITH LLVM-exception) AND (MIT OR Apache-2.0) AND (0BSD OR MIT OR Apache-2.0) AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND (MIT OR Apache-2.0 OR Zlib) AND (Unlicense OR MIT)
Provides:       bundled(kernel) = %{kernel}
Provides:       bundled(busybox) = 0^git%{busybox_short}
Provides:       bundled(wpa_supplicant) = %{wpa_supplicant}
Provides:       bundled(openssl) = %{openssl}
Provides:       bundled(libnl3) = %{libnl}
Provides:       bundled(dropbear) = 0^git%{dropbear_short}
Provides:       bundled(uboot-tools) = 0^git%{uboot_short}
%if 0%{?rhel} == 9
Provides:       bundled(musl) = %{musl}
%endif
# srpm.sh: the crates of psboot, its plugins, stub, winpe and uboot-shim

%description images
psboot as it goes on an ESP, in /usr/lib/psboot: the standard and minimal
unified kernel images (psboot.efi is the standard one), their kernels and
initramfs images, the plugins, the ESP layout as a zip, and the U-Boot shim
for machines without UEFI. The images are not signed for Secure Boot.

%prep
echo "809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03  %{SOURCE3}" | sha256sum -c
echo "fc51ca7196f1a3f5fdf6ffd3864b50f4f9c02333be28be4eeca057e103c0dd18  %{SOURCE4}" | sha256sum -c
echo "%{musl_sha512}  %{SOURCE5}" | sha512sum -c
%setup -q -n psboot-%{commit} -a 1 -a 2 -a 3 -a 4 -a 5
mkdir -p .cargo-home
cat > .cargo-home/config.toml <<EOT
[source.crates-io]
replace-with = "vendored"
[source.vendored]
directory = "$PWD/vendor"
[net]
offline = true
EOT

%build
# No git above this tree names the build: a release has none.
export CARGO_HOME=$PWD/.cargo-home PSBOOT_SOURCES=$PWD/sources PSBOOT_JOBS=%{_smp_build_ncpus} PSBOOT_BUILD_ID=%{build_id}
export GIT_CEILING_DIRECTORIES=$PWD
RUSTC_BOOTSTRAP=1 cargo metadata -q --locked --format-version 1 > /dev/null \
    --manifest-path "$(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml" ||
    { echo "std's crates of $(rustc -V) are not vendored: add its version to std_rusts" >&2; exit 1; }
%if 0%{?rhel} == 9
(cd musl-%{musl} && ./configure -q --prefix="$PWD/../musl" --disable-shared && make -s -j%{_smp_build_ncpus} &&
    make -s install)
export PATH=$PWD/musl/bin:$PATH
%endif
# OpenSSL and libnl for the static wpa_supplicant: Fedora has neither as a static library.
s=$PWD/static
(cd openssl-%{openssl} && ./Configure --prefix="$s" --libdir=lib no-shared no-tests no-docs &&
    make -s -j%{_smp_build_ncpus} && make -s install_sw)
(cd libnl-%{libnl} && ./configure -q --prefix="$s" --disable-shared --enable-static --disable-cli &&
    make -s -j%{_smp_build_ncpus} && make -s install)
PKG_CONFIG_PATH=$s/lib/pkgconfig CPATH=$s/include LIBRARY_PATH=$s/lib bash build/hostap.sh work/hostap
bash build/kernel.sh work/kernel
UBOOT_SHIM=work/release/uboot-shim PSBOOT_HOSTAP=work/hostap sh build/psboot.sh %{_arch} work/kernel work/release

%install
r=target/%{_arch}-unknown-linux-musl/release
install -Dm755 -t %{buildroot}%{_bindir} $r/psbootctl $r/psboot-build
install -Dm644 -t %{buildroot}%{_unitdir} crates/tools/psbootctl/rootfs/usr/lib/systemd/system/*.service
install -d %{buildroot}%{_prefix}/lib/psboot
cp -a work/release/. %{buildroot}%{_prefix}/lib/psboot/
rm %{buildroot}%{_prefix}/lib/psboot/psbootctl-%{_arch}
ln -s psboot-%{_arch}.efi %{buildroot}%{_prefix}/lib/psboot/psboot.efi
# The licence texts of what the images bundle, a directory each.
l=licenses
mkdir -p $l/linux $l/wpa_supplicant $l/u-boot $l/dropbear $l/busybox $l/openssl $l/libnl $l/musl $l/inter $l/terminus
k=linux-$(cat kernel/version)
tar -xJf sources/$k.tar.xz -C $l/linux --strip-components=1 \
    $k/COPYING $k/LICENSES/preferred/GPL-2.0 $k/LICENSES/exceptions/Linux-syscall-note
w=wpa_supplicant-$(awk '$1 == "wpa_supplicant" { print $2 }' build/versions)
tar -xzf sources/$w.tar.gz -C $l/wpa_supplicant --strip-components=1 $w/COPYING
u=u-boot-$(cat uefi/u-boot.rev)
tar -xzf sources/$u.tar.gz -C $l/u-boot --strip-components=1 $u/Licenses
d=dropbear-$(awk '$1 == "dropbear" { print $2 }' build/versions)
tar -xzf sources/$d.tar.gz -C $l/dropbear --strip-components=1 $d/LICENSE
b=busybox-$(awk '$1 == "busybox" { print $2 }' build/versions)
tar -xzf sources/$b.tar.gz -C $l/busybox --strip-components=1 $b/LICENSE
cp openssl-%{openssl}/LICENSE.txt $l/openssl/
cp libnl-%{libnl}/COPYING $l/libnl/
cp musl-%{musl}/COPYRIGHT $l/musl/
cp crates/loader/psboot-ui/fonts/OFL.txt $l/inter/
cp crates/loader/psboot-ui/fonts/terminus/OFL.txt $l/terminus/

%post
%systemd_post psboot-bless.service psboot-health.service psboot-update.service

%preun
%systemd_preun psboot-bless.service psboot-health.service psboot-update.service

%postun
%systemd_postun psboot-bless.service psboot-health.service psboot-update.service

%files
%license LICENSE work/release/LICENSES licenses/musl
%doc README.md docs
%{_bindir}/psbootctl
%{_bindir}/psboot-build
%{_unitdir}/psboot-*.service

%files images
%license LICENSE work/release/LICENSES licenses/*
%{_prefix}/lib/psboot/

%changelog
* Tue Dec 15 2026 eseiker <285361+eseiker@users.noreply.github.com> - 0.1.0^202612150000g0000000-1
- Snapshot builds of psboot's main branch.
