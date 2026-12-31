//! The editor for the text of a value.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{Focusable as _, Subscription};
use yorozu::ui::data_editor::{DataEditor, DataEditorEvent};
use yorozu_core::Data;

use super::{stage::Stage, *};

type Events = Rc<RefCell<Vec<DataEditorEvent>>>;

impl<'a> Stage<'a, DataEditor> {
    /// Shows a value, and collects the events for the owner.
    fn with_text(cx: &'a mut TestAppContext, text: &str) -> (Self, Events, Subscription) {
        let value = Data::parse(text).unwrap();
        let mut stage = Self::new(cx, |window, cx| DataEditor::new(&value, window, cx));
        let events = Events::default();
        let (part, list) = (stage.part.clone(), events.clone());
        let subscription = stage.act(|window, cx| {
            part.focus_handle(cx).focus(window, cx);
            cx.subscribe(&part, move |_, event: &DataEditorEvent, _| {
                list.borrow_mut().push(event.clone());
            })
        });
        (stage, events, subscription)
    }

    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    /// Returns the value as text, or the problem.
    fn state(&mut self) -> Result<String, String> {
        self.update(|editor, _, _| match editor.value() {
            Some(value) => Ok(value.to_text()),
            None => Err(editor.problem().unwrap().to_string()),
        })
    }
}

#[gpui_kit::test]
fn the_owner_gets_the_changed_value(cx: &mut TestAppContext) {
    let (mut stage, events, _subscription) = Stage::with_text(cx, "{a: 1}");
    assert_eq!(stage.state().unwrap(), r#"{"a": 1}"#);
    assert!(!stage.update(|editor, _, cx| editor.is_changed(cx)));
    stage.press("cmd-a");
    stage.write("[1, 2.50]");
    assert!(stage.update(|editor, _, cx| editor.is_changed(cx)));
    assert!(events.borrow().contains(&DataEditorEvent::Change));
    events.borrow_mut().clear();
    stage.press("cmd-enter");
    let value = Data::parse("[1, 2.50]").unwrap();
    assert_eq!(*events.borrow(), [DataEditorEvent::Accept(value.clone())]);
    stage.act(|window, cx| window.click("accept-value", cx));
    assert_eq!(
        events.borrow().last(),
        Some(&DataEditorEvent::Accept(value))
    );
}

#[gpui_kit::test]
fn a_text_that_is_no_value_cannot_be_accepted(cx: &mut TestAppContext) {
    let (mut stage, events, _subscription) = Stage::with_text(cx, "{a: 1}");
    stage.press("cmd-a");
    stage.write("open");
    assert_eq!(stage.state().unwrap_err(), "A text needs quotation marks");
    let is_disabled = stage.act(|window, _| window.find("accept-value").disabled());
    assert_eq!(is_disabled, Some(true));
    events.borrow_mut().clear();
    stage.press("cmd-enter");
    assert_eq!(*events.borrow(), []);
    // The key moved the cursor to the problem.
    stage.write("7");
    assert_eq!(stage.state().unwrap_err(), "The text is not a number");
    stage.press("cmd-a");
    stage.write("7");
    assert_eq!(stage.state().unwrap(), "7");
}

#[gpui_kit::test]
fn the_owner_can_reject_a_value(cx: &mut TestAppContext) {
    let (mut stage, events, _subscription) = Stage::with_text(cx, "7");
    stage.press("cmd-enter");
    stage.update(|editor, _, cx| editor.reject("The identifier cannot change.", cx));
    let reason = "The identifier cannot change.";
    assert_eq!(stage.state().unwrap_err(), reason);
    events.borrow_mut().clear();
    stage.press("cmd-enter");
    assert_eq!(*events.borrow(), []);
    // The next text is another value.
    stage.press("cmd-down");
    stage.write("5");
    assert_eq!(stage.state().unwrap(), "75");
}

#[gpui_kit::test]
fn another_value_replaces_the_text(cx: &mut TestAppContext) {
    let (mut stage, events, _subscription) = Stage::with_text(cx, "7");
    stage.press("cmd-a");
    stage.write("{");
    stage.update(|editor, window, cx| editor.set_value(&Data::Null, window, cx));
    assert_eq!(stage.state().unwrap(), "null");
    assert!(!stage.update(|editor, _, cx| editor.is_changed(cx)));
    events.borrow_mut().clear();
    stage.press("escape");
    assert_eq!(*events.borrow(), [DataEditorEvent::Cancel]);
    stage.act(|window, cx| window.click("cancel-value", cx));
    assert_eq!(events.borrow().len(), 2);
}
