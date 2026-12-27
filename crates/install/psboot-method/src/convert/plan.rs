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
    Ok(Plan { fs, backend: to_backend })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans() {
        use Backend::{Composefs, Ostree};
        let now = |fs, backend, half_way, saved| Now { fs, backend, half_way, saved };
        let ok = |fs, backend| Ok(Plan { fs, backend });
        let ext4_ostree = now("ext4", Ostree, false, false);
        assert_eq!(plan(&ext4_ostree, "btrfs", Composefs), ok(Some(FsStep::ToBtrfs), Some(Composefs)));
        assert_eq!(plan(&ext4_ostree, "btrfs", Ostree), ok(Some(FsStep::ToBtrfs), None));
        assert_eq!(plan(&ext4_ostree, "ext4", Composefs), ok(None, Some(Composefs)));
        assert!(plan(&ext4_ostree, "ext4", Ostree).unwrap_err().contains("nothing to convert"));
        assert!(plan(&ext4_ostree, "xfs", Ostree).unwrap_err().contains("not in place"));
        assert_eq!(plan(&now("xfs", Ostree, false, false), "xfs", Composefs), ok(None, Some(Composefs)));
        let btrfs = now("btrfs", Ostree, false, true);
        assert_eq!(plan(&btrfs, "btrfs", Composefs), ok(None, Some(Composefs)));
        assert_eq!(plan(&btrfs, "ext4", Ostree), ok(Some(FsStep::BackToExt4), None));
        assert!(plan(&btrfs, "ext4", Composefs).unwrap_err().contains("only on its own"));
        assert!(plan(&Now { saved: false, ..btrfs }, "ext4", Ostree).unwrap_err().contains("there is none"));
        let half = now("btrfs", Ostree, true, true);
        assert_eq!(plan(&half, "btrfs", Composefs), ok(None, Some(Composefs)));
        assert!(plan(&half, "btrfs", Ostree).unwrap_err().contains("half way"));
        let cfs = now("btrfs", Composefs, false, false);
        assert_eq!(plan(&cfs, "btrfs", Ostree), ok(None, Some(Ostree)));
        assert!(plan(&cfs, "ext4", Ostree).unwrap_err().contains("there is none"));
        let cfs_saved = now("btrfs", Composefs, false, true);
        assert!(plan(&cfs_saved, "ext4", Ostree).unwrap_err().contains("only on its own"));
        assert_eq!(plan(&cfs_saved, "ext4", Composefs), ok(Some(FsStep::BackToExt4), None));
    }
}
