//! Every user-facing text, in one place.

pub(crate) const LOADING_TASK: &str = "Loading branch info...";
pub(crate) const DELETING_TASK: &str = "Deleting branches...";
pub(crate) const RESTORING_TASK: &str = "Restoring branches...";

pub(crate) const GIT_MISSING_TITLE: &str = "Cannot Find Git";
pub(crate) const GIT_MISSING_BODY: &str = "Cannot find git executable.";
pub(crate) const GIT_UNSUPPORTED_BODY: &str = "Your version of git is not supported. Git 2.23 or newer is required.";
pub(crate) const LIST_FAILED_TITLE: &str = "Cannot List Branches";
pub(crate) const NO_REPOSITORY_BODY: &str = "Can't find git repository";

pub(crate) const HEADER: &str = "Local branches without tracked branch (unchecked ones are not fully merged to HEAD):";
pub(crate) const EMPTY_HINT: &str =
    "Run \"Delete Old Branches...\" from the Git branches popup or the Tools menu to list branches.";
pub(crate) const NO_BRANCHES: &str = "No local branches without a tracked branch.";
pub(crate) const SELECT_ALL: &str = "Select all";
pub(crate) const SELECT_NONE: &str = "Select none";
pub(crate) const DELETE_SELECTED: &str = "Delete selected";
pub(crate) const REFRESH: &str = "Refresh";

pub(crate) const FORCE_TITLE: &str = "Branch Not Fully Merged";
pub(crate) const DELETED_TITLE: &str = "Delete Old Branches";
pub(crate) const DELETE_FAILED_TITLE: &str = "Branch Deletion Failed";
pub(crate) const RESTORE_ACTION: &str = "Restore";
pub(crate) const RESTORED_TITLE: &str = "Branches Restored";
pub(crate) const RESTORE_FAILED_TITLE: &str = "Branch Restore Failed";

/// Body of the force-delete confirmation for `name`.
pub(crate) fn force_body(name: &str) -> String {
    format!("Branch \"{name}\" is not fully merged into HEAD.\nDelete it anyway?")
}
