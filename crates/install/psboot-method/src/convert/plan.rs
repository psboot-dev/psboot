//! Which steps take the root from what it has to what convert is asked for.
use super::{SAVED, other};
use crate::bootc::Backend;
use crate::sys::Res;

/// What the root has now.
pub(super) struct Now {
    pub(super) fs: &'static str,
    /// The install's backend. Half way through a conversion, it is the old install's.
    pub(super) backend: Backend,
    /// Half way to the other backend: the old install waits in [`Aside`](super::moving::Aside)'s directory.
    pub(super) half_way: bool,
    /// btrfs-convert's copy of the ext4 it was.
    pub(super) saved: bool,
    /// The drive has an ESP for composefs: on the PS5, the M.2 SSD's ESP or the USB drive's FAT.
    pub(super) esp: bool,
}

#[derive(Debug, PartialEq)]
pub(super) enum FsStep {
    /// btrfs-convert.
    ToBtrfs,
    /// btrfs-convert -r: the ext4 in ext2_saved, without what was written since.
    BackToExt4,
}

#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    pub(super) fs: Option<FsStep>,
    /// The backend to install beside the old install.
    pub(super) backend: Option<Backend>,
    /// The root shrinks to make room for an ESP after it.
    pub(super) shrink: bool,
}

/// Whether convert can take the root from `now` to fs on backend in place, and with which steps.
pub(super) fn plan(now: &Now, fs: &str, backend: Backend) -> Res<Plan> {
    let (from, to) = (now.fs, fs);
    if now.half_way && backend == now.backend {
        return Err(format!(
            "the root is half way from {} to {}: --rollback goes back, or convert to {1} again",
            now.backend.name(),
            other(now.backend).name()
        ));
    }
    let fs = match (from, to) {
        _ if from == to => None,
        ("ext4", "btrfs") => Some(FsStep::ToBtrfs),
        ("btrfs", "ext4") if !now.saved => {
            return Err(format!(
                "btrfs -> ext4: only back to the ext4 btrfs-convert kept in {SAVED}, and there is none"
            ));
        }
        ("btrfs", "ext4") if now.half_way || backend != now.backend => {
            return Err("btrfs -> ext4: only on its own, the install as it was (--rollback first)".into());
        }
        ("btrfs", "ext4") => Some(FsStep::BackToExt4),
        _ => return Err(format!("{from} -> {to}: not in place (ext4 -> btrfs, and btrfs back to the ext4 it was)")),
    };
    let to_backend = (backend != now.backend || now.half_way).then_some(backend);
    if fs.is_none() && to_backend.is_none() {
        return Err(format!("the root is {from} on {} already: nothing to convert", now.backend.name()));
    }
    let shrink = to_backend == Some(Backend::Composefs) && !now.esp;
    if shrink && from != "ext4" && from != "btrfs" {
        return Err(format!("{from} cannot shrink for the ESP the composefs backend needs"));
    }
    if shrink && from == "btrfs" && now.saved {
        // Shrinking moves btrfs's data, ext4's copy in it included.
        return Err(format!("btrfs cannot shrink for the ESP while {SAVED} is kept: --finish the earlier conversion"));
    }
    Ok(Plan { fs, backend: to_backend, shrink })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans() {
        use Backend::{Composefs, Ostree};
        let now = |fs, backend, half_way, saved, esp| Now { fs, backend, half_way, saved, esp };
        let ok = |fs, backend, shrink| Ok(Plan { fs, backend, shrink });
        let ext4_ostree = now("ext4", Ostree, false, false, false);
        assert_eq!(plan(&ext4_ostree, "btrfs", Composefs), ok(Some(FsStep::ToBtrfs), Some(Composefs), true));
        assert_eq!(plan(&ext4_ostree, "btrfs", Ostree), ok(Some(FsStep::ToBtrfs), None, false));
        assert_eq!(plan(&ext4_ostree, "ext4", Composefs), ok(None, Some(Composefs), true));
        assert!(plan(&ext4_ostree, "ext4", Ostree).unwrap_err().contains("nothing to convert"));
        assert!(plan(&ext4_ostree, "xfs", Ostree).unwrap_err().contains("not in place"));
        let xfs = now("xfs", Ostree, false, false, false);
        assert!(plan(&xfs, "xfs", Composefs).unwrap_err().contains("cannot shrink"));
        let converted = now("btrfs", Ostree, false, true, false);
        assert!(plan(&converted, "btrfs", Composefs).unwrap_err().contains("--finish"));
        assert_eq!(plan(&Now { saved: false, ..converted }, "btrfs", Composefs), ok(None, Some(Composefs), true));
        assert_eq!(plan(&Now { esp: true, ..xfs }, "xfs", Composefs), ok(None, Some(Composefs), false));
        let btrfs = now("btrfs", Ostree, false, true, true);
        assert_eq!(plan(&btrfs, "ext4", Ostree), ok(Some(FsStep::BackToExt4), None, false));
        assert!(plan(&btrfs, "ext4", Composefs).unwrap_err().contains("only on its own"));
        assert!(plan(&Now { saved: false, ..btrfs }, "ext4", Ostree).unwrap_err().contains("there is none"));
        let half = now("btrfs", Ostree, true, true, true);
        assert_eq!(plan(&half, "btrfs", Composefs), ok(None, Some(Composefs), false));
        assert!(plan(&half, "btrfs", Ostree).unwrap_err().contains("half way"));
        let cfs = now("btrfs", Composefs, false, false, true);
        assert_eq!(plan(&cfs, "btrfs", Ostree), ok(None, Some(Ostree), false));
        assert!(plan(&cfs, "ext4", Ostree).unwrap_err().contains("there is none"));
        let cfs_saved = now("btrfs", Composefs, false, true, true);
        assert!(plan(&cfs_saved, "ext4", Ostree).unwrap_err().contains("only on its own"));
        assert_eq!(plan(&cfs_saved, "ext4", Composefs), ok(Some(FsStep::BackToExt4), None, false));
    }
}
