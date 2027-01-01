use super::{
    super::{Place, PlaceKind, changes::Step, request::Read},
    *,
};

/// Creates a change with a statement for the row and one for the static columns.
fn draft() -> Option<Draft> {
    let step = |text: &str| Step {
        text: text.to_owned(),
        row: Read::settled(&Place::new(PlaceKind::Table, ["a", "b"]), "id", "id = 1"),
        undo: DocumentChange::Insert(Data::text(text)),
    };
    Some(Draft {
        steps: vec![step("UPDATE 1"), step("UPDATE 2")],
        notes: Vec::new(),
        subject: "the row id = 1".to_owned(),
        is_insert: false,
    })
}

/// Creates a change with one statement.
fn draft_of_a_row() -> Option<Draft> {
    let mut draft = draft();
    draft.iter_mut().for_each(|draft| draft.steps.truncate(1));
    draft
}

/// Returns the state during the statement `step` of the change after `applied` ones.
fn progress(applied: usize, step: usize, is_sent: bool) -> Progress {
    let change = DocumentChange::Insert(Data::Null);
    Progress {
        applied: Cell::new(applied),
        undo: RefCell::new(vec![change; applied + step]),
        step: Cell::new(step),
        is_sent: Cell::new(is_sent),
        failure: RefCell::default(),
    }
}

#[test]
fn the_position_of_a_statement_decides_its_unknown_result() {
    let unknown = || Error::Incomplete("No answer.".to_owned());
    for (is_sent, error, reason) in [
        (true, unknown(), "No answer."),
        (true, Error::Canceled, CANCELED),
        (true, Error::Closed, CLOSED),
    ] {
        let report = progress(0, 0, is_sent).report(Err(error.clone()), &[draft_of_a_row()]);
        assert_eq!(report.unwrap_err(), Error::Unclear(reason.to_owned()));
        // The server certainly does not have the second statement.
        let report = progress(0, 0, is_sent).report(Err(error.clone()), &[draft()]);
        let text =
            format!("{reason} Yorozu did not send the statement for the static columns: UPDATE 2.");
        assert_eq!(report.unwrap_err(), Error::Unclear(text));

        let report = progress(0, 1, is_sent).report(Err(error), &[draft()]);
        let report = report.unwrap();
        assert_eq!((report.applied, report.refused), (0, Some(0)));
        assert_eq!(report.undo.len(), 1);
        let Some(Error::Incomplete(text)) = report.failure else {
            panic!("{report:?}");
        };
        assert!(text.contains("is unknown: UPDATE 2"), "{text}");
        assert!(text.ends_with(reason), "{text}");
    }
}

#[test]
fn a_statement_that_did_not_start_changes_nothing() {
    for error in [Error::Canceled, Error::Closed] {
        let report = progress(0, 0, false).report(Err(error.clone()), &[draft()]);
        assert_eq!(report.unwrap_err(), error);

        // The connection ended between two changes.
        let report = progress(2, 0, false).report(Err(error.clone()), &[None, None, draft()]);
        let report = report.unwrap();
        assert_eq!((report.applied, report.refused), (2, None));
        assert_eq!(report.failure, Some(error.clone()));

        // The first statement stays, so the change is not complete.
        let report = progress(0, 1, false).report(Err(error), &[draft()]);
        let Some(Error::Incomplete(text)) = report.unwrap().failure else {
            panic!("the server performed a part");
        };
        assert!(text.contains("but not its static columns"), "{text}");
    }
}

#[test]
fn a_refusal_names_its_change() {
    let conflict = Error::Conflict("the row id = 1".to_owned());
    let report = progress(1, 0, true).report(Err(conflict.clone()), &[None, draft()]);
    let report = report.unwrap();
    assert_eq!((report.applied, report.refused), (1, Some(1)));
    assert_eq!(report.failure, Some(conflict.clone()));

    // A change without an effect does not hide the position of the refused one.
    let mut state = progress(1, 0, true);
    state.undo = RefCell::default();
    let report = state.report(Err(conflict), &[None, draft()]).unwrap();
    assert_eq!((report.applied, report.refused), (1, Some(1)));
}

#[test]
fn a_cancellation_after_a_failure_does_not_replace_it() {
    let state = progress(0, 0, true);
    state
        .failure
        .replace(Some(Error::Incomplete("No answer.".to_owned())));
    let report = state.report(Err(Error::Canceled), &[draft_of_a_row()]);
    let expected = Error::Unclear("No answer.".to_owned());
    assert_eq!(report.unwrap_err(), expected);
}
