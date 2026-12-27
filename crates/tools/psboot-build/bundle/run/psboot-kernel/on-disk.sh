#!/bin/sh
# Whether /var is on a disk: a bundle's update does not go into the memory a live image has for one.
case "$(stat -f -c %T /var/lib)" in overlayfs | tmpfs | ramfs) exit 1 ;; esac
