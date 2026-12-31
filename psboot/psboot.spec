# packaging/source.sh fills these four in from git: the commit, its time and hash, the last release (the workspace's
# version) and whether the commit is that release's own tag.
%global commit 43bb3a5e7632c3d15f8e518c6c0b6ec28949a269
%global snapshot 202612312345g43bb3a5
%global base 0.2.0~pre.4
%global tagged 0
# And these from the tree, for the bundled() Provides: kernel/version, build/versions.
%global kernel 7.3.11
%global kernel_major 7
# The sources' names, Debian's: psboot_<version>.orig-<what>.tar.<gz|xz>.
%global file psboot_0.2.0~pre.4+202612312345g43bb3a5
%global wpa_supplicant 2.12
%global busybox fc71374dfccd46448c62947269a35f1420d7ee28
%global dropbear c83774d6d8271172def0d430af521b4605133e0d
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
Provides:       bundled(crate(adler2)) = 2.0.1
Provides:       bundled(crate(block-buffer)) = 0.12.1
Provides:       bundled(crate(cfg-if)) = 1.0.5
Provides:       bundled(crate(const-oid)) = 0.10.3
Provides:       bundled(crate(cpufeatures)) = 0.3.1
Provides:       bundled(crate(crc32fast)) = 1.5.6
Provides:       bundled(crate(crypto-common)) = 0.2.2
Provides:       bundled(crate(digest)) = 0.11.3
Provides:       bundled(crate(flate2)) = 1.1.11
Provides:       bundled(crate(hybrid-array)) = 0.4.15
Provides:       bundled(crate(libc)) = 0.2.192
Provides:       bundled(crate(miniz_oxide)) = 0.9.1
Provides:       bundled(crate(ruzstd)) = 0.9.1
Provides:       bundled(crate(sha1)) = 0.11.0
Provides:       bundled(crate(sha2)) = 0.11.3
Provides:       bundled(crate(simd-adler32)) = 0.3.10
Provides:       bundled(crate(typenum)) = 1.20.1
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
Provides:       bundled(crate(adler2)) = 2.0.1
Provides:       bundled(crate(aes)) = 0.9.4
Provides:       bundled(crate(allocator-api2)) = 0.2.22
Provides:       bundled(crate(argon2)) = 0.6.0
Provides:       bundled(crate(arrayref)) = 0.3.9
Provides:       bundled(crate(arrayvec)) = 0.7.9
Provides:       bundled(crate(base64ct)) = 1.8.3
Provides:       bundled(crate(bitflags)) = 2.13.2
Provides:       bundled(crate(blake2)) = 0.11.0
Provides:       bundled(crate(block-buffer)) = 0.12.1
Provides:       bundled(crate(block-buffer)) = 0.12.3
Provides:       bundled(crate(bytemuck)) = 1.25.2
Provides:       bundled(crate(cfg-if)) = 1.0.5
Provides:       bundled(crate(cipher)) = 0.5.2
Provides:       bundled(crate(cipher)) = 0.5.3
Provides:       bundled(crate(cmov)) = 0.5.4
Provides:       bundled(crate(const-oid)) = 0.10.3
Provides:       bundled(crate(core_maths)) = 0.1.1
Provides:       bundled(crate(cpubits)) = 0.1.1
Provides:       bundled(crate(cpufeatures)) = 0.3.1
Provides:       bundled(crate(cpufeatures)) = 0.3.2
Provides:       bundled(crate(crc)) = 3.4.0
Provides:       bundled(crate(crc-catalog)) = 2.5.0
Provides:       bundled(crate(crc32fast)) = 1.5.6
Provides:       bundled(crate(crossbeam-deque)) = 0.8.8
Provides:       bundled(crate(crossbeam-epoch)) = 0.9.21
Provides:       bundled(crate(crossbeam-utils)) = 0.8.23
Provides:       bundled(crate(crypto-common)) = 0.2.2
Provides:       bundled(crate(ctutils)) = 0.4.8
Provides:       bundled(crate(ctutils)) = 0.4.9
Provides:       bundled(crate(data-url)) = 0.3.2
Provides:       bundled(crate(digest)) = 0.11.3
Provides:       bundled(crate(drm)) = 0.15.0
Provides:       bundled(crate(drm-ffi)) = 0.9.1
Provides:       bundled(crate(drm-fourcc)) = 2.2.0
Provides:       bundled(crate(drm-sys)) = 0.8.1
Provides:       bundled(crate(either)) = 1.19.0
Provides:       bundled(crate(equivalent)) = 1.0.3
Provides:       bundled(crate(ext4-view)) = 1.0.0
Provides:       bundled(crate(fdeflate)) = 0.3.7
Provides:       bundled(crate(fearless_simd)) = 1.3.0
Provides:       bundled(crate(fearless_simd)) = 1.4.0
Provides:       bundled(crate(filtra)) = 0.1.1
Provides:       bundled(crate(filtra_core)) = 0.1.1
Provides:       bundled(crate(filtra_kernels)) = 0.1.1
Provides:       bundled(crate(filtra_types)) = 0.1.1
Provides:       bundled(crate(flate2)) = 1.1.11
Provides:       bundled(crate(flate2)) = 1.2.0
Provides:       bundled(crate(float-cmp)) = 0.9.0
Provides:       bundled(crate(foldhash)) = 0.1.5
Provides:       bundled(crate(fontdue)) = 0.9.5
Provides:       bundled(crate(getrandom)) = 0.2.17
Provides:       bundled(crate(hashbrown)) = 0.15.5
Provides:       bundled(crate(hmac)) = 0.13.0
Provides:       bundled(crate(hybrid-array)) = 0.4.15
Provides:       bundled(crate(hybrid-array)) = 0.4.16
Provides:       bundled(crate(imagesize)) = 0.15.0
Provides:       bundled(crate(inout)) = 0.2.6
Provides:       bundled(crate(kurbo)) = 0.13.1
Provides:       bundled(crate(kurbo)) = 0.13.2
Provides:       bundled(crate(lambutter)) = 0.6.0
Provides:       bundled(crate(lamxfs)) = 0.1.4
Provides:       bundled(crate(libc)) = 0.2.192
Provides:       bundled(crate(libm)) = 0.2.16
Provides:       bundled(crate(linux-raw-sys)) = 0.12.1
Provides:       bundled(crate(linux-raw-sys)) = 0.9.4
Provides:       bundled(crate(log)) = 0.4.35
Provides:       bundled(crate(memchr)) = 2.8.3
Provides:       bundled(crate(memchr)) = 2.8.4
Provides:       bundled(crate(miniz_oxide)) = 0.8.9
Provides:       bundled(crate(miniz_oxide)) = 0.9.1
Provides:       bundled(crate(once_cell)) = 1.21.4
Provides:       bundled(crate(pbkdf2)) = 0.13.0
Provides:       bundled(crate(pico-args)) = 0.5.0
Provides:       bundled(crate(png)) = 0.18.1
Provides:       bundled(crate(polycool)) = 0.4.0
Provides:       bundled(crate(rayon)) = 1.12.0
Provides:       bundled(crate(rayon-core)) = 1.13.0
Provides:       bundled(crate(resvg)) = 0.51.0
Provides:       bundled(crate(rgb)) = 0.8.53
Provides:       bundled(crate(ring)) = 0.17.14
Provides:       bundled(crate(roxmltree)) = 0.21.2
Provides:       bundled(crate(roxmltree)) = 0.21.3
Provides:       bundled(crate(rustix)) = 1.1.7
Provides:       bundled(crate(rustls)) = 0.23.49
Provides:       bundled(crate(rustls-pki-types)) = 1.16.0
Provides:       bundled(crate(rustls-webpki)) = 0.103.17
Provides:       bundled(crate(ruzstd)) = 0.9.1
Provides:       bundled(crate(sha1)) = 0.11.0
Provides:       bundled(crate(sha2)) = 0.11.3
Provides:       bundled(crate(simd-adler32)) = 0.3.10
Provides:       bundled(crate(simplecss)) = 0.2.2
Provides:       bundled(crate(siphasher)) = 1.0.4
Provides:       bundled(crate(siphasher)) = 1.0.6
Provides:       bundled(crate(smallvec)) = 1.16.6
Provides:       bundled(crate(smallvec)) = 1.16.7
Provides:       bundled(crate(strict-num)) = 0.1.1
Provides:       bundled(crate(subtle)) = 2.6.1
Provides:       bundled(crate(svgtypes)) = 0.16.2
Provides:       bundled(crate(tiny-skia)) = 0.12.0
Provides:       bundled(crate(tiny-skia-path)) = 0.12.0
Provides:       bundled(crate(ttf-parser)) = 0.25.1
Provides:       bundled(crate(typenum)) = 1.20.1
Provides:       bundled(crate(uefi-raw)) = 0.17.0
Provides:       bundled(crate(uguid)) = 2.2.1
Provides:       bundled(crate(untrusted)) = 0.9.0
Provides:       bundled(crate(usvg)) = 0.51.0
Provides:       bundled(crate(webpki-roots)) = 1.0.12
Provides:       bundled(crate(zeroize)) = 1.9.2
Provides:       bundled(crate(zune-core)) = 0.5.6
Provides:       bundled(crate(zune-jpeg)) = 0.5.19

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
