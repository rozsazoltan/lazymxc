mod app;
mod mxc;
mod project;
mod ui;

use anyhow::{anyhow, Context, Result};
use app::App;
use clap::{Parser, Subcommand};
use crossterm::event::{self, Event, KeyEventKind};
use mxc::{Client, Message, Operation};
use project::{Project, CONFIGS};
use std::{path::PathBuf, sync::mpsc, thread, time::Duration};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Project directory containing the MXC configuration files.
    #[arg(short = 'C', long, default_value = ".", global = true)]
    dir: PathBuf,
    /// Path to wxc-exec.exe. By default, resolve it from PATH.
    #[arg(long, global = true)]
    executor: Option<PathBuf>,
    /// Suppress output; the exit status carries the outcome.
    #[arg(short = 'q', long, global = true)]
    quiet: bool,
    #[command(subcommand)]
    command: Option<Commands>,
}
#[derive(Subcommand)]
enum Commands {
    /// Create missing example JSON files without replacing existing files.
    Init,
    /// Start the provisioned container without the TUI.
    Start,
    /// Stop the running container without the TUI.
    Stop,
    /// Print the local container ID, backend, and config file status.
    Status,
}
fn main() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command.as_ref(), Some(Commands::Init)) {
        std::fs::create_dir_all(&cli.dir).context("Create project directory")?;
        for note in Project::open(&cli.dir)?.init()? { if !cli.quiet { println!("{note}"); } }
        return Ok(());
    }
    if matches!(cli.command.as_ref(), Some(Commands::Status)) {
        let project = Project::open(&cli.dir)?;
        let id = project.id()?;
        if cli.quiet { std::process::exit(if id.is_some() { 0 } else { 1 }); }
        let id = id.unwrap_or_else(|| "(none)".into());
        let backend = project.read_config("provision.json").ok().and_then(|v| v.get("containment").and_then(|v| v.as_str()).map(str::to_owned)).unwrap_or_else(|| "Unknown".into());
        let configs = CONFIGS.iter().map(|name| if project.path(name).exists() { (*name).to_owned() } else { format!("{name} (missing)") }).collect::<Vec<_>>().join(", ");
        println!("Path    {}", project.root.display());
        println!("ID      {id}");
        println!("Backend {backend}");
        println!("Configs {configs}");
        println!("State   Unknown (MXC exposes no status operation)");
        return Ok(());
    }
    let project = Project::open(&cli.dir)?;
    let executable = match cli.executor {
        Some(path) if path.is_absolute() => path,
        Some(path) => std::env::current_dir()?.join(path),
        None => PathBuf::from(if cfg!(windows) { "wxc-exec.exe" } else { "wxc-exec" }),
    };
    let client = Client { executable, project };
    match cli.command {
        Some(Commands::Start) => return run_once(client, Operation::Start, cli.quiet),
        Some(Commands::Stop) => return run_once(client, Operation::Stop, cli.quiet),
        _ => {}
    }
    let mut app = App::new(client);
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        while !app.quit {
            app.tick();
            terminal.draw(|frame| ui::render(frame, &app))?;
            if event::poll(Duration::from_millis(60))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat { app.key(key); }
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

fn run_once(client: Client, op: Operation, quiet: bool) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(256);
    let worker = thread::spawn(move || client.run(op, None, &tx));
    for message in rx {
        if let Message::Line(line) = message { if !quiet { println!("{line}"); } }
    }
    let summary = worker.join().map_err(|_| anyhow!("{} worker panicked", op.name()))??;
    if !quiet { println!("{summary}"); }
    Ok(())
}
