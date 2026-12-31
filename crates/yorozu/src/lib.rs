//! The Yorozu user interface.
#![allow(
    missing_docs,
    missing_debug_implementations,
    reason = "the library exists only for the app and its tests"
)]

pub mod actions;
pub mod assets;
pub mod format;
pub mod model;
pub mod quit;
pub mod secrets;
pub mod settings;
pub mod store;
pub mod theme;
pub mod ui;

use std::{path::PathBuf, sync::Arc};

use futures_channel::mpsc;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, Pixels, QuitMode, Result, Size,
    TaskExt as _, TitlebarOptions, Window, WindowBounds, WindowOptions, component::TitleBar, point,
    px, size,
};
use yorozu_macos::WindowFrame;

use crate::{
    assets::Assets,
    quit::QuitQuestion,
    secrets::{Keychain, WithEarlier},
    settings::Settings,
    store::Store,
    ui::{Shell, notices},
};

/// The folder in Application Support.
const FOLDER: &str = "Yorozu";
/// The name of the passwords in the Keychain.
const KEYCHAIN_SERVICE: &str = "io.github.seijikohara.yorozu";
/// The name of the app in its first release. The app takes over the data of the
/// first release, and leaves the old copy unchanged.
const EARLIER_FOLDER: &str = "Relata";
/// The identifier of the first release, and the name of its passwords.
const EARLIER_IDENTIFIER: &str = "io.github.seijikohara.relata";

const WINDOW_SIZE: Size<Pixels> = size(px(1_280.), px(800.));
pub const MIN_WINDOW_SIZE: Size<Pixels> = size(px(960.), px(600.));
/// The distance of the window buttons from the corner. The buttons are in the
/// middle of the title bar.
const WINDOW_BUTTONS: (f32, f32) = (16., 17.);

/// Runs the app until the user closes its window.
///
/// A second start shows the window of the first one.
pub fn run() {
    if yorozu_macos::show_earlier_instance() {
        return;
    }
    let (sender, files) = mpsc::unbounded();
    let app = gpui_kit::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::Explicit);
    // The Dock and the Finder send files, also at the start of the app.
    app.on_open_urls(move |urls| {
        for file in urls
            .iter()
            .filter_map(|url| yorozu_macos::file_from_url(url))
        {
            // The receiver exists until the window closes.
            let _ = sender.unbounded_send(file);
        }
    });
    let question = QuitQuestion::default();
    question.install();
    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        yorozu_macos::copy_missing_texts(EARLIER_IDENTIFIER, &[settings::KEY, WindowFrame::KEY]);
        Settings::load(cx);
        actions::init(cx);
        let mut store = Store::of_app(FOLDER);
        let taking_over = store.take_over(&Store::of_app(EARLIER_FOLDER));
        let secrets = Arc::new(WithEarlier::new(
            Keychain {
                service: KEYCHAIN_SERVICE,
            },
            Keychain {
                service: EARLIER_IDENTIFIER,
            },
        ));
        let window = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
            cx.new(|cx| Shell::new(store, secrets, window, cx))
        });
        cx.spawn(async move |cx| {
            let (window, shell) = window.await?;
            cx.update(|cx| question.follow(window, &shell, cx));
            show(window, &shell, cx)?;
            if let Err(error) = taking_over {
                window.update(cx, |_, window, cx| {
                    let title = format!("Yorozu cannot copy the connections of {EARLIER_FOLDER}");
                    notices::show_error(title, explain_copy(&error), window, cx);
                })?;
            }
            open_files(files, window, &shell, cx).await
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Explains what the user can do if the app could not copy the earlier data.
fn explain_copy(error: &std::io::Error) -> String {
    format!(
        "{error}. Yorozu saves nothing until the copy succeeds. Solve the problem, and open \
         Yorozu again. To start without the earlier data, rename the folder {EARLIER_FOLDER} in \
         ~/Library/Application Support."
    )
}

/// Shows the window at its previous position, and saves all later positions.
fn show(window: AnyWindowHandle, shell: &Entity<Shell>, cx: &mut AsyncApp) -> Result<()> {
    let frame = window.update(cx, |_, window, _| WindowFrame::new(window))?;
    if let Some(frame) = frame {
        let minimum = (
            f64::from(MIN_WINDOW_SIZE.width),
            f64::from(MIN_WINDOW_SIZE.height),
        );
        frame.restore(minimum);
        frame.show();
    }
    window.update(cx, |_, window, cx| {
        shell.update(cx, |_, cx| {
            cx.observe_window_bounds(window, |_, window, _| save_frame(window))
                .detach();
        });
    })
}

/// A window in full-screen mode has no position, so the last frame stays saved.
fn save_frame(window: &Window) {
    if !window.is_fullscreen()
        && let Some(frame) = WindowFrame::new(window)
    {
        frame.save();
    }
}

/// Opens the files that the user drops on the icon in the Dock.
async fn open_files(
    mut files: mpsc::UnboundedReceiver<PathBuf>,
    window: AnyWindowHandle,
    shell: &Entity<Shell>,
    cx: &mut AsyncApp,
) -> Result<()> {
    while let Ok(file) = files.recv().await {
        window.update(cx, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.open_file(&file, window, cx));
            window.activate_window();
        })?;
    }
    Ok(())
}

fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, WINDOW_SIZE, cx)),
        // The window appears after it has the position of the previous start.
        show: false,
        window_min_size: Some(MIN_WINDOW_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Yorozu".into()),
            traffic_light_position: Some(point(px(WINDOW_BUTTONS.0), px(WINDOW_BUTTONS.1))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    }
}
