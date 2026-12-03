use crate::{mxc::{Client, Message, Operation}, project::CONFIGS};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::{collections::VecDeque, fs, process::Command, sync::mpsc::{self, Receiver, SyncSender}, thread};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus { Actions, Files, Output }
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View { Output, Config }
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State { Unprovisioned, Stopped, Running, Unknown }
pub enum Mode { Normal, Help { scroll: u16 }, Command(String), Confirm(String) }
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action { Probe, Init, Provision, Start, Run, Command, Stop, Deprovision }
pub const ACTIONS: [Action; 8] = [Action::Probe, Action::Init, Action::Provision, Action::Start, Action::Run, Action::Command, Action::Stop, Action::Deprovision];
impl Action {
    pub fn label(self) -> &'static str { match self {
        Self::Probe => "Probe backends", Self::Init => "Init templates", Self::Provision => "Provision", Self::Start => "Start", Self::Run => "Run exec.json", Self::Command => "Run command", Self::Stop => "Stop", Self::Deprovision => "Deprovision",
    } }
    pub fn key(self) -> &'static str { match self { Self::Probe=>"b", Self::Init=>"i", Self::Provision=>"p", Self::Start=>"s", Self::Run=>"e", Self::Command=>"c", Self::Stop=>"x", Self::Deprovision=>"d" } }
}

