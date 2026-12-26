mod git;
mod harness;
mod store;
mod term;

use gpui::{prelude::*, *};

/// Etapa 1: uma janela, um terminal.
struct Shell(Entity<term::TerminalView>);
impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let program = args.next().unwrap_or_else(harness::shell);
    let launch = term::Launch {
        program,
        args: args.collect(),
        cwd: std::env::current_dir().unwrap(),
        path_env: Some(harness::login_path().into()),
        unset_env: harness::builtin()[0].unset_env(),
    };
    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        term::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1000.), px(680.)), cx);
        let options =
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        cx.open_window(options, move |window, cx| {
            let term = cx.new(|cx| term::TerminalView::new(&launch, cx).unwrap());
            window.focus(&term.focus_handle(cx), cx);
            let shell = cx.new(|_| Shell(term));
            cx.new(|cx| gpui_component::Root::new(shell, window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
