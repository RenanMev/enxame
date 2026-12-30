mod commands;
mod conflict;
mod control;
mod delivery;
mod flow;
mod git;
mod harness;
mod issues;
mod kanban;
mod process;
mod queue;
mod store;
mod sys;
mod term;
mod text;
mod ui;
mod usage;
mod waiting;

use std::borrow::Cow;

use gpui::{
    prelude::*, px, size, AssetSource, Bounds, SharedString, WindowBounds, WindowDecorations,
    WindowOptions,
};
use gpui_component::{Root, TitleBar};
use gpui_kit_assets::{icon_assets, Assets};
use ui::{
    prefs::Prefs,
    workspace::{Paths, Workspace},
};

icon_assets!(
    ExtraIcons,
    [
        GitBranch,
        GitCompare,
        GitMerge,
        FolderPlus,
        SquareTerminal,
        Workflow,
        Flag,
        UserCheck,
        Undo2,
        Redo2,
        Copy,
        Maximize,
        Bot,
        Plus,
        ArrowRight,
        Pencil,
        FolderOpen,
        PanelLeft,
        X,
        Trash,
        UserX,
        LogOut,
        ArrowDown,
        MessageSquare,
        MessageSquarePlus,
        SquarePen,
        GitCommitHorizontal,
        Columns3,
        CircleDot,
        Bookmark,
        Archive,
        ArchiveRestore,
        Files,
        Play,
        TriangleAlert,
        Columns2,
        Rows2,
        Search,
        ListOrdered,
        SendHorizontal,
    ]
);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path == "marca.svg" {
            return Ok(Some(Cow::Borrowed(ui::widgets::LOGO)));
        }
        let logo = path.strip_prefix("agentes/").and_then(|p| p.strip_suffix(".svg"));
        if let Some(id) = logo {
            let found = ui::widgets::AGENT_ICONS.iter().find(|(name, _)| *name == id);
            return Ok(found.map(|(_, svg)| Cow::Borrowed(*svg)));
        }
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
    sys::prepare_environment();
    // Só na frente: o texto de um pedido também pode ter "-V".
    if std::env::args().nth(1).is_some_and(|a| a == "--version" || a == "-V") {
        println!("enxame {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Chamado pelos agentes de um fluxo para avisar que a etapa terminou.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == flow::notice::SUBCOMMAND) {
        match flow::notice::run(&args[1..]) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("{e:#}");
                std::process::exit(2);
            }
        }
        return;
    }
    // Chamado pelos hooks de um agente que o Enxame abriu.
    if let Some(code) = control::observe::run(&args) {
        std::process::exit(code);
    }
    if let Some(code) = control::cli::run(&args) {
        std::process::exit(code);
    }
    // Um comando errado não pode abrir outra janela.
    if let Some(unknown) = args.first() {
        eprintln!("Não conheço “{unknown}”. Veja: enxame ajuda");
        std::process::exit(2);
    }
    gpui_platform::application().with_assets(AppAssets).run(|cx| {
        gpui_component::init(cx);
        ui::theme::init(cx);
        cx.set_reduce_motion(ui::motion::system_reduces_motion());
        ui::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let prefs = Paths::discover().map(|p| Prefs::load(&p.data)).unwrap_or_default();
        let bounds = Bounds::centered(None, size(px(prefs.width), px(prefs.height)), cx);
        let options = WindowOptions {
            window_bounds: Some(if prefs.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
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
