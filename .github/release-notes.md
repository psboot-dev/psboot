**A disk that a TPM opens, bound to PCR 4, 9, 11, 12 or 13 (from 0.1 or 0.2.0-pre.0).** The values change and the disk does not open by itself after the update: 0.2 measures what it boots as systemd-stub does, and on a UEFI PC without a menu at boot psboot-stub starts the system itself, which gives other values than a boot through the menu. PCR 7 changes only under Secure Boot, where another key signed the system's kernel than psboot.efi. For one set of values at every boot, `sudo psbootctl config set psboot.direct=0` before the update. The new values are there only after a start with the new psboot:

1. Before the update, have another way in: a passphrase you know, or `systemd-cryptenroll --recovery-key /dev/<partition>`.
2. Update, restart, and unlock with that.
3. `systemd-cryptenroll --wipe-slot=tpm2 --tpm2-device=auto --tpm2-pcrs=<as before> /dev/<partition>`, with `--tpm2-with-pin=yes` if it had a PIN.

From 0.2.0-pre.0:

- **Wi-Fi in psboot, on a PC or a board** is the `wifi` plugin, which an update does not add. Once, by hand: copy `psboot-<arch>-wifi.psb` from the zip's `psboot/plugins/` to `psboot/plugins/` on the ESP, or from a package `sudo psbootctl install --plugins /usr/lib/psboot/psboot-$(uname -m)-wifi.psb`. Under Secure Boot sign it first (`psboot-build sign`).
- **A Mac on psboot's kernel bundle** gets no more updates by itself, as another workflow signs the bundles. Once: `sudo sed -i 's,psboot-asahi/.github/workflows/pages.yml,platforms/.github/workflows/asahi.yml,' /run/psboot-kernel/signer && sudo systemctl start psboot-kernel-update.service`, then restart.
- **A PS5 on psboot's kernel bundle**: the same. Once, with podman 5.5 or newer: `sudo podman artifact pull ghcr.io/psboot-dev/psboot-ps5:latest`, `sudo podman artifact extract --title ps5-install ghcr.io/psboot-dev/psboot-ps5:latest /run/ps5-install`, `sudo chmod 0755 /run/ps5-install`, `sudo /run/ps5-install kernel`, then restart.
