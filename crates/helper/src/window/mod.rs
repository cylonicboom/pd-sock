//! The launcher window (`fojo-helper window`), egui through eframe.
//!
//! Deck and pad first (ruled Dec 17): every screen is one column of big
//! rows under a title and a few lines of state. A screen is built as a
//! plain `View` from `State`; one renderer draws every view, and pad, keys
//! and mouse all move the same selection and choose the same row. So the
//! screens can be checked without a window, and none of them handles input
//! on its own.
//!
//! The helper stays the parent of any pd it starts (`builds run`), and when
//! the window closes while a game runs, the helper waits for the game.
//!
//! Words are in `copy.rs`, all first drafts. The look is egui's default:
//! the visual design is Catherine's.

mod browse;
pub mod copy;
mod home;
mod host;
mod notice;
mod pad;
mod prefs;
mod servers;
mod settings;
mod signin;
mod store_screens;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use eframe::egui;
use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

use crate::builds::dossier::Keys;
use crate::builds::{self, fetch, run as buildrun, Builds, DevTree, Entry};
use crate::store::Store;
use pad::{Nav, Pad};
use prefs::Prefs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Home,
    Settings,
    Builds,
    /// One stored build, by id.
    Build(String),
    CleanUp,
    Servers,
    /// One row of the server list, by its place in the list.
    Server(usize),
    SignIn,
    Host,
    Modset,
    /// `current` moved while the player wasn't looking: shown once.
    Notice(String),
}

/// What choosing a row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Play,
    Go(Screen),
    Back,
    Quit,
    ToggleAdvanced,
    OpenSaveFolder,
    MakeCurrent(String),
    Pin(String),
    Unpin(String),
    Check(String),
    CleanUp,
    RefreshServers,
    Join(usize),
    Copy(String),
    StartSignIn,
    OpenUrl(String),
    ToggleHostQuiet,
    ToggleHostSignIn,
    Host,
}

/// One row: what it says, whether it can be chosen, what choosing does.
#[derive(Debug, Clone)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub enabled: bool,
    pub action: Action,
}

impl Item {
    pub fn new(label: impl Into<String>, action: Action) -> Self {
        Self {
            label: label.into(),
            detail: String::new(),
            enabled: true,
            action,
        }
    }
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = d.into();
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Laid out but switched off: its back end does not exist yet.
    pub fn not_built(self) -> Self {
        self.detail(copy::NOT_BUILT).enabled(false)
    }
}

/// A screen, ready to draw.
#[derive(Default)]
pub struct View {
    pub title: String,
    pub lines: Vec<String>,
    pub items: Vec<Item>,
    /// Shown large above the rows: a sign-in code.
    pub big: Option<String>,
    /// A QR code, rows top to bottom, true for a dark module.
    pub qr: Option<Vec<Vec<bool>>>,
}

struct Game {
    label: String,
    task: JoinHandle<Result<i32>>,
}

/// A sign-in by code in progress, and what its status file says.
struct SignIn {
    task: JoinHandle<Result<()>>,
    path: PathBuf,
    run: String,
    status: Option<crate::code::Status>,
}

/// Something slow off the UI thread; its message lands in the status line.
type Job = JoinHandle<Result<String>>;

/// Everything the window knows, apart from egui.
pub struct State {
    dir: PathBuf,
    store: Store,
    builds: Builds,
    prefs: Prefs,
    /// Screens, each with its selected row. Never empty: Home is at the bottom.
    stack: Vec<(Screen, usize)>,
    /// One line about the last thing that happened.
    status: String,
    game: Option<Game>,
    job: Option<Job>,
    quit: bool,
    // read from disk now and then, not every frame
    entries: Vec<Entry>,
    dev: Vec<DevTree>,
    // the server list, while Servers is open
    browser: Option<browse::Browser>,
    list_from: Option<String>,
    /// Text for the clipboard, taken by the window on its next frame.
    clip: Option<String>,
    signin: Option<SignIn>,
    who: Option<String>,
    read_at: Option<Instant>,
}

const REREAD: Duration = Duration::from_secs(2);

impl State {
    pub fn new(dir: PathBuf) -> Self {
        let mut s = Self {
            store: Store::new(dir.clone()),
            builds: Builds::new(&dir),
            prefs: Prefs::load(&dir),
            dir: dir.clone(),
            stack: vec![(Screen::Home, 0)],
            status: String::new(),
            game: None,
            job: None,
            quit: false,
            entries: Vec::new(),
            dev: Vec::new(),
            browser: None,
            list_from: None,
            clip: None,
            signin: None,
            who: None,
            read_at: None,
        };
        s.reread();
        s
    }

