#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]
mod brand;
mod bridge;
mod encoding;
mod export;
mod ext_completions;
mod format;
mod git;
mod keymap;
mod layout;
mod login_path;
mod lsp_providers;
mod perf;
mod provider;
mod recent;
mod reorder;
mod session;
mod settings;
mod terminal_keys;
mod theme;
mod update;
mod usage;
mod widgets;
mod workbench;
mod workspace;

use gpui_kit::*;
use workbench::Workbench;

fn main() {
    // Before anything else starts a thread (it changes the environment).
    login_path::adopt_login_shell_path();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            theme::install(cx);
            // Shortcuts are installed by the workbench once it has read the user's changes.
            // The size (and maximized state) the app was closed with, else a default.
            let bounds = workbench::saved_window_bounds(cx).unwrap_or_else(|| {
                WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx))
            });
            let options = WindowOptions {
                window_bounds: Some(bounds),
                // Our own title bar: no system decorations (client-side), drawn by
                // `Workbench::view_titlebar`.
                titlebar: Some(TitlebarOptions {
                    title: Some(brand::APP_NAME.into()),
                    ..gpui_kit::component::TitleBar::title_bar_options()
                }),
                window_min_size: Some(size(px(900.), px(560.))),
                app_id: Some(brand::APP_ID.into()),
                window_decorations: Some(WindowDecorations::Client),
                ..gpui_kit::component::TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Workbench::new(window, cx))
            })
            .detach_and_log_err(cx);
            cx.on_window_closed(|cx, _id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
