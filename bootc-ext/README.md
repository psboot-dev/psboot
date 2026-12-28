# bootc-ext

bootc with plugins, for what has to follow an image update but is not in the image.

    sudo ./bootc-ext self-install
    sudo bootc-ext mkdir /nix               # a directory at the top of the read-only root
    sudo bootc-ext layer install zsh        # with rpm-sysext and plugins/rpm-sysext
    sudo bootc-ext upgrade                  # the new image is only used once every plugin is ready for it

`upgrade`, `switch` and `status` include the plugins; everything else goes to bootc. When another program updates the
image, such as a timer or a software center, the plugins hear of it from `bootc-ext-staged.path`, but cannot hold it back.

## If bootc changes

| | Today | In |
|---|---|---|
| How plugins are called | v0, [docs/plugins.md](docs/plugins.md) | `Api` in `src/plugin.rs` |
| Holding an image back | `--download-only`, then `--from-downloaded` | `src/bootc.rs` |
| Hearing of an image | the files in `/run` that bootc and ostree write | `units/` |
| Scripts in the initramfs | a kernel argument with a systemd credential | `src/bootc.rs` |

Plugins see none of the last three, and `host` in what they get is bootc's own status as it is.

## Limits

* `mkdir` needs systemd 256 in the image and a boot entry with kernel arguments of its own, so no unified kernel image.
* After a soft reboot, which skips the initramfs, the directories are missing until the next full one.
* Plugins cannot change the image itself, as #1520 has in mind.