    /// Read the store and the sign-in again.
    fn reread(&mut self) {
        self.entries = builds::dossier::Keys::baked()
            .and_then(|k| self.builds.entries(&k))
            .unwrap_or_default();
        self.dev = self.builds.dev_trees().unwrap_or_default();
        self.who = match (self.store.load_pass(), self.store.load_ticket()) {
            (Ok(Some(p)), _) => Some(p.handle.unwrap_or(p.did)),
            (_, Ok(Some(t))) => Some(t.handle.unwrap_or(t.did)),
            _ => None,
        };
        self.read_at = Some(Instant::now());
        self.notice();
    }

    /// Tell the player once when `current` moved under them: a fetch, the
    /// CLI, another launcher. The first build ever seen is only noted.
    fn notice(&mut self) {
        let Some(id) = self.current().map(|e| e.id.clone()) else {
            return;
        };
        if self.prefs.seen_current.as_deref() == Some(id.as_str()) {
            return;
        }
        if self.prefs.seen_current.is_none() {
            self.saw(&id);
            return;
        }
        if !self
            .stack
            .iter()
            .any(|(s, _)| s == &Screen::Notice(id.clone()))
        {
            self.stack.retain(|(s, _)| !matches!(s, Screen::Notice(_)));
            self.stack.push((Screen::Notice(id), 0));
        }
    }

    fn saw(&mut self, id: &str) {
        self.prefs.seen_current = Some(id.to_string());
        self.save_prefs();
    }

    fn current(&self) -> Option<&Entry> {
        self.entries.iter().find(|e| e.current)
    }

