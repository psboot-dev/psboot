Format: 3.0 (quilt)
Source: psboot
Binary: psboot, psboot-images
Architecture: amd64 arm64
Version: 0.2.0~pre.4+202612312345g43bb3a5-1
Maintainer: psboot <285361+eseiker@users.noreply.github.com>
Homepage: https://github.com/psboot-dev/psboot
Build-Depends: debhelper-compat (= 13), bc, bison, cpio, flex, git, kmod, libelf-dev, libssl-dev, musl-tools, openssl,
 perl, pkgconf, python3, xz-utils, zip, zstd
Standards-Version: 4.7.0
Checksums-Sha256:
 f0a81f7ea2e3238e85fadb3b9f5bc03111ed368697a04dd350567f6ed836d638 10932160 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-cargo-amd64.tar.xz
 c1996df187de68a3b637a211424ad17988c78eed483199067333081f38989ee9 10570804 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-cargo-arm64.tar.xz
 fc51ca7196f1a3f5fdf6ffd3864b50f4f9c02333be28be4eeca057e103c0dd18 1191546 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-libnl.tar.gz
 8113b22d40f3b971283e134e5c666b3ad7f3874d9c1e9bbc0356ca3ff6cfc65e 162726684 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-linux.tar.xz
 d585fd3b613c66151fc3249e8ed44f77020cb5e6c1e635a616d3f9f82460512a 1082499 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-musl.tar.gz
 809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03 53337293 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-openssl.tar.gz
 7fa2b6310c255785f6567c5745b38a7c75070703f777d0c8c53a867019b31128 5942796 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-rust-src.tar.xz
 e8e8f0a79da23a7526aea34f2da59e96ea8f51e4ef5e5a3831f71f41e63a495e 84930740 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-rustc-amd64.tar.xz
 1c195c642704e29d908f784e4df6b3fd90bc792f8ac8a1b222b1dfa36c8f9e40 69853288 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-rustc-arm64.tar.xz
 f4c8eb7d86cdc786f8c31025ee857d3d00ff9783c6ae474667bc9223496bc276 13517506 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-sources.tar.gz
 27c6ff8ce7d6a968dc98c74e0c214a92a1e7b61d7c2b027189040bc649a4bdc1 31378852 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-amd64.tar.xz
 0d3133492cb063e54073458f05dc59d7ec05a944f6942f47854b6aef74b6ec26 31528640 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-arm64.tar.xz
 077a34ee391534782ff4b33e7d47f9517f694b92ae7c60e2a8526cce043da8ad 41120120 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-musl-amd64.tar.xz
 af15016b12ee0e63c54c6142c4dd141a6cdbd98cba2ccecbc1e1ab22eadc7353 30973780 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-musl-arm64.tar.xz
 b27fc61d6bac3a3a82d37759895a604dd16d3b97ad1cc0b60730a5dcaaf84bf9 23786068 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-vendor.tar.xz
 36be519270980def702bf62aee4a130033e18864a6837c53ca2ec2d0dd57fb50 1699805 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig.tar.gz
 15c03a6df9d56c3c6c10f77b61c82e8e7e46232cbf7349bb0badccf90c2fb307 1720 psboot_0.2.0~pre.4+202612312345g43bb3a5-1.debian.tar.xz
Files:
 0b0f75ac1edb09f630f59d6234892287 10932160 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-cargo-amd64.tar.xz
 a0f754752b9e62f89b940094f3461990 10570804 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-cargo-arm64.tar.xz
 f9112ca215807fe65eecd583d8f180cc 1191546 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-libnl.tar.gz
 5d248efb944dbdda22e9767cc14d5137 162726684 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-linux.tar.xz
 d5eec260f2c89aefc9906715104b8327 1082499 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-musl.tar.gz
 ebbfe2ff0ac92e8e87f6f493009c1e95 53337293 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-openssl.tar.gz
 d777da5723f8043e3f1c19f827500088 5942796 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-rust-src.tar.xz
 5cd396d57d184db5b07d1793197dd673 84930740 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-rustc-amd64.tar.xz
 90907a054607e0572c9092bcd5c8dfb2 69853288 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-rustc-arm64.tar.xz
 b3e25038cc282ddf9da6b3af73230fac 13517506 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-sources.tar.gz
 d5f19b04360cf92eb81d56eca00f0320 31378852 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-amd64.tar.xz
 d8a21e061419f8f5c3ee12273f80e043 31528640 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-arm64.tar.xz
 caaebf42e3fb7dbedd49b4f6dfee603a 41120120 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-musl-amd64.tar.xz
 8f4837b981908389a007e5b9c4b2a485 30973780 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-std-musl-arm64.tar.xz
 d8d46229289af6b854a7b071765c08de 23786068 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig-vendor.tar.xz
 4f29fdc451727d617fdf26acbb112677 1699805 psboot_0.2.0~pre.4+202612312345g43bb3a5.orig.tar.gz
 3ee6a26b3550c769a18ed4caa8b6abce 1720 psboot_0.2.0~pre.4+202612312345g43bb3a5-1.debian.tar.xz
