//! The panel with all parts of the selected document, and with the editor for its text.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use yorozu_core::{Data, PlaceKind};

use super::{
    DocumentsTab,
    edits::Origin,
    grid::{Body, Row},
    pending::{Key, with_fields},
    title,
};
use crate::{
    assets::IconName,
    theme::{BODY, CAPTION},
    ui::{
        data_editor::{DataEditor, DataEditorEvent},
        data_tree::DataTree,
        dialogs::{form, input_field},
        elements::{caption, copy, icon_button},
        notices,
    },
};

/// The document of the text.
#[derive(Clone)]
pub(super) enum Subject {
    /// A new document, which the table does not show yet.
    New,
    Row(Origin),
}

/// The state of the panel.
pub(super) struct Panel {
    tree: Entity<DataTree>,
    /// The document of the tree.
    shown: Option<(Key, Body)>,
    editing: Option<Editing>,
}

/// The open text of a document.
struct Editing {
    subject: Subject,
    editor: Entity<DataEditor>,
    /// The identifiers of the two nodes of a new relationship.
    ends: Option<[Entity<InputState>; 2]>,
    /// The reason why the place does not accept the new relationship. The editor does not show
    /// the reason, because the user can also solve the problem in the fields of the nodes.
    problem: Option<SharedString>,
    /// Whether the user changed the text.
    is_changed: bool,
    _subscriptions: Vec<Subscription>,
}

impl Panel {
    pub fn new(tree: Entity<DataTree>) -> Self {
        Self {
            tree,
            shown: None,
            editing: None,
        }
    }

    /// Returns the document of the open text.
    pub fn subject(&self) -> Option<&Subject> {
        self.editing.as_ref().map(|editing| &editing.subject)
    }

    /// Returns the start of the edit of an old document.
    pub fn origin_mut(&mut self) -> Option<&mut Origin> {
        match &mut self.editing.as_mut()?.subject {
            Subject::Row(origin) => Some(origin),
            Subject::New => None,
        }
    }

    /// Returns whether the user loses a text if the panel closes.
    pub fn has_changes(&self) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|editing| editing.is_changed)
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }
}

impl DocumentsTab {
    /// Shows the selected document in the tree.
    pub(super) fn update_panel(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_row(cx).map(|row| (row.key, row.value));
        let is_same = match (&self.panel.shown, &selected) {
            (Some((_, shown)), Some((_, selected))) => shown.is_same(selected),
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        if let Some((_, value)) = &selected {
            let value = (**value).clone();
            self.panel
                .tree
                .update(cx, |tree, cx| tree.set_value(value, cx));
        }
        self.panel.shown = selected;
        cx.notify();
    }

    /// Opens the text of the selected document.
    pub(super) fn edit_selected_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.selected_row(cx)
            && self.settle(window, cx)
        {
            self.edit_document(&row.key, window, cx);
        }
    }

    /// Opens the text of a document.
    pub(super) fn edit_document(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.position(key, cx);
        let Some(row) = row.and_then(|row| self.grid.read(cx).rows(cx).get(row).cloned()) else {
            return;
        };
        if let Some(reason) = self.refusal(&row, None) {
            let title = format!("Cannot change the {}", self.words.one);
            notices::inform(title, reason, window, cx);
            return;
        }
        let subject = Subject::Row(self.origin(&row));
        self.open_editor(subject, &row.value, window, cx);
    }

