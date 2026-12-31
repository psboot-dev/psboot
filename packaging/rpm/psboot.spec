# packaging/source.sh fills these four in from git: the commit, its time and hash, the last release (the workspace's
# version) and whether the commit is that release's own tag.
%global commit 0000000000000000000000000000000000000000
%global snapshot 197001010000g0000000
%global base 0.2.0~pre.4
%global tagged 0
# And these from the tree, for the bundled() Provides: kernel/version, build/versions.
%global kernel 0
%global kernel_major 0
# The sources' names, Debian's: psboot_<version>.orig-<what>.tar.<gz|xz>.
%global file psboot_0
%global wpa_supplicant 0
%global busybox 0000000
%global dropbear 0000000
%global openssl 3.5.10
%global libnl 3.12.0
%global musl 1.2.6
%global musl_sha512 1adad96eddb3a2eb0cacb3e363b0046568925fcdd75cf8b0503f2139df1f693d64730779ca0ce8131b7624ab2d37f4247bb1d3393c523de6e30d2b1d7732555c
# Rusts besides source.sh's whose std crates (-Z build-std) it vendors too, EL's:
# <version>:<sha256 of rust-src-<version>.tar.xz>.
%global std_rusts 1.97.1:e9a1e616d04c6845895c827a178b9227f7c7199f3f4a80af81ab3aff7b80156b
%global shortcommit %(c=%{commit}; echo ${c:0:7})
%global busybox_short %(c=%{busybox}; echo ${c:0:7})
%global dropbear_short %(c=%{dropbear}; echo ${c:0:7})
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
Source0:        %{file}.orig.tar.gz
Source1:        %{file}.orig-vendor.tar.xz
Source2:        %{file}.orig-sources.tar.gz
# By their address the two large ones: the Open Build Service gets them there.
Source3:        https://github.com/openssl/openssl/releases/download/openssl-%{openssl}/openssl-%{openssl}.tar.gz#/%{file}.orig-openssl.tar.gz
Source4:        %{file}.orig-libnl.tar.gz
Source5:        %{file}.orig-musl.tar.gz
Source6:        https://cdn.kernel.org/pub/linux/kernel/v%{kernel_major}.x/linux-%{kernel}.tar.xz#/%{file}.orig-linux.tar.xz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo rust rust-src lld
# EPEL 9 has no musl: built here, as OpenSSL is.
%if 0%{?rhel} != 9
BuildRequires:  musl-gcc musl-libc-static
%endif
BuildRequires:  gcc gcc-c++ make perl glibc-static
BuildRequires:  bc bison flex elfutils-libelf-devel openssl openssl-devel
BuildRequires:  python3
BuildRequires:  gnupg2 git-core kmod cpio zstd xz zip pkgconf-pkg-config systemd-rpm-macros
Requires:       kmod
Recommends:     %{name}-images = %{version}-%{release}
Recommends:     busybox
# source.sh: the crates of psbootctl and psboot-build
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
Summary:        psboot's unified kernel images and plugins
# Linux, BusyBox, wpa_supplicant with OpenSSL, libnl and glibc, Dropbear, musl, the fonts, Tux, Simple Icons,
# the keyboard layouts (xkeyboard-config's licences)
# and the crates of psboot, its plugins, stub and winpe: LICENSES in the package names each.
License:        Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND CC0-1.0 AND CDLA-Permissive-2.0 AND GPL-2.0-only AND ISC AND LGPL-2.1-only AND LGPL-2.1-or-later AND MIT AND OFL-1.1 AND Zlib AND HPND AND HPND-sell-variant AND X11 AND X11-distribute-modifications-variant AND MIT-open-group AND xkeyboard-config-Zinoviev AND LicenseRef-Fedora-Public-Domain AND (Apache-2.0 WITH LLVM-exception) AND (MIT OR Apache-2.0) AND (0BSD OR MIT OR Apache-2.0) AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND (MIT OR Apache-2.0 OR Zlib) AND (Unlicense OR MIT)
Provides:       bundled(kernel) = %{kernel}
Provides:       bundled(busybox) = 0^git%{busybox_short}
Provides:       bundled(wpa_supplicant) = %{wpa_supplicant}
Provides:       bundled(openssl) = %{openssl}
Provides:       bundled(libnl3) = %{libnl}
Provides:       bundled(dropbear) = 0^git%{dropbear_short}
%if 0%{?rhel} == 9
Provides:       bundled(musl) = %{musl}
%endif
# source.sh: the crates of psboot, its plugins, stub and winpe

%description images
psboot as it goes on an ESP, in /usr/lib/psboot: psboot.efi, its Linux
as linux-<arch>.efi, the minimal unified kernel image of both, the kernel and
initramfs images, the plugins and the ESP layout as a zip. The images are not
signed for Secure Boot.

%prep
echo "809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03  %{SOURCE3}" | sha256sum -c
echo "fc51ca7196f1a3f5fdf6ffd3864b50f4f9c02333be28be4eeca057e103c0dd18  %{SOURCE4}" | sha256sum -c
echo "%{musl_sha512}  %{SOURCE5}" | sha512sum -c
%setup -q -n psboot-%{commit} -a 1 -a 2 -a 3 -a 4 -a 5
# build/kernel.sh checks it by kernel.org's signature.
ln -s %{SOURCE6} sources/linux-%{kernel}.tar.xz

%build
bash packaging/build.sh %{_arch} %{_smp_build_ncpus} "%{build_id}"

%install
sh packaging/install.sh %{_arch} tools %{buildroot}
sh packaging/install.sh %{_arch} images %{buildroot}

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
