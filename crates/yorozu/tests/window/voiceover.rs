//! The texts that VoiceOver reads.

mod data;
mod shell;

use super::*;

impl Desk<'_> {
    /// Checks that VoiceOver reads each text as a name, as a value, or as a description.
    pub(super) fn expect_spoken(&mut self, texts: &[&str]) {
        let tree = self.accessibility_tree();
        let nodes = tree["nodes"].as_object().unwrap().values();
        let spoken: Vec<_> = nodes
            .flat_map(|node| ["label", "value", "description"].map(|name| &node["aria"][name]))
            .filter_map(serde_json::Value::as_str)
            .collect();
        for text in texts {
            assert!(
                spoken.contains(text),
                "VoiceOver does not read {text:?}: {spoken:#?}"
            );
        }
    }
}
