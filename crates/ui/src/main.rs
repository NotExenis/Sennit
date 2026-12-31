#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]
mod account_colors;
mod agent_view;
mod apply_code;
mod attempts;
mod bars;
mod basics;
mod brand;
mod bridge;
mod chat_times;
mod colors;
mod composer;
mod disk_changes;
mod edit_preview;
mod encoding;
mod export;
mod ext_completions;
mod ext_info;
mod file_versions;
mod format;
mod git;
mod grammars;
mod indent;
mod keymap;
mod launch;
mod layout;
mod login_path;
mod looks;
mod lsp_providers;
mod matcher;
mod moving_picture;
mod perf;
mod picture_colors;
mod proof;
mod provider;
mod recent;
mod recovery;
mod reorder;
mod reply_links;
mod reply_parts;
mod server_host;
mod session;
mod settings;
mod shape;
mod term_split;
mod terminal_command;
mod terminal_keys;
mod theme;
mod themes;
mod tool_calls;
mod untitled;
mod update;
mod usage;
mod whats_new;
mod widgets;
mod workbench;
mod workspace;

use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use workbench::Workbench;

fn main() {
    // Started by the Claude CLI to use the screen, mouse and keyboard, not as the editor.
    let mut own = std::env::args_os().skip(1);
    if own
        .next()
        .is_some_and(|a| a == workbench::computer::SERVER_ARG)
    {
        let dir = own.next().map(std::path::PathBuf::from);
        desktop::run_server(&dir.unwrap_or_else(|| workbench::data_root().join("computer")));
        return;
    }
    // Started by the app itself to look after a pane program.
    let mut own = std::env::args_os().skip(1);
    if own.next().is_some_and(|a| a == panes::guard::GUARD_ARG) {
        std::process::exit(panes::guard::run(own));
    }
    // These change the environment, so they come before anything that starts a thread.
    let terminal = terminal_command::started_in_terminal();
    let empty = terminal_command::started_empty();
    let cwd = std::env::current_dir().unwrap_or_default();
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let start = match launch::parse_command_line(args, &cwd) {
        Ok(launch::Command::Open(l)) => *l,
        Ok(launch::Command::Help) => {
            print!("{}", launch::HELP);
            return;
        }
        Ok(launch::Command::Version) => {
            println!("{} {}", brand::APP_NAME, update::CURRENT);
            return;
        }
        Err(e) => {
            eprintln!("sennit: {e}");
            std::process::exit(2);
        }
    };
    if terminal_command::detach() {
        return;
    }
    login_path::adopt_login_shell_path();
    let mut start = start.in_folder(&cwd, terminal, std::env::home_dir().as_deref());
    let instance = launch::Instance::join(&workbench::data_root());
    if instance.hand_over(&start) {
        return;
    }
    instance.answer();
    // The folder is needed before the window exists; files are opened once it is up.
    let folder = start.folder.take();
    let started_with_files = !start.files.is_empty();
    launch::send(start);
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    // macOS sends files here instead of as arguments, also while the app runs.
    app.on_open_urls(|urls| {
        launch::send(launch::Launch::from_paths(urls, std::path::Path::new("/")))
    });
    app.run(move |cx| {
        cx.set_app_identity(brand::WINDOWS_ID, brand::APP_NAME);
        gpui_kit::init(cx);
        grammars::register();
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
        let main_window = Rc::new(Cell::new(None));
        let closing = main_window.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            main_window.set(Some(window.window_handle().window_id()));
            cx.new(|cx| Workbench::new(folder, started_with_files, empty, window, cx))
        })
        .detach_and_log_err(cx);
        cx.on_window_closed(move |cx, id| {
            // The assistant's own window does not keep the app going.
            if closing.get() == Some(id) || cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.on_app_quit(|_| {
            agents::end_all();
            panes::end_all();
            async {}
        })
        .detach();
        cx.activate(true);
    });
}
