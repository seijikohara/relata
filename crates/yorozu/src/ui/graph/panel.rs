//! The values of the selected part, and the command that adds its neighbors.

use gpui_kit::{
    AnyElement, Context, IntoElement as _, ParentElement as _, Styled as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, button::Button,
        h_flex, spinner::Spinner, v_flex,
    },
    div,
};

use super::{GraphView, Selection};
use crate::{
    assets::IconName,
    theme::{BODY, CAPTION},
    ui::{
        data_tree::preview::labels,
        elements::{caption, icon_button, readable},
    },
};

impl GraphView {
    /// Shows the values of the selected part, and the command that adds its neighbors.
    pub(super) fn render_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tree = self.tree.clone()?;
        let (title, detail) = match self.selection? {
            Selection::Node(index) => {
                let node = self.graph.nodes().get(index)?;
                (node.caption(), labels(&node.node.labels))
            }
            Selection::Link(index) => {
                let link = self.graph.links().get(index)?;
                let nodes = self.graph.nodes();
                let (start, end) = (&nodes[link.start], &nodes[link.end]);
                let ends = format!("From {} to {}", start.caption(), end.caption());
                (link.relationship.kind.clone(), ends)
            }
        };
        let expand = (self.source.is_some() && self.selected_node().is_some())
            .then(|| self.render_expand(cx));
        let theme = cx.theme();
        let outcome = self.outcome.clone().map(|outcome| {
            let (icon, color) = match outcome.is_problem {
                true => (IconName::CircleAlert, theme.red),
                false => (IconName::CircleCheck, theme.muted_foreground),
            };
            h_flex()
                .items_start()
                .gap_2()
                .text_size(CAPTION)
                .text_color(color)
                .child(Icon::new(icon).xsmall().text_color(color))
                .child(div().flex_1().min_w_0().child(readable(outcome.text)))
        });
        let panel = v_flex()
            .size_full()
            .border_l_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .flex_none()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(BODY)
                                            .font_semibold()
                                            .child(readable(title)),
                                    )
                                    .child(caption(detail, cx)),
                            )
                            .child(
                                icon_button("close-values", IconName::X, "Close the values")
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
                            ),
                    )
                    .children(expand)
                    .children(outcome),
            )
            .child(div().flex_1().min_h_0().child(tree));
        Some(panel.into_any_element())
    }

    fn render_expand(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.expansion.is_some() {
            return h_flex()
                .gap_2()
                .child(Spinner::new().small())
                .child(caption("Reading the relationships…", cx).flex_1())
                .child(
                    Button::new("stop-expand")
                        .outline()
                        .small()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, _| this.stop())),
                )
                .into_any_element();
        }
        h_flex()
            .child(
                Button::new("expand")
                    .outline()
                    .small()
                    .icon(IconName::ChartNetwork)
                    .label("Expand")
                    .disabled(!self.can_expand())
                    .tooltip("Add up to 50 relationships of the node")
                    .on_click(cx.listener(|this, _, _, cx| this.expand(cx))),
            )
            .into_any_element()
    }
}
