//! The layout of the dialog with the settings of a connection.

use gpui_kit::{
    Axis, Role, TestSupportExt as _,
    component::{Size, tooltip::Tooltip},
};

use super::{warning::READABLE_PASSWORD, *};
use crate::theme::CAPTION;

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_sql = matches!(self.kind, DatabaseKind::Sql(_));
        let protection = if has_sql {
            "Reject statements that change data"
        } else {
            "Reject commands that change data"
        };
        let url = Input::new(&self.url)
            .small()
            .aria_label("URL")
            .prefix(Icon::new(IconName::Link).small());
        let protected = Checkbox::new("protected")
            .label(protection)
            .text_size(BODY)
            .checked(self.is_protected)
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.is_protected = *checked;
                cx.notify();
            }));
        let startup = Textarea::new(&self.startup)
            .text_size(BODY)
            .aria_label("Startup SQL");
        let fields = form()
            .with_size(Size::Medium)
            .label_layout(Axis::Horizontal)
            .label_width(px(LABEL_WIDTH))
            .child(field("Paste a URL").child(url))
            .child(self.render_kinds(cx))
            .child(field("Name").child(self.render_name(cx)))
            .children(if self.is_file() {
                vec![self.render_file(cx)]
            } else {
                self.render_server(cx)
            })
            .child(field("Startup SQL").child(startup).visible(has_sql))
            .child(
                Field::new()
                    .label("Protection")
                    .items_start()
                    .child(protected)
                    .description("The title bar can allow changes for some minutes."),
            );
        v_flex().gap_2p5().child(fields).child(self.render_test(cx))
    }
}

impl Form {
    fn render_kinds(&self, cx: &mut Context<Self>) -> Field {
        let rows = KINDS.into_iter().enumerate().map(|(number, kinds)| {
            let selected = kinds.iter().position(|kind| *kind == self.kind);
            TabBar::new(("kinds", number))
                .segmented()
                .small()
                .when_some(selected, TabBar::selected_index)
                .on_click(cx.listener(move |this, index: &usize, window, cx| {
                    this.select_kind(kinds[*index], window, cx);
                    this.forget_results(cx);
                }))
                .children(kinds.iter().map(|kind| Tab::new().label(kind.name())))
        });
        let other_product = match self.kind {
            DatabaseKind::Store(StoreKind::Redis) => Some("The connection also works with Valkey."),
            DatabaseKind::Store(StoreKind::Search) => {
                Some("The connection also works with OpenSearch.")
            }
            _ => None,
        };
        field("Database")
            .child(v_flex().gap_1().children(rows))
            .when_some(other_product, |field, text| {
                field.description_fn(move |_, _| {
                    div()
                        .id("other-product")
                        .role(Role::Label)
                        .aria_label(text)
                        .test_support()
                        .child(text)
                })
            })
    }