    pub(super) fn open_editor(
        &mut self,
        subject: Subject,
        value: &Data,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| DataEditor::new(value, window, cx));
        let subscription =
            cx.subscribe_in(
                &editor,
                window,
                |this, editor, event, window, cx| match event {
                    DataEditorEvent::Change => {
                        let is_changed = editor.read(cx).is_changed(cx);
                        if let Some(editing) = &mut this.panel.editing {
                            editing.is_changed = is_changed;
                            editing.problem = None;
                        }
                        cx.notify();
                    }
                    DataEditorEvent::Accept(value) => {
                        this.accept_text(value.clone(), window, cx);
                    }
                    DataEditorEvent::Cancel => this.close_editor(window, cx),
                },
            );
        let needs_ends =
            matches!(subject, Subject::New) && self.place.kind == PlaceKind::RelationshipType;
        let ends = needs_ends.then(|| {
            [(); 2].map(|()| {
                cx.new(|cx| InputState::new(window, cx).placeholder("The elementId of a node"))
            })
        });
        let mut subscriptions = vec![subscription];
        subscriptions.extend(ends.iter().flatten().map(|end| {
            cx.subscribe_in(end, window, |this, _, event, window, cx| {
                this.handle_end(event, window, cx);
            })
        }));
        match &ends {
            Some([start, _]) => start.update(cx, |start, cx| start.focus(window, cx)),
            None => editor.focus_handle(cx).focus(window, cx),
        }
        self.panel.editing = Some(Editing {
            subject,
            editor,
            ends,
            problem: None,
            is_changed: false,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// Follows the identifiers of the nodes. Return accepts the relationship.
    fn handle_end(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.panel.editing else {
            return;
        };
        match event {
            InputEvent::Change => {
                editing.is_changed = true;
                editing.problem = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(value) = editing.editor.read(cx).value().cloned() {
                    self.accept_text(value, window, cx);
                }
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    /// Creates the content of the open document from a text.
    fn text_content(&self, new: Data, cx: &App) -> Result<Data, String> {
        let editing = self.panel.editing.as_ref().ok_or("The text is closed.")?;
        let mut value = match &editing.subject {
            Subject::New => with_fields(&self.blank(), new, self.words)?,
            Subject::Row(origin) => with_fields(&origin.value, new, self.words)?,
        };
        if let (Data::Relationship(relationship), Some(ends)) = (&mut value, &editing.ends) {
            let [start, end] = ends
                .each_ref()
                .map(|end| end.read(cx).value().trim().to_owned());
            if start.is_empty() || end.is_empty() {
                return Err("Enter the elementId of both nodes.".to_owned());
            }
            (relationship.start, relationship.end) = (start, end);
        }
        Ok(value)
    }

    /// Adds the text to the changes, and closes it. The function returns `false` and explains
    /// the reason if the place does not accept the content.
    fn accept_text(&mut self, new: Data, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editing) = &self.panel.editing else {
            return true;
        };
        let (subject, editor) = (editing.subject.clone(), editing.editor.clone());
        let content = self.text_content(new, cx);
        let result = content.and_then(|content| match &subject {
            Subject::New => self.add(vec![content], window, cx),
            Subject::Row(origin) => self.replace(origin, content, window, cx),
        });
        match result {
            Ok(()) => {
                self.close_editor(window, cx);
                true
            }
            Err(reason) => {
                match &mut self.panel.editing {
                    Some(editing) if editing.ends.is_some() => {
                        editing.problem = Some(reason.into());
                        cx.notify();
                    }
                    _ => editor.update(cx, |editor, cx| editor.reject(reason, cx)),
                }
                false
            }
        }
    }

    /// Accepts the open text. The function returns `false` if the text is not valid, and moves
    /// the focus to the text.
    pub(super) fn settle_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editing) = &self.panel.editing else {
            return true;
        };
        if !editing.is_changed {
            self.close_editor(window, cx);
            return true;
        }
        let editor = editing.editor.clone();
        let value = editor.read(cx).value().cloned();
        let is_accepted = value.is_some_and(|value| self.accept_text(value, window, cx));
        if !is_accepted {
            editor.focus_handle(cx).focus(window, cx);
        }
        is_accepted
    }

    /// Closes the text without a change.
    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.editing.take().is_some() {
            self.grid.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn render_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let panel = v_flex()
            .id("document-panel")
            .size_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar);
        if let Some(editing) = &self.panel.editing {
            return panel
                .child(self.render_editor(editing, cx))
                .into_any_element();
        }
        let Some(row) = self.selected_row(cx) else {
            let text = format!("Select a {} to see all of its fields.", self.words.one);
            return panel.child(caption(text, cx).p_4()).into_any_element();
        };
        let refusal = self.document_refusal(&row.key);
        panel
            .child(self.render_panel_header(&row, cx))
            .children(refusal.map(|reason| refusal_line(reason, cx)))
            .child(div().flex_1().min_h_0().child(self.panel.tree.clone()))
            .into_any_element()
    }

    fn render_panel_header(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let copied = row.value.clone();
        let name = format!("the {}", self.words.one);
        let refusal = self.refusal(row, None);
        h_flex()
            .flex_none()
            .h_9()
            .gap_1()
            .pl_4()
            .pr_2()
            .child(panel_title(title(self.words.one)))
            .child(
                icon_button(
                    "copy-document",
                    IconName::Copy,
                    format!("Copy the {}", self.words.one),
                )
                .on_click(move |_, window, cx| {
                    copy(copied.to_pretty_text(), &name, window, cx);
                }),
            )
            .when(refusal.is_none(), |this| {
                this.child(
                    Button::new("edit-document")
                        .ghost()
                        .small()
                        .icon(IconName::Pencil)
                        .label("Edit")
                        .tooltip("Change the text of all fields")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.edit_selected_document(window, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn render_editor(&self, editing: &Editing, cx: &mut Context<Self>) -> AnyElement {
        let name = match &editing.subject {
            Subject::New => self.words.new.to_owned(),
            Subject::Row(_) => format!("Edit the {}", self.words.one),
        };
        let ends = editing.ends.as_ref().map(|[start, end]| {
            let input = |id: &'static str, label: &'static str, state: &Entity<InputState>| {
                input_field(label, Input::new(state).id(id).small())
            };
            v_flex()
                .flex_none()
                .gap_2()
                .px_4()
                .pb_3()
                .child(
                    form()
                        .child(input("start-node", "From", start))
                        .child(input("end-node", "To", end)),
                )
                .children(
                    editing
                        .problem
                        .clone()
                        .map(|problem| problem_line(problem, cx)),
                )
        });
        v_flex()
            .size_full()
            .child(h_flex().flex_none().h_9().px_4().child(panel_title(name)))
            .children(ends)
            .when(self.is_graph(), |this| {
                this.child(
                    caption("The text contains the properties.", cx)
                        .px_4()
                        .pb_1(),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(editing.editor.clone()),
            )
            .into_any_element()
    }
}

fn panel_title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(BODY)
        .font_semibold()
        .child(text.into())
}

/// Shows why the user cannot change the document.
fn refusal_line(reason: SharedString, cx: &App) -> impl IntoElement {
    h_flex()
        .id("document-refusal")
        .role(Role::Status)
        .aria_label(reason.clone())
        .test_support()
        .flex_none()
        .items_start()
        .gap_1p5()
        .px_4()
        .pb_2()
        .text_size(CAPTION)
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(IconName::Lock).xsmall().flex_none().mt_0p5())
        .child(div().min_w_0().child(reason))
}

/// Shows why the place does not accept a new relationship.
fn problem_line(problem: SharedString, cx: &App) -> impl IntoElement {
    let red = cx.theme().red;
    h_flex()
        .id("relationship-problem")
        .role(Role::Status)
        .aria_label(problem.clone())
        .test_support()
        .gap_1p5()
        .text_size(CAPTION)
        .text_color(red)
        .child(Icon::new(IconName::CircleAlert).xsmall().flex_none())
        .child(div().min_w_0().child(problem))
}
