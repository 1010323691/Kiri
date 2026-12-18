//! Only for single-file destinations returned by the native save panel.
//! Bulk export must continue to use its own no-clobber naming policy.
use anyhow::{Context, Result, ensure};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(PartialEq)]
struct Revision {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

fn revision(path: &Path) -> Result<Option<Revision>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file(), "请选择普通文件");
    Ok(Some(Revision {
        len: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
    }))
}

pub(crate) struct Target {
    path: PathBuf,
    approved: Option<Revision>,
}

impl Target {
    pub(crate) fn selected(path: PathBuf) -> Result<Self> {
        let approved = revision(&path)?;
        Ok(Self { path, approved })
    }

    pub(crate) fn write(self, root: &Path, mut source: impl io::Read) -> Result<()> {
        let parent = self.path.parent().context("无效目标路径")?.canonicalize()?;
        let dest = parent.join(self.path.file_name().context("无效文件名")?);
        if self.approved.is_some() {
            ensure!(
                !parent.starts_with(root.canonicalize()?),
                "不能覆盖素材库内的文件"
            );
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&parent)?;
        io::copy(&mut source, tmp.as_file_mut())?;
        tmp.as_file().sync_all()?;
        if self.approved.is_some() {
            ensure!(
                revision(&dest)? == self.approved,
                "目标文件已变化，请重新选择"
            );
            tmp.persist(dest)?;
        } else {
            tmp.persist_noclobber(dest)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_only_the_selected_external_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("library");
        fs::create_dir(&root)?;
        let p = dir.path().join("export.png");
        let new = Target::selected(p.clone())?;
        fs::write(&p, b"old")?;
        assert!(new.write(&root, &b"late"[..]).is_err());
        assert_eq!(fs::read(&p)?, b"old");
        Target::selected(p.clone())?.write(&root, &b"new"[..])?;
        assert_eq!(fs::read(&p)?, b"new");
        let stale = Target::selected(p.clone())?;
        fs::write(&p, b"changed")?;
        assert!(stale.write(&root, &b"late"[..]).is_err());
        assert_eq!(fs::read(&p)?, b"changed");
        let asset = root.join("asset.png");
        fs::write(&asset, b"original")?;
        assert!(
            Target::selected(asset.clone())?
                .write(&root, &b"bad"[..])
                .is_err()
        );
        assert_eq!(fs::read(&asset)?, b"original");
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&asset, &link)?;
            assert!(Target::selected(link).is_err());
        }
        Ok(())
    }
}
