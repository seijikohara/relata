//! The layout of the dialog with the settings of a connection.

use super::*;

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_file = self.engine == Engine::Sqlite;
        v_flex()
            .gap_2p5()
            .child(row(
                "Paste a URL",
                Input::new(&self.url)
                    .small()
                    .prefix(Icon::new(IconName::Link).small()),
            ))
            .child(row("Database", self.render_engines(cx)))
            .child(row("Name", self.render_name(cx)))
            .child(if is_file {
                self.render_file(cx)
            } else {
                self.render_server(cx)
            })
            .child(row(
                "Startup SQL",
                Textarea::new(&self.startup).text_size(BODY),
            ))
            .child(row(
                "Protection",
                v_flex()
                    .gap_0p5()
                    .child(
                        Checkbox::new("protected")
                            .label("Reject statements that change data")
                            .text_size(BODY)
                            .checked(self.is_protected)
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.is_protected = *checked;
                                cx.notify();
                            })),
                    )
                    .child(hint("The title bar can allow changes for some minutes.", cx).pl_6()),
            ))
            .child(self.render_test(cx))
    }
}

impl Form {
    fn render_engines(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = ENGINES.iter().position(|engine| *engine == self.engine);
        TabBar::new("engine")
            .segmented()
            .small()
            .selected_index(selected.unwrap_or_default())
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.engine = ENGINES[*index];
                this.forget_results(cx);
            }))
            .children(ENGINES.map(|engine| Tab::new().label(engine.name())))
            .into_any_element()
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
            .child(div().flex_1().child(Input::new(&self.name).small()))
            .child(h_flex().flex_none().children(colors))
            .into_any_element()
    }

    fn render_file(&self, cx: &mut Context<Self>) -> Div {
        v_flex().child(row(
            "File",
            h_flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(&self.file).small()))
                .child(
                    Button::new("select-file")
                        .outline()
                        .small()
                        .label("Select…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.select_file(window, cx);
                        })),
                ),
        ))
    }

    fn render_server(&self, cx: &mut Context<Self>) -> Div {
        let wide = |input: &Entity<InputState>| div().flex_1().child(Input::new(input).small());
        let port = match self.engine.default_port() {
            Some(port) => format!("Port, {port} if empty"),
            None => "Port".to_owned(),
        };
        v_flex()
            .gap_2p5()
            .child(row(
                "Host",
                h_flex().gap_2().child(wide(&self.host)).child(
                    div()
                        .id("port")
                        .flex_none()
                        .w(px(96.))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(port.clone())
                                .build(window, cx)
                        })
                        .child(Input::new(&self.port).small()),
                ),
            ))
            .child(row("User", wide(&self.user)))
            .child(row("Database name", wide(&self.database)))
            .child(row("Password", self.render_password(cx)))
            .child(row("Encryption", self.render_encryption(cx)))
            .child(row(
                "SSH tunnel",
                h_flex().gap_2().child(wide(&self.tunnel)).child(
                    div()
                        .flex_none()
                        .w(px(120.))
                        .child(Input::new(&self.tunnel_arguments).small()),
                ),
            ))
    }

    fn render_password(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = SOURCES
            .iter()
            .position(|(source, _)| *source == self.source);
        let secret = || {
            Input::new(&self.password)
                .small()
                .content_type(InputContentType::Password)
                .mask_toggle()
                .into_any_element()
        };
        let detail = match self.source {
            Source::Keychain => Some(secret()),
            Source::Command => Some(
                v_flex()
                    .gap_1()
                    .child(Input::new(&self.command).small())
                    .child(hint(
                        "The complete output of the command is the password. Yorozu runs the \
                         command again only after the server rejects the password.",
                        cx,
                    ))
                    .into_any_element(),
            ),
            Source::Ask | Source::None => None,
        };
        v_flex()
            .gap_1p5()
            .child(
                TabBar::new("source")
                    .segmented()
                    .small()
                    .selected_index(selected.unwrap_or_default())
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.source = SOURCES[*index].0;
                        this.forget_results(cx);
                    }))
                    .children(SOURCES.map(|(_, label)| Tab::new().label(label))),
            )
            .children(detail)
            .into_any_element()
    }

    fn render_encryption(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = ENCRYPTIONS
            .iter()
            .position(|(encryption, _)| *encryption == self.encryption);
        let detail = match self.encryption {
            Encryption::Verified => Input::new(&self.ca_file).small().into_any_element(),
            Encryption::Unverified => hint(
                "Another computer can pretend to be the server, because Yorozu does not check \
                 the certificate.",
                cx,
            )
            .into_any_element(),
            Encryption::Off => {
                hint("The network can read the password and the data.", cx).into_any_element()
            }
        };
        v_flex()
            .gap_1p5()
            .child(
                TabBar::new("encryption")
                    .segmented()
                    .small()
                    .selected_index(selected.unwrap_or_default())
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.encryption = ENCRYPTIONS[*index].0;
                        this.forget_results(cx);
                    }))
                    .children(ENCRYPTIONS.map(|(_, label)| Tab::new().label(label))),
            )
            .child(detail)
            .into_any_element()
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

/// Shows a setting on the right of its name.
fn row(label: &'static str, content: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .items_start()
        .child(
            div()
                .flex_none()
                .w(px(LABEL_WIDTH))
                .pt_1()
                .text_size(BODY)
                .font_medium()
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(content))
}
