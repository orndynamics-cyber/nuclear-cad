//! The Help menu (the ? button on the application bar): Documentation (when the build names
//! Nuclear's documentation site, `NUCLEAR_DOCS_URL`), About
//! Nuclear (version, commit, build date, licences, attributions, fonts), the keyboard shortcuts
//! (read only), Messages (every status message of the run, #2763), Crash Reports (kept on this
//! computer) and Check for Updates. Nothing here sends a report anywhere.

use crate::SolveApp;
use crate::ui_kit;
use crate::ui_kit::{Container, Surface};

/// This build's version (the release's `SOLIDCRAFT_VERSION`, as `update::current_version`).
pub const VERSION: &str = match option_env!("SOLIDCRAFT_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};
pub const COMMIT: &str = env!("SOLIDCRAFT_COMMIT");
pub const BUILD_DATE: &str = env!("SOLIDCRAFT_BUILD_DATE");
/// Nuclear's documentation site, fixed when the release is built (`NUCLEAR_DOCS_URL`, HTTPS on a
/// Nuclear domain). Without it Help has no Documentation item: the app never sends users to the
/// upstream project's site or its source repository.
pub fn docs_url() -> Option<&'static str> {
    option_env!("NUCLEAR_DOCS_URL").filter(|u| u.starts_with("https://"))
}
const ATTRIBUTION: &str = include_str!("../../../ATTRIBUTION.md");
use solidcraft_engine::licences::{LICENSE_APACHE, LICENSE_MIT, NOTICE, THIRD_PARTY};

#[derive(Default)]
pub struct HelpState {
    pub menu: bool,
    pub about: bool,
    /// The result of Connect AI assistants, one line per client, while its window is open.
    pub connect: Option<Vec<String>>,
    /// The GPU the window renders with (set by the host).
    pub gpu: Option<String>,
}

/// One line per fact, for the About window's Copy diagnostic information (stays local).
pub fn diagnostics(app: &SolveApp) -> String {
    let renderer = if app.viewport.gpu.is_some() { "GPU" } else { "CPU" };
    format!(
        "Nuclear {VERSION} ({COMMIT}, built {BUILD_DATE})\nOS: {} {}\nRenderer: {renderer}{}\nWindow: {}\nDesign: {} ({} features, {} bodies)",
        std::env::consts::OS,
        std::env::consts::ARCH,
        app.help.gpu.as_ref().map(|g| format!(", {g}")).unwrap_or_default(),
        if app.custom_titlebar { "custom title bar" } else { "system title bar" },
        app.session.doc.name,
        app.session.doc.features.len(),
        app.session.world_state().bodies.len(),
    )
}

/// Whether a Help menu item can run now.
pub fn available(_app: &SolveApp, item: &str) -> bool {
    item != "docs" || docs_url().is_some()
}

/// Run a Help menu item: `docs`, `about`, `shortcuts`, `messages`, `crashes`, `updates`, `connect`, `install_cli` (macOS).
pub fn run(app: &mut SolveApp, ctx: &egui::Context, item: &str) {
    app.help.menu = false;
    if !available(app, item) {
        return;
    }
    match item {
        "docs" => {
            if let Some(url) = docs_url() {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        }
        "about" => app.help.about = true,
        "shortcuts" => {
            app.keymap.open = true;
            app.keymap.read_only = true;
        }
        "crashes" => crate::crash_ui::open(app),
        "connect" => app.help.connect = Some(connect_assistants()),
        "install_cli" => {
            let (msg, error) = crate::cli_link::install_from_menu();
            app.set_status(msg, error);
        }
        "messages" => app.messages.open = true,
        "updates" => crate::update::open_panel(app, ctx),
        _ => {}
    }
}

/// Add SolidCraft's MCP server to the AI assistants installed here (`solidcraft-cli mcp setup`),
/// with the `solidcraft-cli` beside this program. One line per client.
#[cfg(not(target_arch = "wasm32"))]
fn connect_assistants() -> Vec<String> {
    use solidcraft_engine::agent_setup as setup;
    let Some(cli) = crate::agent_chat::find_cli() else {
        return vec!["solidcraft-cli was not found next to Nuclear; run `solidcraft-cli mcp setup` from a terminal.".into()];
    };
    let cli = cli.canonicalize().unwrap_or(cli).to_string_lossy().trim_start_matches(r"\\?\").to_owned();
    match setup::setup(&[], &setup::Env::from_process(), &cli) {
        Ok((lines, _)) => lines,
        Err(e) => vec![e],
    }
}

#[cfg(target_arch = "wasm32")]
fn connect_assistants() -> Vec<String> {
    vec!["Connecting AI assistants needs the desktop app.".into()]
}

/// The Connect AI assistants result window.
fn connect(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(lines) = app.help.connect.clone() else {
        return;
    };
    let (closed, action) = ui_kit::Window::new(egui::Id::new("sc_connect_assistants"), "help", crate::i18n::tr_label("Connect AI assistants"))
        .cards(2.0)
        .actions("", "Close", None)
        .show(ctx, true, |ui| {
            ui_kit::text(
                ui,
                crate::i18n::tr_label("Restart each assistant to load the Nuclear server. Each file was backed up as .bak before it changed."),
                ui_kit::Text::Note("connect_note"),
            );
            ui_kit::text(ui, &lines.join("\n"), ui_kit::Text::Report("connect", false));
        });
    if closed || action == ui_kit::Action::Cancel {
        app.help.connect = None;
    }
}

/// The Help menu under the ? button, and the About window.
pub fn show(app: &mut SolveApp, ctx: &egui::Context, anchor: egui::Pos2) {
    if app.help.menu {
        let mut pick: Option<&str> = None;
        let resp = Container::new(ctx, Surface::Popup)
            .area(egui::Id::new("sc_help_menu"))
            .fixed_pos(anchor)
            .constrain(true)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                crate::context_menu::menu_frame(ui, |ui| {
                    for (id, label, icon) in [
                        ("docs", "Documentation", "library"),
                        ("about", "About Nuclear", "help"),
                        ("shortcuts", "Keyboard Shortcuts", "list"),
                        ("messages", "Messages…", "list"),
                        ("crashes", "Crash Reports…", "status_error"),
                        ("updates", "Check for Updates…", "update"),
                        ("connect", "Connect AI assistants…", "settings"),
                        ("install_cli", "Install solidcraft-cli command", "settings"),
                    ]
                    .into_iter()
                    .filter(|(id, ..)| (*id != "install_cli" || cfg!(target_os = "macos")) && available(app, id))
                    {
                        let item = crate::context_menu::Item::action(id, label, icon).on_if(available(app, id));
                        if crate::context_menu::list_row(ui, &item).is_some() {
                            pick = Some(id);
                        }
                    }
                })
            });
        if let Some(p) = pick {
            run(app, ctx, p);
        } else if ctx.input(|i| i.pointer.any_pressed() || i.key_pressed(egui::Key::Escape)) && !resp.response.contains_pointer() {
            // Pressed elsewhere (the ? button toggles it itself).
            if !ctx.data(|d| d.get_temp::<bool>(egui::Id::new("sc_help_opened")).unwrap_or(false)) {
                app.help.menu = false;
            }
        }
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("sc_help_opened"), false));
    }
    about(app, ctx);
    connect(app, ctx);
    crate::crash_ui::show(app, ctx);
    crate::problems_ui::show(app, ctx);
    crate::nuclear_tools::show(app, ctx);
    crate::storage_ui::show(app, ctx);
    crate::messages::show(app, ctx);
}

