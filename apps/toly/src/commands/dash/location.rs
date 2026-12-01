//! Where the dashboard was opened, in words.

use crate::app::App;
use std::fs;
use std::path::Path;

/// Entry of a repository root: a directory, or a file pointing at one in a worktree.
const GIT_ENTRY: &str = ".git";

/// File naming what is checked out.
const GIT_HEAD: &str = "HEAD";

/// Start of a `HEAD` that is on a branch.
const BRANCH_REF: &str = "ref: refs/heads/";

/// Start of a worktree's `.git` file.
const GIT_DIR_POINTER: &str = "gitdir: ";

/// The branch checked out in the repository holding `dir`, read without running git.
pub(in crate::commands::dash) fn branch_of(dir: &Path) -> Option<String> {
    let root = dir.ancestors().find(|dir| dir.join(GIT_ENTRY).exists())?;
    let entry = root.join(GIT_ENTRY);
    let git_dir = if entry.is_dir() {
        entry
    } else {
        let pointer = fs::read_to_string(entry).ok()?;
        root.join(pointer.trim().strip_prefix(GIT_DIR_POINTER)?)
    };
    let head = fs::read_to_string(git_dir.join(GIT_HEAD)).ok()?;
    head.trim().strip_prefix(BRANCH_REF).map(str::to_owned)
}

/// `path` written from the home directory.
pub(in crate::commands::dash) fn from_home(app: &App, path: &Path) -> String {
    path.strip_prefix(&app.paths.home_dir).map_or_else(
        |_| path.display().to_string(),
        |below| Path::new("~").join(below).display().to_string(),
    )
}

/// `text` with the paths below `home` written from `~`, so that more of a line shows.
pub(in crate::commands::dash) fn shorten_home(text: &str, home: &Path) -> String {
    let below = format!("{}{}", home.display(), std::path::MAIN_SEPARATOR);
    text.replace(&below, "~/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_below_the_home_are_shortened() {
        let home = Path::new("/home/me");

        let shown = shorten_home("move /home/me/a to /home/me/b, not /home/meal/c", home);

        assert_eq!(shown, "move ~/a to ~/b, not /home/meal/c");
    }
}
