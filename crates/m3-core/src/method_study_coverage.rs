#![deny(clippy::float_arithmetic)]
//! Coverage references attest to the bytes available for review in this workspace.
use super::*;
use std::io::{self, Read};

const MAX_BYTES: u64 = 16 * 1024 * 1024;

impl CoverageEvidence {
    pub(super) fn verified(&self, paths: &WorkspacePaths) -> bool {
        self.sha256.len() == 64
            && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && self.sha256.bytes().any(|b| b != b'0')
            && self
                .file_digest(paths)
                .is_ok_and(|hash| hash.eq_ignore_ascii_case(&self.sha256))
    }

    fn file_digest(&self, paths: &WorkspacePaths) -> Result<String> {
        let raw = &self.source_ref;
        ensure!(
            !raw.trim().is_empty() && !raw.contains(['\\', ':']),
            "invalid source_ref"
        );
        guarded(&paths.repo_root, true)?;
        let mut path = paths.repo_root.canonicalize()?;
        for part in raw.split('/') {
            ensure!(!matches!(part, "" | "." | ".."), "invalid path component");
            path.push(part);
            ensure!(
                !fs::symlink_metadata(&path)?.is_symlink(),
                "linked evidence"
            );
        }
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_file() && (1..=MAX_BYTES).contains(&meta.len()),
            "invalid evidence file"
        );
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Darwin <sys/fcntl.h>: also reject links swapped in during the walk.
            const O_NOFOLLOW_ANY: i32 = 0x20000000;
            const O_NONBLOCK: i32 = 0x00000004;
            options.custom_flags(O_NOFOLLOW_ANY | O_NONBLOCK);
        }
        let file = options.open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let opened = file.metadata()?;
            ensure!(
                (meta.dev(), meta.ino()) == (opened.dev(), opened.ino()),
                "evidence replaced"
            );
        }
        let mut hasher = Sha256::new();
        let size = io::copy(&mut file.take(MAX_BYTES + 1), &mut hasher)?;
        ensure!(size == meta.len(), "evidence size changed");
        Ok(format!("{:x}", hasher.finalize()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_rejects_unsafe_paths_and_oversized_files() -> Result<()> {
        let p = super::super::tests::fixture("unsafe-coverage", true)?;
        let mut reg = load_study(&p, "test")?.registration;
        let e = reg.universe_evidence.as_mut().context("roster")?;
        e.sha256.make_ascii_uppercase();
        assert!(e.verified(&p));
        let roster = p.repo_root.join("archive/roster");
        for path in [
            roster.to_string_lossy().as_ref(),
            "archive/../archive/roster",
            "archive",
        ] {
            e.source_ref = path.into();
            assert!(!e.verified(&p));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&roster, p.repo_root.join("file-link"))?;
            symlink(p.repo_root.join("archive"), p.repo_root.join("dir-link"))?;
            for path in ["file-link", "dir-link/roster"] {
                e.source_ref = path.into();
                assert!(!e.verified(&p));
            }
        }
        e.source_ref = "archive/roster".into();
        fs::File::create(roster)?.set_len(MAX_BYTES + 1)?;
        e.sha256 = format!("{:x}", Sha256::digest(vec![0; MAX_BYTES as usize + 1]));
        assert!(!e.verified(&p));
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}
