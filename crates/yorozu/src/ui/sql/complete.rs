//! Suggests names and keywords in the SQL editor.

use gpui_kit::{
    App, Result, Task, WeakEntity, Window,
    component::input::{CompletionProvider, Rope, RopeExt as _},
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Range, TextEdit,
};
use yorozu_core::{Candidate, CandidateKind};

use super::SqlTab;

/// The characters after which the editor shows suggestions, together with
/// letters and digits.
const TRIGGERS: [&str; 5] = [".", "_", "\"", "`", "["];

/// Suggests the names of the connection.
pub(super) struct Names {
    pub tab: WeakEntity<SqlTab>,
}

impl CompletionProvider for Names {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let script = text.to_string();
        let suggestions = self.tab.read_with(cx, |tab, cx| {
            let connections = tab.connections.read(cx);
            let open = connections.open(tab.id.as_deref()?)?;
            Some(open.catalog.suggest(&script, offset))
        });
        let items = match suggestions {
            Ok(Some(suggestions)) => {
                let range = Range {
                    start: text.offset_to_position(suggestions.range.start),
                    end: text.offset_to_position(suggestions.range.end),
                };
                let typed = &script[suggestions.range.start..offset.max(suggestions.range.start)];
                suggestions
                    .candidates
                    .into_iter()
                    .filter(|candidate| candidate.insert != typed)
                    .map(|candidate| item(candidate, range))
                    .collect()
            }
            _ => Vec::new(),
        };
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        let mut characters = new_text.chars();
        let is_letter = characters.next().is_some_and(char::is_alphanumeric)
            // A longer text comes from the clipboard.
            && characters.next().is_none();
        is_letter || TRIGGERS.contains(&new_text)
    }
}

fn item(candidate: Candidate, range: Range) -> CompletionItem {
    let kind = match candidate.kind {
        CandidateKind::Column => CompletionItemKind::FIELD,
        CandidateKind::Function => CompletionItemKind::FUNCTION,
        CandidateKind::Keyword => CompletionItemKind::KEYWORD,
        CandidateKind::Schema => CompletionItemKind::MODULE,
        _ => CompletionItemKind::CLASS,
    };
    CompletionItem {
        label: candidate.label,
        kind: Some(kind),
        detail: (!candidate.detail.is_empty()).then_some(candidate.detail),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range,
            new_text: candidate.insert,
        })),
        ..CompletionItem::default()
    }
}