    fn screen(&self) -> Screen {
        self.stack.last().map_or(Screen::Home, |s| s.0.clone())
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    fn label_of(&self, id: &str) -> String {
        self.entry(id)
            .map_or_else(|| builds::short(id).to_string(), |e| e.label.clone())
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn spawn_job(
        &mut self,
        rt: &Handle,
        f: impl FnOnce(Builds) -> Result<String> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        let dir = self.dir.clone();
        self.status = copy::BUSY.to_string();
        self.job = Some(rt.spawn_blocking(move || f(Builds::new(&dir))));
    }

    pub fn view(&self) -> View {
        match self.screen() {
            Screen::Home => home::view(self),
            Screen::Settings => settings::view(self),
            Screen::Builds => store_screens::list(self),
            Screen::Build(id) => store_screens::one(self, &id),
            Screen::CleanUp => store_screens::clean_up(self),
            Screen::Servers => servers::list(self),
            Screen::Server(i) => servers::one(self, i),
            Screen::SignIn => signin::view(self),
            Screen::Host => host::view(self),
            Screen::Modset => home::modset(self),
            Screen::Notice(id) => notice::view(self, &id),
        }
    }

    fn sel(&self) -> usize {
        self.stack.last().map_or(0, |s| s.1)
    }

    fn set_sel(&mut self, i: usize) {
        if let Some(top) = self.stack.last_mut() {
            top.1 = i;
        }
    }

    /// Keep the selection on a row that can be chosen.
    fn settle(&mut self, items: &[Item]) {
        let sel = self.sel();
        if items.get(sel).is_some_and(|i| i.enabled) {
            return;
        }
        let near = (sel..items.len())
            .chain((0..sel.min(items.len())).rev())
            .find(|&i| items[i].enabled);
        self.set_sel(near.unwrap_or(0));
    }

    pub fn nav(&mut self, n: Nav, rt: &Handle) {
        let items = self.view().items;
        self.settle(&items);
        let sel = self.sel();
        match n {
            Nav::Up => {
                if let Some(i) = (0..sel).rev().find(|&i| items[i].enabled) {
                    self.set_sel(i);
                }
            }
            Nav::Down => {
                if let Some(i) = (sel + 1..items.len()).find(|&i| items[i].enabled) {
                    self.set_sel(i);
                }
            }
            Nav::Left | Nav::Right => {}
            Nav::Choose => self.choose(sel, rt),
            Nav::Back => self.perform(Action::Back, rt),
        }
    }

    /// A row was chosen, by pad, key or mouse.
    pub fn choose(&mut self, i: usize, rt: &Handle) {
        let items = self.view().items;
        if let Some(item) = items.get(i).filter(|it| it.enabled) {
            self.set_sel(i);
            self.perform(item.action.clone(), rt);
        }
    }

    pub fn perform(&mut self, a: Action, rt: &Handle) {
        match a {
            Action::Go(s) => {
                match s {
                    Screen::Servers => self.open_servers(rt),
                    Screen::SignIn => self.start_signin(rt),
                    _ => {}
                }
                self.stack.push((s, 0));
            }
            Action::StartSignIn => self.start_signin(rt),
            Action::OpenUrl(url) => {
                if let Err(e) = open::that_detached(&url) {
                    self.status = copy::failed(&e.to_string());
                }
            }
            Action::RefreshServers => self.open_servers(rt),
            Action::Copy(text) => {
                self.status = copy::copied(&text);
                self.clip = Some(text);
            }
            Action::Join(i) => {
                if let Err(e) = self.join(i, rt) {
                    self.status = copy::failed(&format!("{e:#}"));
                }
            }
            Action::ToggleHostQuiet => {
                self.prefs.host_quiet = !self.prefs.host_quiet;
                self.save_prefs();
            }
            Action::ToggleHostSignIn => {
                self.prefs.host_signin = !self.prefs.host_signin;
                self.save_prefs();
            }
            Action::Host => {
                let a = host::args(self.prefs.host_quiet, self.prefs.host_signin);
                if let Err(e) = self.start_game("current", a, rt, copy::hosting) {
                    self.status = copy::failed(&format!("{e:#}"));
                }
            }
            Action::ToggleAdvanced => {
                self.prefs.advanced = !self.prefs.advanced;
                self.save_prefs();
            }
            Action::OpenSaveFolder => {
                let opened = self.save_dir().and_then(|d| {
                    std::fs::create_dir_all(&d)?;
                    open::that_detached(&d)?;
                    Ok(())
                });
                if let Err(e) = opened {
                    self.status = copy::failed(&format!("{e:#}"));
                }
            }
            Action::MakeCurrent(id) => {
                let label = self.label_of(&id);
                self.status = match self.builds.set_current(&id) {
                    // the player moved it: nothing to tell them
                    Ok(()) => {
                        self.saw(&id);
                        copy::now_current(&label)
                    }
                    Err(e) => copy::failed(&format!("{e:#}")),
                };
            }
            Action::Pin(id) => {
                let label = self.label_of(&id);
                self.status = match self.builds.pin(&id) {
                    Ok(()) => copy::pinned(&label),
                    Err(e) => copy::failed(&format!("{e:#}")),
                };
            }
            Action::Unpin(id) => {
                let label = self.label_of(&id);
                self.status = match self.builds.unpin(&id) {
                    Ok(_) => copy::unpinned(&label),
                    Err(e) => copy::failed(&format!("{e:#}")),
                };
            }
            Action::Check(id) => {
                let label = self.label_of(&id);
                self.spawn_job(rt, move |b| {
                    let m = b.check(&id)?;
                    Ok(copy::checked(&label, m.files.len()))
                });
            }
            Action::CleanUp => {
                self.spawn_job(rt, |b| Ok(copy::removed(b.gc(false)?.len())));
                self.stack.pop();
            }
            Action::Back => {
                if let Screen::Notice(id) = self.screen() {
                    self.saw(&id);
                }
                // leaving the sign-in screen ends a sign-in still waiting
                if self.screen() == Screen::SignIn {
                    self.cancel_signin();
                }
                if self.stack.len() > 1 {
                    self.stack.pop();
                }
                // the list stops asking once nothing shows it
                if !matches!(self.screen(), Screen::Servers | Screen::Server(_)) {
                    self.browser = None;
                }
            }
            Action::Quit => self.quit = true,
            Action::Play => {
                if let Err(e) = self.play(rt) {
                    self.status = copy::failed(&format!("{e:#}"));
                }
            }
        }
        self.reread();
    }

    fn save_prefs(&mut self) {
        if let Err(e) = self.prefs.save(&self.dir) {
            self.status = copy::failed(&format!("{e:#}"));
        }
    }

    fn save_dir(&self) -> Result<PathBuf> {
        match &self.prefs.savedir {
            Some(d) => Ok(d.clone()),
            None => buildrun::default_save_dir(),
        }
    }

    /// Start the current build, as `builds run current` does.
    fn play(&mut self, rt: &Handle) -> Result<()> {
        self.start_game("current", Vec::new(), rt, copy::playing)
    }

    /// Start a stored build's pd with extra arguments, as `builds run` does.
    fn start_game(
        &mut self,
        which: &str,
        extra: Vec<std::ffi::OsString>,
        rt: &Handle,
        say: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        if self.game.is_some() {
            return Err(anyhow!("a game is already running"));
        }
        let launch = self.builds.launch(
            which,
            &fetch::this_platform(),
            &self.save_dir()?,
            self.prefs.modlist.as_deref(),
            extra,
            false,
            &Keys::baked()?,
            self.prefs.allow_unpublished,
        )?;
        let label = self.label_of(&launch.id);
        let task = rt.spawn(async move { buildrun::spawn_and_wait(&launch).await });
        self.status = say(&label);
        self.game = Some(Game { label, task });
        Ok(())
    }

    /// Ask auth for a code and follow the sign-in, as `login --code` does.
    fn start_signin(&mut self, rt: &Handle) {
        self.cancel_signin();
        let account = self.store.load_account();
        let Some(auth) = account.auth.clone() else {
            return;
        };
        let path = crate::code::default_status_path(&self.store);
        let run = format!("launcher-{}", std::process::id());
        let (store, report) = (
            Store::new(self.dir.clone()),
            crate::code::Reporter::new(Some(path.clone()), Some(run.clone())),
        );
        let task = rt.spawn(async move {
            let r = crate::code::login(&store, &auth, &report).await;
            match &r {
                Ok(()) => store.save_account(&crate::store::Account {
                    auth: Some(auth),
                    handle: account.handle,
                }),
                Err(e) => report.state("failed", &format!("{e:#}")),
            }
            r
        });
        self.signin = Some(SignIn {
            task,
            path,
            run,
            status: None,
        });
    }

    fn cancel_signin(&mut self) {
        if let Some(s) = self.signin.take() {
            if !s.task.is_finished() {
                s.task.abort();
                crate::code::Reporter::new(Some(s.path), Some(s.run))
                    .state("failed", copy::SIGN_IN_CANCELLED);
            }
        }
    }

    /// What signin.json says, when it is this sign-in's.
    fn read_signin(&mut self) {
        let Some(s) = self.signin.as_mut() else {
            return;
        };
        let read = std::fs::read(&s.path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<crate::code::Status>(&raw).ok())
            .filter(|st| st.run == s.run);
        if read.is_some() {
            s.status = read;
        }
    }

    /// Read the server list and start asking. The helper's own servers.json
    /// (what `fojo-helper servers` writes), else the one in the save folder
    /// (pd's default, Net.ServersFile = $S/servers.json).
    fn open_servers(&mut self, rt: &Handle) {
        self.browser = None;
        self.list_from = None;
        let mut paths = vec![self.store.servers_path()];
        if let Ok(d) = self.save_dir() {
            paths.push(d.join(crate::store::SERVERS_FILE));
        }
        for p in paths {
            let Ok(body) = std::fs::read_to_string(&p) else {
                continue;
            };
            match sockcore::servers::ServersFile::parse(&body) {
                Ok(file) => {
                    self.browser = Some(browse::Browser::start(rt, file));
                    self.list_from = Some(p.display().to_string());
                }
                Err(e) => self.status = copy::failed(&format!("{}: {e:#}", p.display())),
            }
            return;
        }
    }

    /// Join row i with the server's build, or the current one when the
    /// server doesn't say. `current` doesn't move.
    fn join(&mut self, i: usize, rt: &Handle) -> Result<()> {
        let row = self
            .browser
            .as_ref()
            .and_then(|b| b.rows.lock().ok()?.get(i).cloned())
            .ok_or_else(|| anyhow!("that server is no longer listed"))?;
        let which = match servers::join_with(self, &row) {
            servers::JoinWith::Build(w) => w,
            servers::JoinWith::No(why) => return Err(anyhow!("{why}")),
        };
        let mut extra: Vec<std::ffi::OsString> = vec!["--connect".into(), row.addr.clone().into()];
        // pd reads pass.json beside the ticket it is pointed at
        let ticket = self.store.ticket_path();
        if ticket.exists() || self.store.pass_path().exists() {
            extra.push("--ticket".into());
            extra.push(ticket.into());
        }
        let name = row.name().to_string();
        self.start_game(&which, extra, rt, |label| copy::joining(&name, label))
    }

    /// Once a frame: notice a game that ended, re-read now and then.
    fn tick(&mut self, rt: &Handle) {
        if self.game.as_ref().is_some_and(|g| g.task.is_finished()) {
            let g = self.game.take().expect("checked");
            self.status = match rt.block_on(g.task) {
                Ok(Ok(code)) => copy::game_ended(code),
                Ok(Err(e)) => copy::failed(&format!("{e:#}")),
                Err(e) => copy::failed(&e.to_string()),
            };
            self.reread();
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            let j = self.job.take().expect("checked");
            self.status = match rt.block_on(j) {
                Ok(Ok(msg)) => msg,
                Ok(Err(e)) => copy::failed(&format!("{e:#}")),
                Err(e) => copy::failed(&e.to_string()),
            };
            self.reread();
        }
        if self.signin.is_some() {
            let done = self.signin.as_ref().is_some_and(|s| s.task.is_finished());
            self.read_signin();
            if done {
                self.reread();
            }
        }
        if self.read_at.is_none_or(|t| t.elapsed() >= REREAD) {
            self.reread();
        }
    }

    pub fn playing(&self) -> Option<&str> {
        self.game.as_ref().map(|g| g.label.as_str())
    }
}

struct App {
    st: State,
    rt: Handle,
    pad: Pad,
    #[cfg(debug_assertions)]
    shot: debug::Shot,
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.st.tick(&self.rt);

        let mut navs = self.pad.poll();
        navs.extend(pad::keys(&ctx));
        #[cfg(debug_assertions)]
        let playing = self.st.playing().is_some();
        navs.extend(self.shot.step(&ctx, playing));
        let moved = !navs.is_empty();
        for n in navs {
            self.st.nav(n, &self.rt);
        }

        let view = self.st.view();
        self.st.settle(&view.items);
        let sel = self.st.sel();
        let mut chosen = None;
        let mut hovered = None;
        let pointer_moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);

        egui::CentralPanel::default().show(root, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(16.0);
                ui.heading(&view.title);
                ui.add_space(8.0);
                for l in &view.lines {
                    ui.label(l);
                }
                if let Some(big) = &view.big {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(big).monospace().size(64.0).strong());
                }
                if let Some(grid) = &view.qr {
                    ui.add_space(8.0);
                    draw_qr(ui, grid);
                }
                if !self.st.status.is_empty() {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(&self.st.status).italics());
                }
                ui.add_space(16.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, item) in view.items.iter().enumerate() {
                        let text = if item.detail.is_empty() {
                            egui::RichText::new(&item.label)
                        } else {
                            egui::RichText::new(format!("{}\n{}", item.label, item.detail))
                        };
                        let mut b = egui::Button::new(text).min_size(egui::vec2(640.0, 64.0));
                        if i == sel {
                            b = b.stroke(egui::Stroke::new(4.0, ui.visuals().selection.bg_fill));
                        }
                        let r = ui.add_enabled(item.enabled, b);
                        if i == sel && moved {
                            r.scroll_to_me(None);
                        }
                        // the mouse moves the selection only when it moves,
                        // so a resting pointer doesn't fight the pad
                        if item.enabled && r.hovered() && pointer_moved {
                            hovered = Some(i);
                        }
                        if r.clicked() {
                            chosen = Some(i);
                        }
                        ui.add_space(8.0);
                    }
                });
            });
        });

        if let Some(i) = hovered {
            self.st.set_sel(i);
        }
        if let Some(i) = chosen {
            self.st.choose(i, &self.rt);
        }
        if let Some(text) = self.st.clip.take() {
            ctx.copy_text(text);
        }
        #[cfg(debug_assertions)]
        self.shot.capture(&ctx);
        if self.st.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // the pad is polled, so frames keep coming; a game in the background
        // needs no faster than this either
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

