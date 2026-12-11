//! The Branch Cleaner view as data. Pure: no host calls.

use crate::messages::{DELETE_SELECTED, EMPTY_HINT, HEADER, NO_BRANCHES, REFRESH};
use crate::model::{Session, checked_count, row_key, status_text, toggle_all_label};
use openidea_plugin::views::{Body, Button, Field, FieldValue, View};

pub(crate) const BUTTON_REFRESH: &str = "refresh";
pub(crate) const BUTTON_TOGGLE_ALL: &str = "toggle-all";
pub(crate) const BUTTON_DELETE: &str = "delete";
const HEADER_KEY: &str = "header";

/// The view for the loaded list, or the hint when nothing is loaded.
pub(crate) fn render(session: Option<&Session>) -> View {
    let refresh = Button::new(BUTTON_REFRESH, REFRESH).icon("refresh");
    let Some(session) = session else {
        return View::message(EMPTY_HINT).button(refresh);
    };
    let rows = &session.rows;
    let view = if rows.is_empty() {
        View::message(NO_BRANCHES)
    } else {
        let mut fields = vec![Field::new(HEADER_KEY, "", FieldValue::label(HEADER))];
        fields.extend(
            rows.iter().enumerate().map(|(i, r)| Field::new(&row_key(i), &r.name, FieldValue::Checkbox(r.checked))),
        );
        View::new(Body::Form(fields))
    };
    view.button(refresh)
        .button(Button::new(BUTTON_TOGGLE_ALL, toggle_all_label(rows)).enabled(!rows.is_empty()))
        .button(Button::new(BUTTON_DELETE, DELETE_SELECTED).enabled(checked_count(rows) > 0))
        .status(&status_text(rows, &session.root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BranchRow, Merged};

    fn session(rows: &[(&str, bool)]) -> Session {
        Session {
            root: "/repo".into(),
            rows: rows
                .iter()
                .map(|&(n, c)| BranchRow {
                    name: n.into(),
                    merged: if c { Merged::Ancestor } else { Merged::No },
                    checked: c,
                    stale_worktree: false,
                })
                .collect(),
        }
    }

    #[test]
    fn hint_when_nothing_is_loaded() {
        let view = render(None);
        assert_eq!(view.body, Body::Message(EMPTY_HINT.into()));
        assert_eq!(view.toolbar, vec![Button::new("refresh", "Refresh").icon("refresh")]);
        assert_eq!(view.status, None);
    }

    #[test]
    fn empty_list_disables_the_actions() {
        let view = render(Some(&session(&[])));
        assert_eq!(view.body, Body::Message(NO_BRANCHES.into()));
        assert_eq!(
            view.toolbar,
            vec![
                Button::new("refresh", "Refresh").icon("refresh"),
                Button::new("toggle-all", "Select all").enabled(false),
                Button::new("delete", "Delete selected").enabled(false),
            ]
        );
        assert_eq!(view.status.as_deref(), Some("0 of 0 selected · /repo"));
    }

    #[test]
    fn lists_branches_as_checkboxes() {
        let view = render(Some(&session(&[("a", false), ("b", true)])));
        assert_eq!(
            view.body,
            Body::Form(vec![
                Field::new("header", "", FieldValue::label(HEADER)),
                Field::new("row:0", "a", FieldValue::Checkbox(false)),
                Field::new("row:1", "b", FieldValue::Checkbox(true)),
            ])
        );
        assert_eq!(view.toolbar[1], Button::new("toggle-all", "Select all"));
        assert_eq!(view.toolbar[2], Button::new("delete", "Delete selected"));
        assert_eq!(view.status.as_deref(), Some("1 of 2 selected · /repo"));
    }

    #[test]
    fn all_checked_offers_select_none() {
        let view = render(Some(&session(&[("a", true)])));
        assert_eq!(view.toolbar[1], Button::new("toggle-all", "Select none"));
    }
}