pub struct App {
    pub client: Client,
    pub focus: Focus,
    pub view: View,
    pub mode: Mode,
    pub action: usize,
    pub file: usize,
    pub busy: Option<Operation>,
    pub observed: String,
    pub state: State,
    pub notice: String,
    pub logs: VecDeque<String>,
    pub scroll: usize,
    pub preview_scroll: u16,
    pub preview: String,
    pub id: String,
    pub backend: String,
    pub quit: bool,
    tx: SyncSender<Message>,
    rx: Receiver<Message>,
}
impl App {
    pub fn new(client: Client) -> Self {
        let (tx, rx) = mpsc::sync_channel(256);
        let mut app = Self {
            client, focus: Focus::Actions, view: View::Output, mode: Mode::Normal,
            action: 0, file: 0, busy: None, observed: "Unknown (not queried)".into(), state: State::Unprovisioned,
            notice: "Select an action or press ? for help".into(), logs: VecDeque::new(), scroll: 0,
            preview_scroll: 0, preview: String::new(), id: String::new(), backend: String::new(), quit: false, tx, rx,
        };
        app.refresh();
        app.log("Project ready. Probe first; existing IDs do not imply a running session.".into());
        app
    }
    pub fn refresh(&mut self) {
        self.id = match self.client.project.id() { Ok(Some(id)) => id, Ok(None) => "(not provisioned locally)".into(), Err(e) => format!("Error: {e:#}") };
        self.backend = self.client.project.read_config("provision.json").ok().and_then(|v| v.get("containment").and_then(|v| v.as_str()).map(str::to_owned)).unwrap_or_else(|| "Unknown".into());
        if !self.provisioned() { self.state = State::Unprovisioned; }
        else if self.state == State::Unprovisioned { self.state = State::Unknown; }
        self.action = self.action.min(self.available().len().saturating_sub(1));
        self.refresh_preview();
    }
    fn provisioned(&self) -> bool { !self.id.starts_with("(not provisioned") && !self.id.starts_with("Error:") }
    fn needs_init(&self) -> bool { CONFIGS.iter().any(|name| !self.client.project.path(name).exists()) }
    pub fn available(&self) -> Vec<Action> {
        let provisioned = self.provisioned();
        ACTIONS.iter().copied().filter(|action| match action {
            Action::Probe => true,
            Action::Init => self.needs_init(),
            Action::Provision => !provisioned,
            Action::Start => provisioned && self.state != State::Running,
            Action::Run | Action::Command | Action::Stop => provisioned && self.state == State::Running,
            Action::Deprovision => provisioned,
        }).collect()
    }
    fn refresh_preview(&mut self) {
        self.preview_scroll = 0;
        self.preview = match fs::read_to_string(self.client.project.path(CONFIGS[self.file])) {
            Ok(text) => text.chars().filter(|c| !c.is_control() || matches!(*c, '\n' | '\r' | '\t')).take(150_000).collect(),
            Err(e) => format!("{}\n\nPress i to create missing example files.", e),
        };
    }
    fn log(&mut self, line: String) {
        if self.logs.len() == 2500 { self.logs.pop_front(); }
        if self.scroll > 0 { self.scroll = self.scroll.saturating_add(1).min(self.logs.len()); }
        self.logs.push_back(line);
    }
    pub fn tick(&mut self) {
        for _ in 0..512 {
            match self.rx.try_recv() {
                Ok(Message::Line(line)) => self.log(line),
                Ok(Message::Done(op, result)) => {
                    self.busy = None;
                    let lifecycle = matches!(op, Operation::Provision | Operation::Start | Operation::Stop | Operation::Deprovision);
                    match result {
                        Ok(message) => {
                            if lifecycle {
                                self.observed = message.clone();
                                self.state = match op { Operation::Provision => State::Stopped, Operation::Start => State::Running, Operation::Stop => State::Stopped, Operation::Deprovision => State::Unprovisioned, _ => self.state };
                            }
                            self.notice = message.clone();
                            self.log(format!("[ok] {message}"));
                        }
                        Err(error) => {
                            if lifecycle { self.observed = "Unknown (operation failed)".into(); self.state = State::Unknown; }
                            self.notice = format!("{} failed; see output", op.name());
                            self.log(format!("[error] {error}"));
                        }
                    }
                    self.refresh();
                }
                Err(_) => break,
            }
        }
    }
    fn launch(&mut self, op: Operation, custom: Option<String>) {
        if self.busy.is_some() { self.notice = "An operation is already in progress".into(); return; }
        self.busy = Some(op);
        self.view = View::Output;
        self.scroll = 0;
        self.notice = format!("Running {}…", op.name());
        self.log(format!("--- {} ---", op.name()));
        let client = self.client.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| client.run(op, custom.as_deref(), &tx)))
                .map_err(|_| "Worker panicked".to_owned())
                .and_then(|r| r.map_err(|e| format!("{e:#}")));
            let _ = tx.send(Message::Done(op, result));
        });
    }
    fn activate(&mut self, action: Action) {
        if self.busy.is_some() { self.notice = "Wait for the active operation to finish".into(); return; }
        if !self.available().contains(&action) { self.notice = format!("{} is not available in the current state", action.label()); return; }
        match action {
            Action::Probe => self.launch(Operation::Probe, None),
            Action::Init => {
                self.view = View::Output;
                match self.client.project.init() {
                    Ok(notes) => { for line in notes { self.log(line); } self.notice = "Templates ready; existing files kept".into(); }
                    Err(e) => self.log(format!("[error] {e:#}")),
                }
                self.refresh();
            }
            Action::Provision => self.launch(Operation::Provision, None),
            Action::Start => self.launch(Operation::Start, None),
            Action::Run => self.launch(Operation::Exec, None),
            Action::Command => self.mode = Mode::Command(String::new()),
            Action::Stop => self.launch(Operation::Stop, None),
            Action::Deprovision => self.mode = Mode::Confirm(String::new()),
        }
    }
    fn change_focus(&mut self, next: Focus) {
        self.focus = next;
        if next == Focus::Files { self.view = View::Config; self.refresh_preview(); }
        if next == Focus::Output { self.view = View::Output; }
    }
    fn cycle(&mut self, reverse: bool) {
        let next = match (self.focus, reverse) {
            (Focus::Actions, false) | (Focus::Output, true) => Focus::Files,
            (Focus::Files, false) | (Focus::Actions, true) => Focus::Output,
            _ => Focus::Actions,
        };
        self.change_focus(next);
    }
    fn move_selection(&mut self, delta: i32) {
        match self.focus {
            Focus::Actions => { let len = self.available().len().max(1) as i32; self.action = (self.action as i32 + delta).clamp(0, len - 1) as usize; }
            Focus::Files => { self.file = (self.file as i32 + delta).clamp(0, CONFIGS.len() as i32 - 1) as usize; self.view = View::Config; self.refresh_preview(); }
            Focus::Output => self.scroll = (self.scroll as i32 - delta).clamp(0, self.logs.len() as i32) as usize,
        }
    }
    fn edit_file(&mut self) {
        if self.busy.is_some() { self.notice = "Cannot open editor during an operation".into(); return; }
        let path = self.client.project.path(CONFIGS[self.file]);
        if !path.is_file() { self.notice = "File missing; initialize templates first (i)".into(); return; }
        match Command::new("notepad.exe").arg(path).spawn() {
            Ok(mut child) => { thread::spawn(move || { let _ = child.wait(); }); self.notice = "Editor opened; press r after saving".into(); }
            Err(e) => self.notice = format!("Unable to open Notepad: {e}"),
        }
    }
    pub fn key(&mut self, key: KeyEvent) {
        // Modal input is handled separately so destructive shortcuts cannot leak through.
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Help { mut scroll } => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('?') => return,
                    KeyCode::Char('j') | KeyCode::Down => scroll = scroll.saturating_add(1),
                    KeyCode::Char('k') | KeyCode::Up => scroll = scroll.saturating_sub(1),
                    KeyCode::PageDown => scroll = scroll.saturating_add(10),
                    KeyCode::PageUp => scroll = scroll.saturating_sub(10),
                    _ => {}
                }
                self.mode = Mode::Help { scroll }; return;
            }
            Mode::Command(mut value) => {
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => { if !value.trim().is_empty() { self.launch(Operation::Exec, Some(value)); return; } }
                    KeyCode::Backspace => { value.pop(); }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && value.len() < 8192 => value.push(c),
                    _ => {}
                }
                self.mode = Mode::Command(value); return;
            }
            Mode::Confirm(mut value) => {
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter if value == "DELETE" => { self.launch(Operation::Deprovision, None); return; }
                    KeyCode::Backspace => { value.pop(); }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && value.len() < 16 => value.push(c),
                    _ => {}
                }
                self.mode = Mode::Confirm(value); return;
            }
            Mode::Normal => {}
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.request_quit(); return;
        }
        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Tab => self.cycle(false), KeyCode::BackTab => self.cycle(true),
            KeyCode::Char('1') => self.change_focus(Focus::Actions),
            KeyCode::Char('2') => self.change_focus(Focus::Files),
            KeyCode::Char('3') => self.change_focus(Focus::Output),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::PageUp => if self.view == View::Config { self.preview_scroll = self.preview_scroll.saturating_sub(12); } else { self.scroll = self.scroll.saturating_add(12).min(self.logs.len()); },
            KeyCode::PageDown => if self.view == View::Config { self.preview_scroll = self.preview_scroll.saturating_add(12); } else { self.scroll = self.scroll.saturating_sub(12); },
            KeyCode::End => { self.scroll = 0; self.preview_scroll = 0; }
            KeyCode::Enter => match self.focus { Focus::Actions => { if let Some(action) = self.available().get(self.action).copied() { self.activate(action); } }, Focus::Files => self.edit_file(), Focus::Output => self.scroll = 0 },
            KeyCode::Char('r') => { if self.busy.is_none() { self.observed = "Unknown (not queried)".into(); self.state = if self.provisioned() { State::Unknown } else { State::Unprovisioned }; self.refresh(); self.notice = "Reloaded project files".into(); } }
            KeyCode::Char('o') => self.change_focus(Focus::Output),
            KeyCode::Char('?') => self.mode = Mode::Help { scroll: 0 },
            KeyCode::Char(c) => if let Some(action) = self.available().into_iter().find(|a| a.key().starts_with(c)) { self.activate(action); },
            _ => {}
        }
    }
    fn request_quit(&mut self) {
        if self.busy.is_some() { self.notice = "Operation in progress; quitting is disabled to preserve lifecycle state".into(); }
        else { self.quit = true; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_follow_session_state() {
        let dir = tempfile::tempdir().unwrap();
        let client = Client { executable: "wxc-exec".into(), project: crate::project::Project::open(dir.path()).unwrap() };
        let mut app = App::new(client);
        assert!(app.available().contains(&Action::Init));
        for name in CONFIGS { std::fs::write(app.client.project.path(name), "{}").unwrap(); }
        assert!(!app.available().contains(&Action::Init));
        assert!(app.available().contains(&Action::Provision));
        assert!(!app.available().contains(&Action::Start));

        app.id = "sandbox-1".into();
        app.state = State::Stopped;
        assert!(app.available().contains(&Action::Start));
        assert!(!app.available().contains(&Action::Stop));
        assert!(!app.available().contains(&Action::Provision));

        app.state = State::Running;
        assert!(!app.available().contains(&Action::Start));
        assert!(app.available().contains(&Action::Stop));
        assert!(app.available().contains(&Action::Run));

        app.state = State::Unknown;
        assert!(app.available().contains(&Action::Start));
        assert!(!app.available().contains(&Action::Stop));

        app.state = State::Unprovisioned;
        app.id = "(not provisioned locally)".into();
        assert!(app.available().contains(&Action::Provision));
        assert!(!app.available().contains(&Action::Deprovision));
    }
}
