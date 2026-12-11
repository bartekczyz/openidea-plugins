//! Every user-facing text, in one place.

pub const LOADING_TASK: &str = "Loading branch info...";
pub const DELETING_TASK: &str = "Deleting branches...";
pub const RESTORING_TASK: &str = "Restoring branches...";

pub const GIT_MISSING_TITLE: &str = "Cannot Find Git";
pub const GIT_MISSING_BODY: &str = "Cannot find git executable.";
pub const GIT_UNSUPPORTED_BODY: &str = "Your version of git is not supported. Git 2.23 or newer is required.";
pub const LIST_FAILED_TITLE: &str = "Cannot List Branches";
pub const NO_REPOSITORY_BODY: &str = "Can't find git repository";

pub const HEADER: &str = "Local branches without tracked branch (unchecked ones are not fully merged to HEAD):";
pub const EMPTY_HINT: &str =
    "Run \"Delete Old Branches...\" from the Git branches popup or the Tools menu to list branches.";
pub const NO_BRANCHES: &str = "No local branches without a tracked branch.";
pub const SELECT_ALL: &str = "Select all";
pub const SELECT_NONE: &str = "Select none";
pub const DELETE_SELECTED: &str = "Delete selected";
pub const REFRESH: &str = "Refresh";

pub const FORCE_TITLE: &str = "Branch Not Fully Merged";
pub const DELETED_TITLE: &str = "Delete Old Branches";
pub const DELETE_FAILED_TITLE: &str = "Branch Deletion Failed";
pub const RESTORE_ACTION: &str = "Restore";
pub const RESTORED_TITLE: &str = "Branches Restored";
pub const RESTORE_FAILED_TITLE: &str = "Branch Restore Failed";

/// Body of the force-delete confirmation for `name`.
pub fn force_body(name: &str) -> String {
    format!("Branch \"{name}\" is not fully merged into HEAD.\nDelete it anyway?")
}
