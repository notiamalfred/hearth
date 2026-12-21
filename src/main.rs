use anyhow::Context as _;
use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "hearth",
    version,
    about = "A Rust-only native desktop AI chat client"
)]
struct Args {
    /// Override the Hearth data directory (defaults to $HEARTH_DATA_DIR or the XDG data dir)
    #[arg(long, value_name = "DIR")]
    data_dir: Option<std::path::PathBuf>,

    /// Capture a PPM screenshot after the first frames render
    #[arg(long, value_name = "FILE")]
    screenshot: Option<std::path::PathBuf>,

    /// Exit once the screenshot has been written
    #[arg(long)]
    exit_after_screenshot: bool,

    /// Seed original sample conversations when the data directory is empty
    #[arg(long)]
    demo: bool,

    /// Use the dark theme
    #[arg(long)]
    dark: bool,

    /// Open the settings dialog on launch
    #[arg(long)]
    open_settings: bool,

    /// Open the settings dialog directly on the Voice & audio tab
    #[arg(long)]
    settings_voice: bool,

    /// Open the Realtime voice mode dialog on launch
    #[arg(long)]
    open_voice: bool,

    /// Open the files & vector stores dialog on launch
    #[arg(long)]
    open_library: bool,

    /// Open the background jobs dialog on launch
    #[arg(long)]
    open_jobs: bool,

    /// Open the MCP connectors dialog on launch
    #[arg(long)]
    open_mcp: bool,

    /// Open the hosted code tool confirmation dialog on launch
    #[arg(long)]
    confirm_hosted_code: bool,

    /// Open a stored conversation by id on launch
    #[arg(long, value_name = "ID")]
    open_conversation: Option<String>,

    /// Open the memory dialog on launch
    #[arg(long)]
    open_memory: bool,

    /// Open the assistants dialog on launch
    #[arg(long)]
    open_assistants: bool,

    /// Open the canvas side panel on launch
    #[arg(long)]
    open_canvas: bool,

    /// Open the automations dialog on launch
    #[arg(long)]
    open_automations: bool,

    /// Start a new temporary chat on launch
    #[arg(long)]
    temporary_chat: bool,

    /// Open the per-chat instructions dialog on launch
    #[arg(long)]
    open_instructions: bool,

    /// Open the command palette on launch
    #[arg(long)]
    open_palette: bool,

    /// Optional hearth:// deep link (or forwarded to a running instance)
    #[arg(value_name = "HEARTH_URI")]
    deep_link: Option<String>,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let data_dir = hearth::resolve_data_dir(args.data_dir);
    let screenshot = args.screenshot;
    let exit_after_screenshot = args.exit_after_screenshot;
    let demo = args.demo;
    let dark = args.dark;
    let open_settings = args.open_settings;
    let settings_voice = args.settings_voice;
    let open_voice = args.open_voice;
    let open_library = args.open_library;
    let open_jobs = args.open_jobs;
    let open_mcp = args.open_mcp;
    let confirm_hosted_code = args.confirm_hosted_code;
    let open_conversation = args.open_conversation;
    let open_memory = args.open_memory;
    let open_assistants = args.open_assistants;
    let open_canvas = args.open_canvas;
    let open_automations = args.open_automations;
    let temporary_chat = args.temporary_chat;
    let open_instructions = args.open_instructions;
    let open_palette = args.open_palette;
    let deep_link = args.deep_link;

    if hearth::desktop::forward_to_running(&data_dir, deep_link.as_deref()) {
        return Ok(());
    }

    let window_state = hearth::desktop::load_window_state(&data_dir);
    let initial_size = window_state
        .map(|state| [state.width as f32, state.height as f32])
        .unwrap_or([1240.0, 800.0]);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(initial_size)
        .with_min_inner_size([900.0, 600.0])
        .with_title("Hearth");
    if let Some(state) = window_state
        && let (Some(x), Some(y)) = (state.x, state.y)
    {
        viewport = viewport.with_position([x as f32, y as f32]);
    }
    if let Some(icon) = hearth::load_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Hearth",
        options,
        Box::new(move |cc| {
            let mut app = hearth::app::HearthApp::new(cc, data_dir)?;
            if demo {
                app.load_demo()?;
            }
            if dark {
                app.set_theme_mode(hearth::models::ThemeMode::Dark);
            }
            if open_settings {
                app.open_settings_modal();
            }
            if settings_voice {
                app.open_settings_voice_tab();
            }
            if open_voice {
                app.open_voice_modal();
            }
            if open_library {
                app.open_library();
            }
            if open_jobs {
                app.open_jobs();
            }
            if open_mcp {
                app.open_mcp_modal();
            }
            if confirm_hosted_code {
                app.open_code_confirm_modal();
            }
            if let Some(id) = open_conversation {
                app.open_conversation(&id);
            }
            if open_memory {
                app.open_memory_modal();
            }
            if open_assistants {
                app.open_assistants_modal();
            }
            if open_canvas {
                app.open_canvas();
            }
            if open_automations {
                app.open_automations();
            }
            if temporary_chat {
                app.new_temporary_chat();
            }
            if open_instructions {
                app.open_chat_instructions_modal();
            }
            if open_palette {
                app.open_command_palette();
            }
            if let Some(link) = deep_link {
                app.handle_desktop_link_str(&link);
            }
            if let Some(path) = screenshot {
                app = app.with_screenshot(path, exit_after_screenshot);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|err| anyhow::anyhow!("failed to launch Hearth: {err}"))
    .context("eframe launch failed")
}