/// A QR code, dark on a light quiet zone so a phone can read it in either theme.
fn draw_qr(ui: &mut egui::Ui, grid: &[Vec<bool>]) {
    let n = grid.len() as f32;
    let module = (220.0 / (n + 8.0)).floor().max(2.0);
    let side = module * (n + 8.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, egui::Color32::WHITE);
    for (y, row) in grid.iter().enumerate() {
        for (x, &dark) in row.iter().enumerate() {
            if dark {
                let min =
                    rect.min + egui::vec2((x as f32 + 4.0) * module, (y as f32 + 4.0) * module);
                p.rect_filled(
                    egui::Rect::from_min_size(min, egui::vec2(module, module)),
                    0.0,
                    egui::Color32::BLACK,
                );
            }
        }
    }
}

/// Big type for a pad at arm's length.
fn style(ctx: &egui::Context) {
    use egui::{FontId, TextStyle};
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(40.0)),
            (TextStyle::Body, FontId::proportional(22.0)),
            (TextStyle::Button, FontId::proportional(26.0)),
            (TextStyle::Small, FontId::proportional(16.0)),
            (TextStyle::Monospace, FontId::monospace(20.0)),
        ]
        .into();
    });
}

/// Open the window and run until it closes; then wait for a running game,
/// so the helper is still pd's parent until pd is done.
pub fn run(dir: PathBuf, rt: Runtime) -> Result<()> {
    let st = State::new(dir);
    let handle = rt.handle().clone();
    let game = std::sync::Arc::new(std::sync::Mutex::new(None));
    let left = game.clone();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_title(copy::WINDOW_TITLE),
        ..Default::default()
    };
    eframe::run_native(
        "fojo-helper",
        opts,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            #[cfg(unix)]
            close_on_signal(&handle, cc.egui_ctx.clone());
            Ok(Box::new(Leaving {
                app: App {
                    st,
                    rt: handle,
                    pad: Pad::new(),
                    #[cfg(debug_assertions)]
                    shot: debug::Shot::from_env(),
                },
                left,
            }))
        }),
    )
    .map_err(|e| anyhow!("the window: {e}"))?;
    let task = game.lock().ok().and_then(|mut g| g.take());
    if let Some(task) = task {
        let code: Result<i32> = rt.block_on(task).map_err(|e| anyhow!("{e}"))?;
        let code = code?;
        if code != 0 {
            std::process::exit(code);
        }
    }
    Ok(())
}

