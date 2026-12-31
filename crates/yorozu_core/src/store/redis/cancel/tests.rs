use std::future::{pending, ready};

use tokio::{sync::oneshot, task::yield_now};

use super::*;

const CHANGE: Task = Task {
    kind: Kind::Waiting,
    is_reading: false,
    is_transaction: false,
};
const READER: Task = Task {
    is_reading: true,
    ..CHANGE
};
const SCRIPT: Task = Task {
    kind: Kind::Script,
    ..CHANGE
};

fn error(line: &str) -> Value {
    redis::parse_redis_value(format!("-{line}\r\n").as_bytes()).unwrap()
}

fn killed() -> Value {
    error("ERR Error running script: Script killed by user with SCRIPT KILL.")
}

fn text(text: &str) -> Value {
    Value::BulkString(text.into())
}

/// The answer that arrives first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum First {
    Command,
    Request,
}

/// Settles a command after its request is on its way. The two answers arrive one after the
/// other.
async fn settled(
    first: First,
    answer: Value,
    confirmation: Result<bool, Error>,
    task: Task,
) -> Result<End, Error> {
    let (send_answer, answered) = oneshot::channel();
    let (send_confirmation, confirmed) = oneshot::channel();
    let is_requested = Cell::new(false);
    let running: Running<'_> = Box::pin(async { Ok(vec![answered.await.unwrap()]) });
    let interruption = async {
        is_requested.set(true);
        confirmed.await.unwrap()
    };
    let server = async {
        let mut answer = Some((send_answer, answer));
        // The request has to start before the first answer.
        yield_now().await;
        if first == First::Command {
            let (sender, answer) = answer.take().unwrap();
            sender.send(answer).unwrap();
            yield_now().await;
        }
        // The caller does not wait for the rest after a failed request.
        let _ = send_confirmation.send(confirmation);
        yield_now().await;
        if let Some((sender, answer)) = answer {
            let _ = sender.send(answer);
        }
    };
    let settle = settle(running, interruption, &is_requested, task);
    let (result, ()) = tokio::join!(settle, server);
    result
}

#[tokio::test]
async fn the_order_of_the_answers_has_no_effect() {
    for first in [First::Command, First::Request] {
        for (answer, is_ended, task) in [
            (Value::Nil, true, CHANGE),
            (Value::Nil, true, READER),
            (error("UNBLOCKED client unblocked"), true, CHANGE),
            (killed(), false, SCRIPT),
        ] {
            let result = settled(first, answer.clone(), Ok(is_ended), task).await;
            assert_eq!(result, Ok(End::Stopped), "{first:?} {answer:?}");
        }
        // The command ended before the request reached the server.
        for (answer, task) in [
            (text("a"), CHANGE),
            (text("a"), READER),
            (Value::Nil, CHANGE),
            (Value::Int(1), SCRIPT),
            (error("ERR wrong type"), CHANGE),
        ] {
            let result = settled(first, answer.clone(), Ok(false), task).await;
            assert_eq!(result, Ok(End::Answered(vec![answer])), "{first:?}");
        }
    }
}

#[tokio::test]
async fn an_answer_before_the_request_is_the_result() {
    for answer in [text("a"), Value::Nil] {
        let running: Running<'_> = Box::pin(ready(Ok(vec![answer.clone()])));
        let result = settle(running, pending(), &Cell::new(false), CHANGE).await;
        assert_eq!(result, Ok(End::Answered(vec![answer])));
    }
}

#[tokio::test]
async fn an_answer_without_a_confirmation_can_be_unclear() {
    let lost = || Err(failed("The connection ended."));
    let result = settled(First::Command, Value::Nil, lost(), READER).await;
    assert_eq!(result, Ok(End::Stopped));
    let result = settled(First::Command, Value::Nil, lost(), CHANGE).await;
    assert!(matches!(result, Err(Error::Incomplete(_))), "{result:?}");
    // The answer itself shows how the command ended.
    let result = settled(First::Command, text("a"), lost(), CHANGE).await;
    assert_eq!(result, Ok(End::Answered(vec![text("a")])));
    let result = settled(First::Command, killed(), lost(), SCRIPT).await;
    assert_eq!(result, Ok(End::Stopped));
    // The command can still run.
    let result = settled(First::Request, Value::Nil, lost(), READER).await;
    assert!(matches!(result, Err(Error::CancelFailed(_))), "{result:?}");
}

#[test]
fn a_name_shows_how_to_end_the_command() {
    assert_eq!(Kind::of(b"EvalSha_RO"), Kind::Script);
    assert_eq!(Kind::of(b"FCALL"), Kind::Function);
    assert_eq!(Kind::of(b"BLPOP"), Kind::Waiting);
}

#[test]
fn a_transaction_continues_after_the_end_of_its_script() {
    let transaction = Task {
        is_transaction: true,
        ..SCRIPT
    };
    let queued = Value::SimpleString("QUEUED".to_owned());
    let answers = vec![queued, Value::Array(vec![Value::Okay, killed()])];
    assert_eq!(
        end(answers.clone(), false, transaction),
        End::Answered(answers.clone())
    );
    assert_eq!(end(answers, false, SCRIPT), End::Stopped);
}
