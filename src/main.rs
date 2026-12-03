mod app;
mod mxc;
mod project;
mod ui;

use anyhow::{Context, Result};
use app::App;
use clap::{Parser, Subcommand};
use crossterm::event::{self, Event, KeyEventKind};
use mxc::Client;
use project::Project;
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Project directory containing the MXC configuration files.
    #[arg(short = 'C', long, default_value = ".", global = true)]
    dir: PathBuf,
    /// Path to wxc-exec.exe. By default, resolve it from PATH.
    #[arg(long, global = true)]
    executor: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Commands>,
}
#[derive(Subcommand)]
enum Commands {
    /// Create missing example JSON files without replacing existing files.
    Init,
}
fn main() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command, Some(Commands::Init)) {
        std::fs::create_dir_all(&cli.dir).context("Create project directory")?;
        for note in Project::open(&cli.dir)?.init()? { println!("{note}"); }
        return Ok(());
    }
    let project = Project::open(&cli.dir)?;
    let executable = match cli.executor {
        Some(path) if path.is_absolute() => path,
        Some(path) => std::env::current_dir()?.join(path),
        None => PathBuf::from(if cfg!(windows) { "wxc-exec.exe" } else { "wxc-exec" }),
    };
    let mut app = App::new(Client { executable, project });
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