    fn render_name(&self, cx: &mut Context<Self>) -> AnyElement {
        let ring = cx.theme().foreground;
        let colors = (0..CONNECTION_COLOR_COUNT as u8).map(|number| {
            let is_selected = self.color == number;
            let name = CONNECTION_COLOR_NAMES[usize::from(number)];
            Button::new(("color", usize::from(number)))
                .ghost()
                .xsmall()
                .accessibility_label(name)
                .tooltip(name)
                .child(
                    div()
                        .size_3p5()
                        .rounded_full()
                        .bg(connection_color(number, cx))
                        .when(is_selected, |this| this.border_2().border_color(ring)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = number;
                    cx.notify();
                }))
        });
        h_flex()
            .gap_2()
            .child(wide(&self.name, "Name"))
            .child(h_flex().flex_none().children(colors))
            .into_any_element()
    }

    fn render_file(&self, cx: &mut Context<Self>) -> Field {
        let select = Button::new("select-file")
            .outline()
            .small()
            .label("Select…")
            .on_click(cx.listener(|this, _, window, cx| {
                this.select_file(window, cx);
            }));
        field("File").child(
            h_flex()
                .gap_2()
                .child(wide(&self.file, "File"))
                .child(select),
        )
    }

    fn render_server(&self, cx: &mut Context<Self>) -> Vec<Field> {
        let port = match self.default_port() {
            Some(port) => format!("Port, {port} if empty"),
            None => "Port".to_owned(),
        };
        let is_cluster = self.kind == DatabaseKind::Store(StoreKind::MongoDb);
        // The DNS contains the ports of the servers.
        let has_port = !is_cluster || !self.is_seed_list;
        let is_search = self.kind == DatabaseKind::Store(StoreKind::Search);
        let (user, password) = if is_search {
            ("User name", "Password or API key")
        } else {
            ("User", "Password")
        };
        let database = match self.kind {
            _ if is_search => None,
            DatabaseKind::Store(StoreKind::Redis) => Some("Database number"),
            _ => Some("Database name"),
        };
        let port = has_port.then(|| {
            div()
                .id("port")
                .flex_none()
                .w(px(96.))
                .tooltip(move |window, cx| Tooltip::new(port.clone()).build(window, cx))
                .child(Input::new(&self.port).small().aria_label("Port"))
        });
        let seed_list = is_cluster.then(|| {
            Checkbox::new("seed-list")
                .label("Read the servers of the cluster from the DNS")
                .text_size(BODY)
                .checked(self.is_seed_list)
                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                    this.is_seed_list = *checked;
                    this.forget_results(cx);
                }))
        });
        let host = h_flex()
            .gap_2()
            .child(wide(&self.host, "Host"))
            .children(port);
        let tunnel = h_flex()
            .gap_2()
            .child(wide(&self.tunnel, "SSH tunnel"))
            .child(
                div().flex_none().w(px(120.)).child(
                    Input::new(&self.tunnel_arguments)
                        .small()
                        .aria_label("Arguments of ssh"),
                ),
            );
        let mut fields = vec![
            field("Host").child(v_flex().gap_1p5().child(host).children(seed_list)),
            field(user).child(wide(&self.user, user)),
        ];
        fields.extend(database.map(|name| field(name).child(wide(&self.database, name))));
        if is_cluster {
            fields.push(field("Options").child(wide(&self.options, "Options")));
        }
        fields.extend([
            self.render_password(password, cx),
            self.render_encryption(cx),
            field("SSH tunnel").child(tunnel),
        ]);
        fields
    }

    fn render_password(&self, name: &'static str, cx: &mut Context<Self>) -> Field {
        let selected = SOURCES
            .iter()
            .position(|(source, _)| *source == self.source);
        let sources = TabBar::new("source")
            .segmented()
            .small()
            .selected_index(selected.unwrap_or_default())
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.source = SOURCES[*index].0;
                this.has_automatic_source = false;
                this.forget_results(cx);
            }))
            .children(SOURCES.map(|(_, label)| Tab::new().label(label)));
        let detail = match self.source {
            Source::Keychain => Some(
                Input::new(&self.password)
                    .aria_label(name)
                    .content_type(InputContentType::Password)
                    .mask_toggle(),
            ),
            Source::Command => Some(Input::new(&self.command).aria_label("Command")),
            Source::Ask | Source::None => None,
        };
        field(name)
            .child(
                v_flex()
                    .gap_1p5()
                    .child(sources)
                    .children(detail.map(|input| input.small())),
            )
            .when(self.source == Source::Command, |field| {
                field.description(
                    "The complete output of the command is the password. Yorozu runs the command \
                     again only after the server rejects the password.",
                )
            })
    }

    fn render_encryption(&self, cx: &mut Context<Self>) -> Field {
        let selected = ENCRYPTIONS
            .iter()
            .position(|(encryption, _)| *encryption == self.encryption);
        let choices = TabBar::new("encryption")
            .segmented()
            .small()
            .selected_index(selected.unwrap_or_default())
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.encryption = ENCRYPTIONS[*index].0;
                this.forget_results(cx);
            }))
            .children(ENCRYPTIONS.map(|(_, label)| Tab::new().label(label)));
        let is_readable = self.sends_readable_password(cx);
        let (detail, explanation) = match self.encryption {
            Encryption::Verified => {
                let file = Input::new(&self.ca_file).small();
                let file = file.aria_label("File with the certificates");
                (Some(file.into_any_element()), None)
            }
            Encryption::Unverified => (
                None,
                Some(
                    "Another computer can pretend to be the server, because Yorozu does not \
                     check the certificate.",
                ),
            ),
            Encryption::Off if is_readable => (Some(password_warning(cx)), None),
            Encryption::Off => (
                None,
                Some("The network can read the password and the data."),
            ),
        };
        field("Encryption")
            .child(v_flex().gap_1p5().child(choices).children(detail))
            .when_some(explanation, Field::description)
    }

    /// Shows the test of the settings, and the problem that prevents a change.
    fn render_test(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let missing = self.read(cx).err().filter(|problem| !problem.is_empty());
        let result = match (&self.test, self.problem.as_ref().or(missing.as_ref())) {
            (_, Some(problem)) | (Test::Failed(problem), None) => {
                Some((IconName::CircleAlert, theme.red, problem.clone()))
            }
            (Test::Passed(text), None) => Some((IconName::CircleCheck, theme.green, text.clone())),
            (Test::None | Test::Running(_), None) => None,
        };
        let is_running = matches!(self.test, Test::Running(_));
        h_flex()
            .pt_1()
            .gap_3()
            .items_start()
            .child(
                Button::new("test")
                    .outline()
                    .small()
                    .flex_none()
                    .label("Test the connection")
                    .loading(is_running)
                    .disabled(self.read(cx).is_err())
                    .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
            )
            .children(result.map(|(icon, color, text)| {
                h_flex()
                    .id("test-result")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .min_h_6()
                    .gap_1p5()
                    .items_start()
                    .text_size(BODY)
                    .child(
                        Icon::new(icon)
                            .small()
                            .flex_none()
                            .mt_0p5()
                            .text_color(color),
                    )
                    .child(div().flex_1().min_w_0().child(text))
            }))
            .into_any_element()
    }
}

/// Returns a setting with its name on the left side.
fn field(name: &'static str) -> Field {
    Field::new()
        .items_start()
        // The name is in the middle of the first line of the content.
        .label_fn(move |_, _| div().pt_1().child(name))
}

/// Shows a field that fills the line.
fn wide(input: &Entity<InputState>, name: &'static str) -> Div {
    div()
        .flex_1()
        .child(Input::new(input).small().aria_label(name))
}

fn password_warning(cx: &App) -> AnyElement {
    h_flex()
        .id("password-warning")
        .role(Role::Alert)
        .aria_label(READABLE_PASSWORD)
        .test_support()
        .gap_1p5()
        .items_start()
        .text_size(CAPTION)
        .child(
            Icon::new(IconName::TriangleAlert)
                .xsmall()
                .flex_none()
                .mt_0p5()
                .text_color(cx.theme().yellow),
        )
        .child(div().flex_1().min_w_0().child(READABLE_PASSWORD))
        .into_any_element()
}
