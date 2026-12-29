**A disk that a TPM opens, bound to PCR 4, 9, 11, 12 or 13 (from 0.1 or a prerelease of 0.2.0).** The values change and the disk does not open by itself after the update: 0.2 measures what it boots as systemd-stub does, and on a UEFI PC psboot-stub starts the system itself, with or without a menu, which gives other values than a boot through the menu. PCR 7 changes only under Secure Boot, where another key signed the system's kernel than psboot.efi. For one set of values at every boot, `sudo psbootctl config set psboot.direct=0` before the update. The new values are there only after a start with the new psboot:

1. Before the update, have another way in: a passphrase you know, or `systemd-cryptenroll --recovery-key /dev/<partition>`.
2. Update, restart, and unlock with that.
3. `systemd-cryptenroll --wipe-slot=tpm2 --tpm2-device=auto --tpm2-pcrs=<as before> /dev/<partition>`, with `--tpm2-with-pin=yes` if it had a PIN.

From 0.2.0-pre.2:

- **The release has only `psboot-<arch>.zip` now**, with psboot.efi (`EFI/BOOT/BOOT<X64|AA64>.EFI`) and the plugins in it. A script that downloads one of the other files: take it from the zip, or, for the kernel, the initrds and the minimal psboot.efi, from `podman artifact pull ghcr.io/psboot-dev/psboot:<the commit's first 12 digits>`.
- **With a TPM**, the steps above count for you too, and now also with a menu at boot: psboot-stub starts what you pick there, so PCR 4, 9 and 12 change. They change again when a plugin comes to the ESP or goes. For one way at every boot, `sudo psbootctl config set psboot.direct=0` before the update.
- **The menu on a UEFI PC** comes from psboot-stub, before psboot's Linux, and looks the same. With a plugin on the ESP (the zip has some, Windows' among them), a game pad, `psboot.ui=text`, or LVM or RAID that no entry names, it is psboot's Linux's as before. For that one always: `sudo psbootctl config set psboot.direct=0`.
- **A UEFI PC on a kernel bundle of your own**: this psboot.efi does not boot bundles any more, and starts the distribution's kernel. Stay on 0.2.0-pre.2 (`sudo systemctl mask psboot-update.service`), or build a psboot with the bundle's plugin from the platforms repository. To be rid of the bundle: `sudo rm -r /var/lib/psboot/kernel*` and `sudo rmdir /boot/efi/psboot/kernel`. Macs and PS5s are not concerned.
- **`kernel=previous`** is `psboot.kernel=previous` now, in `psbootctl config set`, `psbootctl once` and the menu's command line. The short form goes to the system as a kernel argument, and `psbootctl` says so.
- **`psbootctl setup`** runs the installer in a platform's psboot.efi, and refuses with psboot's own: `sudo sh <the platform's psboot.efi> setup`.
- **You go back to 0.2.0-pre.2, or keep a psboot.efi you signed yourself**: `sudo rm -r /boot/efi/psboot/cache`, or the older psboot starts everything through its Linux.
- **`psboot.dir=` in a btrfs subvolume**: a first save used to make `<subvolume>/<subvolume>/psboot`. It is still read while it is there; move it to `<subvolume>/psboot`.
- **A BIOS PC** can have psboot now: `sudo sh <there>/EFI/BOOT/BOOTX64.EFI install /dev/sda`. This moves to the platforms repository in the next prerelease.
- **A PS5's M.2 SSD with partitions from another machine**: the installer no longer erases it by itself. `sudo ps5-install init` (erases the SSD), then install.
- **A PS5 with Linux on the M.2 SSD since before 0.2.0-pre.0**, not converted yet: `sudo ps5-install plain`, then restart, before the update. The new kernel finds no partitions on it otherwise.

From 0.2.0-pre.1:

