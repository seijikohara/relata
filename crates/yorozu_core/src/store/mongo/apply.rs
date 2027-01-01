//! Sends the changes of documents.

use super::{
    changes::Step,
    channel::Channel,
    failure::{self, Failure},
    values,
};
use crate::{
    Error,
    store::{ChangeReport, DocumentChange},
};

type Report = ChangeReport<DocumentChange>;

/// Performs all changes or none.
pub(super) async fn together(
    mut channel: Channel,
    database: &str,
    steps: Vec<Step>,
) -> Result<Report, Failure> {
    channel.begin().await?;
    for step in &steps {
        if let Err(mut failure) = send(&mut channel, database, step).await {
            channel.abort().await;
            // Another transaction changes the document at the same time.
            if failure.code == failure::WRITE_CONFLICT {
                failure.error = Error::Conflict(step.subject.clone());
            }
            return Err(failure);
        }
    }
    match channel.commit().await {
        Ok(()) => Ok(report(steps)),
        // The primary server has all changes, so the user can reverse them.
        Err(failure) if failure.is_saved => Ok(Report {
            failure: Some(failure.error),
            ..report(steps)
        }),
        Err(failure) => Err(failure),
    }
}

/// Performs the changes one after the other, and stops at the first failure.
pub(super) async fn each(
    mut channel: Channel,
    database: &str,
    mut steps: Vec<Step>,
) -> Result<Report, Failure> {
    for index in 0..steps.len() {
        let Err(failure) = send(&mut channel, database, &steps[index]).await else {
            continue;
        };
        // The primary server can save a change that the other servers do not confirm.
        let applied = index + usize::from(failure.is_saved);
        if applied == 0 {
            return Err(failure);
        }
        steps.truncate(applied);
        return Ok(Report {
            failure: Some(failure.error),
            refused: (!failure.is_saved).then_some(index),
            ..report(steps)
        });
    }
    Ok(report(steps))
}

async fn send(channel: &mut Channel, database: &str, step: &Step) -> Result<(), Failure> {
    let Some(command) = &step.command else {
        return Ok(());
    };
    let answer = channel.run(database, command.clone()).await?;
    match answer.get("n").and_then(values::as_count) {
        // The condition contains the content that the user saw.
        Some(0) => Err(Error::Conflict(step.subject.clone()).into()),
        _ => Ok(()),
    }
}

/// Reports that the server performed all steps.
fn report(steps: Vec<Step>) -> Report {
    let applied = steps.len();
    let undo: Option<Vec<_>> = steps.into_iter().rev().map(|step| step.undo).collect();
    ChangeReport {
        applied,
        failure: None,
        refused: None,
        // A list with a gap could create a state that did not exist.
        undo: undo.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Data;

    fn step(undo: Option<i32>) -> Step {
        Step {
            command: None,
            text: None,
            subject: String::new(),
            undo: undo.map(|number| DocumentChange::Insert(Data::integer(number))),
        }
    }

    #[test]
    fn a_report_reverses_all_changes_or_none() {
        let undo = |steps: Vec<Step>| report(steps).undo;
        let expected = [2, 1].map(|number| DocumentChange::Insert(Data::integer(number)));
        assert_eq!(undo(vec![step(Some(1)), step(Some(2))]), expected);
        assert_eq!(undo(vec![step(Some(1)), step(None), step(Some(3))]), []);
        assert_eq!(report(vec![step(None)]).applied, 1);
    }
}
