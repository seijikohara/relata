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

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use futures_channel::mpsc;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, Pixels, QuitMode, Result, Size,
    TaskExt as _, TitlebarOptions, Window, WindowBounds, WindowOptions, component::TitleBar, point,
    px, size,
};
use yorozu_macos::WindowFrame;

use crate::{
    assets::Assets, quit::QuitQuestion, secrets::Keychain, settings::Settings, store::Store,
    ui::Shell,
};

/// The folder in Application Support.
const FOLDER: &str = "Yorozu";
/// The name of the passwords in the Keychain.
const KEYCHAIN_SERVICE: &str = "io.github.seijikohara.yorozu";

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
    let question = QuitQuestion::default();
    question.install();
    // The Dock and the Finder send files, also at the start of the app.
    app.on_open_urls({
        let question = question.clone();
        move |urls| {
            for file in urls
                .iter()
                .filter_map(|url| yorozu_macos::file_from_url(url))
            {
                // The receiver exists until the window closes.
                let _ = sender.unbounded_send(file);
            }
            question.start_again();
        }
    });
    app.on_reopen({
        let question = question.clone();
        move |cx| {
            if cx.app_path().is_ok_and(|path| is_bundle(&path)) {
                question.start_again();
            }
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        Settings::load(cx);
        actions::init(cx);
        let store = Store::of_app(FOLDER);
        let secrets = Arc::new(Keychain {
            service: KEYCHAIN_SERVICE,
        });
        let window = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
            cx.new(|cx| Shell::new(store, secrets, window, cx))
        });
        cx.spawn(async move |cx| {
            let (window, shell) = window.await?;
            cx.update(|cx| question.follow(window, &shell, cx));
            show(window, &shell, cx)?;
            open_files(files, window, &shell, cx).await
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Returns whether the path of the app is a bundle. macOS returns the folder of an executable
/// outside a bundle, for example during the development.
fn is_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "app")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bundle_starts_again() {
        assert!(is_bundle(Path::new("/Applications/Yorozu.app")));
        assert!(!is_bundle(Path::new("/src/yorozu/target/debug")));
    }
}