/// SIGTERM, SIGHUP or SIGINT closes the window, as closing it by hand
/// does: a game still running is waited for (and got the signal from
/// `spawn_and_wait`). Needed because a tokio handler, once a game has
/// registered one, stays for the life of the process: without this the
/// window ignores SIGTERM after its first game (Steam's Exit Game, a
/// session ending).
#[cfg(unix)]
fn close_on_signal(rt: &Handle, ctx: egui::Context) {
    use tokio::signal::unix::{signal, SignalKind};
    rt.spawn(async move {
        let (Ok(mut term), Ok(mut hup), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
            signal(SignalKind::interrupt()),
        ) else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = hup.recv() => {}
            _ = int.recv() => {}
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    });
}

/// Hands a running game back to `run` when the window goes.
struct Leaving {
    app: App,
    left: std::sync::Arc<std::sync::Mutex<Option<JoinHandle<Result<i32>>>>>,
}

impl eframe::App for Leaving {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // a sign-in still waiting ends with the window, and says so
        self.app.st.cancel_signin();
        if let (Some(g), Ok(mut slot)) = (self.app.st.game.take(), self.left.lock()) {
            *slot = Some(g.task);
        }
    }
}

/// Debug builds only: `FOJO_WINDOW_SCRIPT` plays moves (u d l r c b,
/// comma separated; w waits until a game has started and ended) and
/// `FOJO_WINDOW_SHOT=<file.ppm>` saves the window once they are done and
/// closes it. For checking screens without a person.
#[cfg(debug_assertions)]
mod debug {
    use super::{egui, Nav};