- **With a TPM**, the steps above count for you too: PCR 4 changes with every new psboot.efi, and 9 and 12 where psboot-stub now starts a system that psboot's menu system started before (psboot on a USB drive, eMMC or SD, kernel arguments in `psboot/config`).
- **A kernel bundle is not updated daily any more**, but together with the OS, when bootc or rpm-ostree stages an image. A system installed from packages stages none: `sudo systemctl enable --now psboot-kernel-update.timer`. An image that nothing updates by itself: `sudo systemctl enable --now bootc-fetch-updates.timer`, after the restart into the new bundle. Now, by hand: `sudo systemctl start psboot-kernel-update.service`.
- **You turned the bundle's updates off** (`systemctl mask psboot-kernel-update.timer`): that no longer does it. `sudo systemctl unmask psboot-kernel-update.timer && sudo systemctl mask --now psboot-kernel-staged.path psboot-kernel-due.timer`.
- **"Update psboot" is gone from the menu**: the system updates psboot, with its kernel bundle or the psboot package. Without either, unzip the release's zip on psboot's ESP, or elsewhere and `sudo sh <there>/EFI/BOOT/BOOTX64.EFI update`.
- **A UEFI PC on a kernel bundle in `/var`**: psboot-stub starts more systems itself, without the bundle's kernel. `sudo psbootctl config set psboot.direct=0` before the update. A bundle that 0.2.0-pre.2 sets up needs nothing.
- **A Mac installed with "Install from bootc" by 0.2.0-pre.1 or older** lacks its extra packages (speakers, Touch Bar). With a network: `sudo /var/lib/psboot/kernel/hook setup /`, then restart.
- **A PS5 system that is still one of the retired `ps5-*` images**: `ps5-install switch` is gone. Before its next update: `sudo ps5-install kernel` (made from Bazzite: with `PSBOOT_KERNEL_BUNDLE=ghcr.io/psboot-dev/psboot-ps5-platform:latest-ogc` before `ps5-install`), `sudo psbootctl --graceful update /var/lib/psboot/kernel/psboot.efi`, `sudo bootc switch <the image it is made from>`, then restart.
- **A PS5**: nothing reads the files an older psboot kept, with link keys or Wi-Fi passphrases in them: `sudo rm -f /var/lib/psboot-ps5/{ps5-bt-sync.json,connection.json,stage1-keeps}`. Boot files in `/data` from payload 0.2.63 or older: on the payload's page once, Advanced, Boot files, "Update boot files". An M.2 SSD without an ESP is refused: back up, `sudo ps5-install init` (erases the SSD), install again.
- **An image store** (`psboot-install store`, `ps5-install store`) made by an older installer: make it again. The new installer takes another install runtime than the store has, and needs a network without it.
- **A joystick or throttle with a switch that stays on**, on a UEFI PC with a hidden menu: psboot-stub now looks at USB pads too, and takes it for a held button, so the menu comes at every start. Take it off for the start, or `sudo psbootctl config set psboot.menu=0`.

From 0.2.0-pre.0:

- **Wi-Fi in psboot, on a PC or a board** is the `wifi` plugin, which an update does not add. Once, by hand: copy `psboot-<arch>-wifi.psb` from the zip's `psboot/plugins/` to `psboot/plugins/` on the ESP, or from a package `sudo psbootctl install --plugins /usr/lib/psboot/psboot-$(uname -m)-wifi.psb`. Under Secure Boot sign it first (`psboot-build sign`).
- **A Mac on psboot's kernel bundle** gets no more updates by itself, as another workflow signs the bundles. Once: `sudo sed -i 's,psboot-asahi/.github/workflows/pages.yml,platforms/.github/workflows/asahi.yml,' /run/psboot-kernel/signer && sudo systemctl start psboot-kernel-update.service`, then restart.
- **A PS5 on psboot's kernel bundle**: the same. Once, with podman 5.5 or newer: `sudo podman artifact pull ghcr.io/psboot-dev/psboot-ps5:latest`, `sudo podman artifact extract --title ps5-install ghcr.io/psboot-dev/psboot-ps5:latest /run/ps5-install`, `sudo chmod 0755 /run/ps5-install`, `sudo /run/ps5-install kernel`, then restart.
