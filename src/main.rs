mod git;
mod harness;
mod store;
mod term;
mod ui;

use std::borrow::Cow;

use gpui::{prelude::*, px, size, AssetSource, Bounds, SharedString, WindowBounds, WindowDecorations, WindowOptions};
use gpui_component::{Root, TitleBar};
use gpui_kit_assets::{icon_assets, Assets};
use ui::workspace::{Paths, Workspace};

icon_assets!(ExtraIcons, [GitBranch, GitCompare, FolderPlus]);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(data) => Ok(Some(data)),
            None => Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Assets.list(path)
    }
}

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("enxame {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    gpui_platform::application().with_assets(AppAssets).run(|cx| {
        gpui_component::init(cx);
        ui::theme::init(cx);
        term::bind_keys(cx);
        ui::workspace::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1320.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(720.), px(460.))),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("enxame".into()),
            ..TitleBar::window_options()
        };
        cx.spawn(async move |cx| {
            let opened = cx
                .open_window(options, |window, cx| {
                    let view = cx.new(|cx| {
                        Paths::discover()
                            .and_then(|paths| Workspace::new(paths, window, cx))
                            .unwrap_or_else(|e| {
                                eprintln!("enxame: não consegui abrir os dados: {e:#}");
                                std::process::exit(1);
                            })
                    });
                    cx.new(|cx| Root::new(view, window, cx))
                })
                .await;
            if let Err(e) = opened {
                eprintln!("enxame: não consegui abrir a janela: {e:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
}