    #[derive(Clone, Copy)]
    enum Move {
        Nav(Nav),
        /// Hold until a game has started and ended.
        Wait,
    }

    #[derive(Default)]
    pub struct Shot {
        script: Vec<Move>,
        at: usize,
        saw_game: bool,
        path: Option<String>,
        frame: u64,
        asked: bool,
        saved: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    const EVERY: u64 = 6;

    impl Shot {
        pub fn from_env() -> Self {
            let script = std::env::var("FOJO_WINDOW_SCRIPT")
                .unwrap_or_default()
                .split(',')
                .filter_map(|s| match s.trim() {
                    "u" => Some(Move::Nav(Nav::Up)),
                    "d" => Some(Move::Nav(Nav::Down)),
                    "l" => Some(Move::Nav(Nav::Left)),
                    "r" => Some(Move::Nav(Nav::Right)),
                    "c" => Some(Move::Nav(Nav::Choose)),
                    "b" => Some(Move::Nav(Nav::Back)),
                    "w" => Some(Move::Wait),
                    _ => None,
                })
                .collect();
            Self {
                script,
                path: std::env::var("FOJO_WINDOW_SHOT").ok(),
                ..Default::default()
            }
        }

        /// One scripted move every few frames.
        pub fn step(&mut self, ctx: &egui::Context, playing: bool) -> Option<Nav> {
            self.frame += 1;
            if self.at < self.script.len() {
                ctx.request_repaint();
            }
            if !self.frame.is_multiple_of(EVERY) {
                return None;
            }
            match *self.script.get(self.at)? {
                Move::Wait => {
                    self.saw_game |= playing;
                    if self.saw_game && !playing {
                        self.saw_game = false;
                        self.at += 1;
                    } else {
                        // the game's end is noticed on a repaint
                        ctx.request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    None
                }
                Move::Nav(n) => {
                    self.at += 1;
                    Some(n)
                }
            }
        }

        pub fn capture(&mut self, ctx: &egui::Context) {
            use std::sync::atomic::Ordering;
            let Some(path) = self.path.clone() else {
                return;
            };
            if self.saved.load(Ordering::Acquire) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            if !self.asked
                && self.at >= self.script.len()
                && self.frame >= (self.script.len() as u64 + 3) * EVERY
            {
                self.asked = true;
                let saved = self.saved.clone();
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.resolution();
                    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                    for p in img.pixels() {
                        out.extend_from_slice(&[p.r(), p.g(), p.b()]);
                    }
                    if let Err(e) = std::fs::write(&path, out) {
                        eprintln!("screenshot: {e}");
                    }
                    saved.store(true, Ordering::Release);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(v: &View) -> Vec<(&str, bool)> {
        v.items
            .iter()
            .map(|i| (i.label.as_str(), i.enabled))
            .collect()
    }

    #[test]
    fn selection_skips_switched_off_rows() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut st = State::new(dir.path().to_path_buf());
        let v = st.view();
        // an empty store opens on first run, whose first two rows are off
        assert_eq!(v.title, copy::FIRST_RUN_TITLE);
        assert_eq!(
            labels(&v)[..2],
            [(copy::GET_GAME, false), (copy::ROM_DRAWER, false)]
        );
        st.settle(&v.items);
        assert!(st.sel() > 0 && v.items[st.sel()].enabled);
        for n in [Nav::Up, Nav::Up, Nav::Down, Nav::Up] {
            st.nav(n, rt.handle());
            assert!(st.view().items[st.sel()].enabled, "{n:?}");
        }
    }

    #[test]
    fn back_never_leaves_home() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut st = State::new(dir.path().to_path_buf());
        st.perform(Action::Back, rt.handle());
        assert_eq!(st.stack.len(), 1);
        st.perform(Action::Quit, rt.handle());
        assert!(st.quit);
    }

    /// Put an unpublished build straight into the store.
    fn plant(dir: &std::path::Path, label: &str) -> String {
        use crate::builds::dossier::{canonical, sha256_hex};
        let raw = canonical(&serde_json::json!({
            "format": "fojo-dossier/1", "label": label, "commit": "c",
            "platform": fetch::this_platform(),
            "files": [{"path": "pd", "size": 2, "sha256": sha256_hex(b"pd")}],
        }))
        .unwrap();
        let id = sha256_hex(&raw);
        let b = dir.join("builds").join(&id);
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("manifest.json"), raw).unwrap();
        std::fs::write(b.join("pd"), "pd").unwrap();
        id
    }

