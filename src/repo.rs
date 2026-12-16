//! A repository ent can show as a tab or fan a command out over.
//!
//! One repository, described the way both `ent` and `entui` need to describe a
//! repo they are about to open: where it is on disk, what to call it, which
//! branch holds its issues, and which remote to sync that branch with.  A
//! `Repo` is deliberately a plain description with no behaviour of its own -
//! it carries no error type and reads no files - because the two ways it gets
//! made are the whole of what ent knows about a repository's identity, and
//! neither of them should have to share code with the other:
//!
//! * [`crate::discover`] scans a directory tree and builds one `Repo` per
//!   repository it finds that holds an issue database.  This is the only way
//!   to work across more than one repository: the scan result *is* the list of
//!   repositories, with nothing for the user to maintain.
//! * `entui`'s `RepoTarget` and `ent`'s `Target` wrap a `Repo` (or name the
//!   process's current directory) and open its issue branch.
//!
//! There is deliberately no manifest or collection file behind this: the
//! repositories ent works across are the ones on disk that the scan found, not
//! a list written down somewhere, so `Repo` is a description of a thing that is
//! already there rather than the parsed form of a thing the user typed.

use std::path::PathBuf;

/// The issue branch a repository is opened on when nothing names one, matching
/// `ent`'s and `entui`'s default.
pub const DEFAULT_BRANCH: &str = "entomologist-data";

/// The remote a repository syncs with when nothing names one.
pub const DEFAULT_REMOTE: &str = "origin";

/// A single repository ent can open: where it lives, what to call it, and
/// which branch and remote to reach its issues through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub path: PathBuf,
    pub name: String,
    pub branch: String,
    pub remote: String,
}