fn about(app: &mut SolveApp, ctx: &egui::Context) {
    if !app.help.about {
        return;
    }
    let (closed, action) = ui_kit::Window::new(egui::Id::new("sc_about"), "help", crate::i18n::tr_label("About Nuclear"))
        .cards(2.0)
        .actions("", "Close", None)
        .show(ctx, true, |ui| {
            ui_kit::text(
                ui,
                &crate::i18n::format("help.build", &[("version", VERSION), ("commit", COMMIT), ("date", BUILD_DATE)]),
                ui_kit::Text::Report("version", false),
            );
            ui_kit::text(
                ui,
                crate::i18n::tr_label("Open-source parametric 3D CAD in Rust. Licensed MIT OR Apache-2.0."),
                ui_kit::Text::Note("description"),
            );
            let copy = ui_kit::button(ui, crate::i18n::tr_label("Copy diagnostic information"), ui_kit::Button::Normal);
            crate::scenario::publish_target("about:copy_diagnostics", copy.rect);
            if copy.clicked() {
                ctx.copy_text(diagnostics(app));
            }
            egui::ScrollArea::vertical().max_height(crate::theme::Tokens::get().control_height * 15.0).show(ui, |ui| {
                ui_kit::section(ui, "attributions", crate::i18n::tr("help.attributions"), false, |ui| {
                    ui_kit::text(ui, ATTRIBUTION, ui_kit::Text::Report("attributions", false));
                });
                ui_kit::section(ui, "fonts", crate::i18n::tr("help.fonts"), false, |ui| {
                    ui_kit::text(ui, crate::i18n::tr("help.font_details"), ui_kit::Text::Report("fonts", false));
                });
                ui_kit::section(ui, "licences", crate::i18n::tr("help.licences"), false, |ui| {
                    for (id, title, text) in
                        [("notice", "help.notice", NOTICE), ("mit", "help.mit", LICENSE_MIT), ("apache", "help.apache", LICENSE_APACHE)]
                    {
                        ui_kit::section(ui, id, crate::i18n::tr(title), false, |ui| {
                            ui_kit::text(ui, text, ui_kit::Text::Report(id, false));
                        });
                    }
                    ui_kit::section(ui, "third_party", crate::i18n::tr("help.third_party"), false, |ui| {
                        if ui_kit::button(ui, crate::i18n::tr_label("Copy all licences"), ui_kit::Button::Normal).clicked() {
                            ctx.copy_text(solidcraft_engine::licences::all());
                        }
                        ui_kit::text_lines(ui, "sc_third_party", THIRD_PARTY);
                    });
                });
            });
        });
    if closed || action == ui_kit::Action::Cancel {
        app.help.about = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_knows_its_build_and_diagnostics_say_where_it_runs() {
        assert!(!COMMIT.is_empty() && BUILD_DATE.len() == 10, "{COMMIT} {BUILD_DATE}");
        assert!(ATTRIBUTION.contains("ATTRIBUTION") || ATTRIBUTION.contains("Attribution"));
        let app = SolveApp::new(solidcraft_engine::Session::default(), Default::default());
        let d = diagnostics(&app);
        assert!(d.contains(VERSION) && d.contains(std::env::consts::OS) && d.contains("Renderer: CPU"), "{d}");
    }
}