    fn finish_job(st: &mut State, rt: &Runtime) {
        while st.busy() {
            std::thread::sleep(Duration::from_millis(5));
            st.tick(rt.handle());
        }
    }

    #[test]
    fn builds_screen_does_what_the_cli_does() {
        let rt = Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (plant(dir.path(), "a"), plant(dir.path(), "b"));
        let mut st = State::new(dir.path().to_path_buf());
        let h = rt.handle();
        // Builds is behind the switch
        assert!(!st.view().items.iter().any(|i| i.label == copy::BUILDS));
        st.perform(Action::ToggleAdvanced, h);
        assert!(st.view().items.iter().any(|i| i.label == copy::BUILDS));

        st.perform(Action::Go(Screen::Build(a.clone())), h);
        st.perform(Action::MakeCurrent(a.clone()), h);
        assert_eq!(st.current().unwrap().id, a);
        st.perform(Action::Back, h);
        st.perform(Action::Pin(b.clone()), h);

        // pinned and current both stay
        st.perform(Action::Go(Screen::CleanUp), h);
        assert!(!st.view().items[0].enabled);
        st.perform(Action::Unpin(b.clone()), h);
        assert!(st.view().items[0].enabled);
        st.perform(Action::CleanUp, h);
        finish_job(&mut st, &rt);
        assert_eq!(st.status, copy::removed(1));
        assert_eq!(st.entries.len(), 1);

        st.perform(Action::Check(a.clone()), h);
        finish_job(&mut st, &rt);
        assert_eq!(st.status, copy::checked("a", 1));
    }

    /// A store build whose pd is a script that writes its arguments down.
    #[cfg(unix)]
    fn plant_runnable(dir: &std::path::Path, label: &str) -> String {
        use crate::builds::dossier::{canonical, sha256_hex};
        use std::os::unix::fs::PermissionsExt;
        let here = fetch::this_platform();
        let exe = format!("pd.{}", here.split('-').next().unwrap());
        let script = b"#!/bin/sh\necho \"$@\" > args.txt\n";
        let raw = canonical(&serde_json::json!({
            "format": "fojo-dossier/1", "label": label, "commit": "c", "platform": here,
            "files": [{"path": exe, "size": script.len(), "sha256": sha256_hex(script)}],
        }))
        .unwrap();
        let id = sha256_hex(&raw);
        let b = dir.join("builds").join(&id);
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("manifest.json"), raw).unwrap();
        std::fs::write(b.join(&exe), script).unwrap();
        std::fs::set_permissions(b.join(&exe), std::fs::Permissions::from_mode(0o755)).unwrap();
        id
    }

    /// Servers open on a list of one, answered as `reply` says.
    fn one_server(st: &mut State, rt: &Runtime, reply: browse::Reply) {
        std::fs::write(
            st.store.servers_path(),
            r#"{"version":1,"servers":[{"name":"s","host":"127.0.0.1","port":9}]}"#,
        )
        .unwrap();
        // every action reads the sign-in from disk again: keep the test's
        let who = st.who.clone();
        st.perform(Action::Go(Screen::Servers), rt.handle());
        st.who = who;
        let rows = st.browser.as_ref().unwrap().rows.clone();
        let mut r = rows.lock().unwrap();
        r[0].live = browse::Liveness::Up;
        r[0].reply = Some(reply);
    }

    fn reply(flags: u8, build: Option<[u8; 32]>) -> browse::Reply {
        let a = browse::tests::answer("s", flags, &browse::tests::block(build, "v", 1));
        browse::read_reply(&a).unwrap()
    }

    fn join_state(st: &State) -> Result<String, &'static str> {
        let row = st.browser.as_ref().unwrap().rows.lock().unwrap()[0].clone();
        match servers::join_with(st, &row) {
            servers::JoinWith::Build(w) => Ok(w),
            servers::JoinWith::No(why) => Err(why),
        }
    }

