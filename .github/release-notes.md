**A disk that a TPM opens, bound to PCR 9, 11, 12 or 13 (from 0.1).** 0.2 measures what it boots as systemd-stub does, so those values change and the disk does not open by itself after the update. PCR 7 alone is not affected. The new values are there only after a start with the new psboot:

1. Before the update, have another way in: a passphrase you know, or `systemd-cryptenroll --recovery-key /dev/<partition>`.
2. Update, restart, and unlock with that.
3. `systemd-cryptenroll --wipe-slot=tpm2 --tpm2-device=auto --tpm2-pcrs=<as before> /dev/<partition>`, with `--tpm2-with-pin=yes` if it had a PIN.
