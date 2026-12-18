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
//! Words are in `copy.rs`, all PLACEHOLDER. The look is egui's default:
//! the visual design is Catherine's.

pub mod copy;
mod home;
mod pad;
mod prefs;
mod settings;
mod store_screens;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use eframe::egui;
use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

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
pub struct View {
    pub title: String,
    pub lines: Vec<String>,
    pub items: Vec<Item>,
}

struct Game {
    label: String,
    task: JoinHandle<Result<i32>>,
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
            Action::Go(s) => self.stack.push((s, 0)),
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
                    Ok(()) => copy::now_current(&label),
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
                if self.stack.len() > 1 {
                    self.stack.pop();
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
        if self.game.is_some() {
            return Err(anyhow!("a game is already running"));
        }
        let launch = self.builds.launch(
            "current",
            &fetch::this_platform(),
            &self.save_dir()?,
            self.prefs.modlist.as_deref(),
            Vec::new(),
            false,
        )?;
        let label = self.entries.iter().find(|e| e.id == launch.id).map_or_else(
            || builds::short(&launch.id).to_string(),
            |e| e.label.clone(),
        );
        let task = rt.spawn(async move { buildrun::spawn_and_wait(&launch).await });
        self.status = copy::playing(&label);
        self.game = Some(Game { label, task });
        Ok(())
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
        navs.extend(self.shot.step(&ctx));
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
        if let (Some(g), Ok(mut slot)) = (self.app.st.game.take(), self.left.lock()) {
            *slot = Some(g.task);
        }
    }
}

/// Debug builds only: `FOJO_WINDOW_SCRIPT` plays moves (u d l r c b,
/// comma separated) and `FOJO_WINDOW_SHOT=<file.ppm>` saves the window
/// once they are done and closes it. For checking screens without a person.
#[cfg(debug_assertions)]
mod debug {
    use super::{egui, Nav};

    #[derive(Default)]
    pub struct Shot {
        script: Vec<Nav>,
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
                    "u" => Some(Nav::Up),
                    "d" => Some(Nav::Down),
                    "l" => Some(Nav::Left),
                    "r" => Some(Nav::Right),
                    "c" => Some(Nav::Choose),
                    "b" => Some(Nav::Back),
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
        pub fn step(&mut self, ctx: &egui::Context) -> Option<Nav> {
            self.frame += 1;
            ctx.request_repaint();
            if self.frame.is_multiple_of(EVERY) {
                let i = (self.frame / EVERY - 1) as usize;
                return self.script.get(i).copied();
            }
            None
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
            let done_at = (self.script.len() as u64 + 3) * EVERY;
            if !self.asked && self.frame >= done_at {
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
        // no current build: Play is off, so the selection starts lower
        assert_eq!(labels(&v)[0], (copy::PLAY, false));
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