    fn id_bytes(id: &str) -> [u8; 32] {
        let mut b = [0u8; 32];
        for (i, x) in b.iter_mut().enumerate() {
            *x = u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).unwrap();
        }
        b
    }

    #[test]
    fn join_rules() {
        let rt = Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (mine, other) = (plant(dir.path(), "mine"), plant(dir.path(), "other"));
        let mut st = State::new(dir.path().to_path_buf());
        st.perform(Action::MakeCurrent(mine.clone()), rt.handle());
        // the block's sign-in flag is set: not signed in, so no join
        one_server(&mut st, &rt, reply(0, Some(id_bytes(&other))));
        assert_eq!(join_state(&st), Err(copy::SIGN_IN_FIRST));
        st.who = Some("me".into());
        // the server's own build, from the store; not current
        assert_eq!(join_state(&st), Ok(other.clone()));
        one_server(&mut st, &rt, reply(0, Some([0x42; 32])));
        assert_eq!(join_state(&st), Err(copy::NEEDS_BUILD));
        one_server(&mut st, &rt, reply(0, None));
        assert_eq!(join_state(&st), Ok("current".into()));
        one_server(&mut st, &rt, reply(browse::QF_PASSWORD, None));
        assert_eq!(join_state(&st), Err(copy::NEEDS_PASSWORD));
        // leaving Servers stops the asking
        while st.stack.len() > 1 {
            assert!(st.browser.is_some());
            st.perform(Action::Back, rt.handle());
        }
        assert!(st.browser.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn join_runs_the_servers_build_and_leaves_current() {
        let rt = Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let saves = dir.path().join("saves");
        let (mine, theirs) = (
            plant_runnable(dir.path(), "mine"),
            plant_runnable(dir.path(), "theirs"),
        );
        std::fs::write(
            dir.path().join(prefs::PREFS_FILE),
            serde_json::json!({ "savedir": saves, "allow_unpublished": true }).to_string(),
        )
        .unwrap();
        let mut st = State::new(dir.path().to_path_buf());
        st.perform(Action::MakeCurrent(mine.clone()), rt.handle());
        st.who = Some("me".into());
        one_server(&mut st, &rt, reply(0, Some(id_bytes(&theirs))));
        st.perform(Action::Join(0), rt.handle());
        assert_eq!(st.status, copy::joining("s", "theirs"));
        while st.playing().is_some() {
            std::thread::sleep(Duration::from_millis(5));
            st.tick(rt.handle());
        }
        assert_eq!(st.status, copy::game_ended(0));
        let args = std::fs::read_to_string(saves.join("args.txt")).unwrap();
        assert!(args.contains("--connect 127.0.0.1:9"), "{args}");
        assert_eq!(st.current().unwrap().id, mine);
    }

    #[cfg(unix)]
    #[test]
    fn host_runs_current_with_the_picks() {
        let rt = Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let saves = dir.path().join("saves");
        let mine = plant_runnable(dir.path(), "mine");
        std::fs::write(
            dir.path().join(prefs::PREFS_FILE),
            serde_json::json!({ "savedir": saves, "allow_unpublished": true }).to_string(),
        )
        .unwrap();
        let mut st = State::new(dir.path().to_path_buf());
        st.perform(Action::MakeCurrent(mine), rt.handle());
        st.perform(Action::Go(Screen::Host), rt.handle());
        st.perform(Action::ToggleHostQuiet, rt.handle());
        st.perform(Action::ToggleHostSignIn, rt.handle());
        assert!(Prefs::load(dir.path()).host_quiet);
        st.perform(Action::Host, rt.handle());
        assert_eq!(st.status, copy::hosting("mine"));
        while st.playing().is_some() {
            std::thread::sleep(Duration::from_millis(5));
            st.tick(rt.handle());
        }
        let args = std::fs::read_to_string(saves.join("args.txt")).unwrap();
        assert!(
            args.contains("--host --no-advertise --no-upnp --verify required"),
            "{args}"
        );
    }

    #[test]
    fn a_moved_current_is_told_once() {
        let rt = Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (plant(dir.path(), "a"), plant(dir.path(), "b"));
        let cli = Builds::new(dir.path());
        cli.set_current(&a).unwrap();
        // the first build seen is noted, not announced
        let mut st = State::new(dir.path().to_path_buf());
        assert_eq!(st.screen(), Screen::Home);
        // moved in the window: no notice
        st.perform(Action::MakeCurrent(b.clone()), rt.handle());
        assert_eq!(st.screen(), Screen::Home);
        // moved outside it: one notice, gone for good once seen
        cli.set_current(&a).unwrap();
        st.reread();
        st.reread();
        assert_eq!(st.screen(), Screen::Notice(a.clone()));
        assert_eq!(st.stack.len(), 2);
        st.perform(Action::Back, rt.handle());
        assert_eq!(st.screen(), Screen::Home);
        assert_eq!(State::new(dir.path().to_path_buf()).screen(), Screen::Home);
    }

    #[test]
    fn the_advanced_switch_is_remembered() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut st = State::new(dir.path().to_path_buf());
        st.perform(Action::Go(Screen::Settings), rt.handle());
        assert_eq!(st.view().title, copy::SETTINGS_TITLE);
        st.perform(Action::ToggleAdvanced, rt.handle());
        assert!(State::new(dir.path().to_path_buf()).prefs.advanced);
        st.perform(Action::Back, rt.handle());
        assert_eq!(st.screen(), Screen::Home);
    }
}
