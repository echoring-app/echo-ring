//! Private links: send a board as an encrypted share, open the ones you get, and delete your own.
//! Everything slow (network, password) runs on a worker thread of the settings window.
//! Links, passwords and delete tokens are never logged.

use super::sharing::{kind_strip, mb_text, sounds_text, Kind};
use super::*;
use echo_ring::publish;
use echo_ring::share::{self, ShareError};
use echo_ring::shareclient::{self, NetError, Posted, Server};
use serde::{Deserialize, Serialize};

/// The windows of private links, one at a time.
pub(super) enum Step {
    /// A file, a private link or published: its name, how long, a password.
    /// `pages`: the wheel pages to choose from, only when sharing from the Wheel page.
    /// `total`: the number of sounds and the size of their files.
    New { kind: Kind, name: String, ids: Vec<String>, pages: Vec<bool>, total: (usize, u64), days: u32, locked: bool, password: String, agreed: bool, apart: bool },
    Report { id: String, private: bool, name: String, text: String },
    /// Something runs on the worker thread.
    Busy(&'static str),
    Made { share: MyShare, copied: bool, saved: bool },
    Open { text: String, problem: Option<String> },
    Password { sealed: Arc<Vec<u8>>, key: share::LinkKey, text: String, wrong: bool },
}

impl Step {
    pub fn new(kind: Kind, name: String, total: (usize, u64), ids: Vec<String>, pages: Vec<bool>) -> Self {
        Step::New { kind, name, ids, pages, total, days: if kind == Kind::Public { 90 } else { 7 }, locked: false, password: String::new(), agreed: false, apart: false }
    }
}

pub(super) fn ticked_pages(pages: &[bool]) -> Vec<usize> {
    pages.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect()
}

/// Name, sounds, wheel pages.
type BoardChoice = (String, Vec<String>, Vec<usize>);

/// What a worker thread comes back with.
pub(super) enum Finished {
    Made { key: share::LinkKey, posted: Result<Posted, String>, name: String, locked: bool, sounds: Vec<String> },
    /// Downloaded, and it asks for a password.
    Locked(Arc<Vec<u8>>, share::LinkKey),
    WrongPassword(Arc<Vec<u8>>, share::LinkKey),
    Opened(Result<echo_ring::board::Board, String>),
    /// A file: its name and what is in it.
    File(String, Result<echo_ring::board::Board, String>),
    /// A published board: its id and what is in it.
    Public(String, Result<echo_ring::board::Board, String>),
    Published { posted: Result<Posted, String>, name: String, sounds: Vec<String> },
    /// Separate sounds: the ids on the service, the sounds that did not make it, and why.
    Apart { online: Vec<MyShare>, left: Vec<String>, problem: Option<String> },
    Reported(Result<(), NetError>),
    Deleted(String, Result<(), NetError>),
}

/// One of your own shares, kept so that you can delete it before it expires.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct MyShare {
    pub id: String,
    pub delete_token: String,
    pub name: String,
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub locked: bool,
    /// The link itself, to copy it again. It stays on this PC, next to the sounds.
    #[serde(default)]
    pub link: String,
    /// The ids of the sounds in it, for the badges in the library.
    #[serde(default)]
    pub sounds: Vec<String>,
    /// Unix time in milliseconds.
    pub expires: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct MyShares {
    shares: Vec<MyShare>,
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(super) fn load_shares(dir: &Path) -> Vec<MyShare> {
    let text = std::fs::read_to_string(dir.join("shares.toml")).unwrap_or_default();
    let mut list = toml::from_str::<MyShares>(&text).unwrap_or_default().shares;
    list.retain(|s| s.expires > now_ms());
    list
}

fn save_shares(dir: &Path, shares: &[MyShare]) -> Result<(), echo_ring::Error> {
    let tmp = dir.join("shares.toml.part");
    std::fs::write(&tmp, toml::to_string(&MyShares { shares: shares.to_vec() }).map_err(|e| e.to_string())?)?;
    std::fs::rename(&tmp, dir.join("shares.toml"))?;
    Ok(())
}

pub(super) fn time_left(expires: u64) -> String {
    match expires.saturating_sub(now_ms()).div_ceil(86_400_000) {
        0 | 1 => tr("Less than a day left").to_string(),
        n => tr("{} days left").replace("{}", &n.to_string()),
    }
}

pub(super) fn net_text(e: NetError) -> String {
    match e {
        NetError::Offline => tr("The sharing service cannot be reached. Check your internet connection."),
        NetError::TimedOut => tr("The sharing service took too long to answer. Try again."),
        NetError::TooLarge => tr("Too big for a link: 20 MB at most. Choose fewer sounds, or save a file."),
        NetError::Gone => tr("This link no longer works: it expired, or it was deleted."),
        NetError::DailyLimit => tr("You have shared a lot today. Try again tomorrow."),
        NetError::Full => tr("The sharing service is full. Try again later, or save a file."),
        NetError::Hidden => tr("Hidden for now: someone reported it, and it is being checked."),
        NetError::NotAccepted => tr("The service does not accept these sounds. One of them may be damaged, or was taken down before."),
        NetError::Refused | NetError::Broken | NetError::AlreadyVoted => tr("The sharing service gave an answer that Echo Ring does not understand."),
    }
    .to_string()
}

fn share_text(e: ShareError) -> String {
    match e {
        ShareError::Invalid => tr("This is not a complete Echo Ring link. Ask for the full link, including the part after the # sign."),
        ShareError::TooNew => tr("This was made with a newer Echo Ring. Update Echo Ring first."),
        ShareError::TooLarge => tr("Too big for a link: 20 MB at most. Choose fewer sounds, or save a file."),
        ShareError::PasswordNeeded | ShareError::CannotOpen => tr("The link is damaged, or it is not the full link."),
        ShareError::System => tr("Windows is short of memory. Close some programs and try again."),
    }
    .to_string()
}

/// A board from a link or a file, once its sounds are known to be safe to load. Takes a moment.
pub(super) fn checked(board: Result<echo_ring::board::Board, echo_ring::Error>, problem: &str) -> Result<echo_ring::board::Board, String> {
    let board = board.map_err(|e| format!("{problem}: {e}"))?;
    match echo_ring::untrusted::check_private(&board) {
        Ok(()) => Ok(board),
        Err(e) => {
            echo_ring::log!("board not opened: {e}");
            Err(tr("One of these sounds is too long for Echo Ring (15 minutes at most), so it did not open them.").to_string())
        }
    }
}

/// Decrypt on the worker thread, and read the board that is inside.
fn open_sealed(sealed: Arc<Vec<u8>>, key: share::LinkKey, password: Option<&str>) -> Finished {
    match share::open(&sealed, &key, password) {
        Ok(bytes) => Finished::Opened(checked(echo_ring::board::read_bytes(&bytes), tr("Cannot open these sounds"))),
        Err(ShareError::PasswordNeeded) => Finished::Locked(sealed, key),
        Err(ShareError::CannotOpen) if password.is_some() => Finished::WrongPassword(sealed, key),
        Err(e) => Finished::Opened(Err(share_text(e))),
    }
}

/// The buttons at the bottom of a window: (main one, Cancel).
fn buttons(ui: &mut egui::Ui, action: &str, on: bool, cancel: &str) -> (bool, bool) {
    buttons_with(ui, action, on, cancel, "")
}

/// The same, with a few words on the left.
fn buttons_with(ui: &mut egui::Ui, action: &str, on: bool, cancel: &str, text: &str) -> (bool, bool) {
    ui.add_space(18.0);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 38.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let b = egui::Button::new(RichText::new(action).font(semibold(14.5)).color(Color32::WHITE)).fill(pal().accent).stroke(egui::Stroke::NONE).min_size(egui::vec2(120.0, 38.0));
        let go = ui.add_enabled(on, b).clicked();
        let back = ui.add(egui::Button::new(RichText::new(cancel).size(14.5)).min_size(egui::vec2(96.0, 38.0))).clicked();
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::hover());
        paint_text(ui.painter(), r, text, egui::FontId::proportional(14.0), pal().soft);
        (go, back)
    })
    .inner
}

/// "7 days", as one of a row.
fn day_button(ui: &mut egui::Ui, w: f32, text: &str, on: bool) -> egui::Response {
    let c = pal();
    let b = egui::Button::new(RichText::new(text).size(14.5).color(c.ink)).fill(if on { c.pick } else { Color32::TRANSPARENT }).stroke(egui::Stroke::new(if on { 2.0 } else { 1.0 }, if on { c.link } else { c.edge }));
    ui.add_sized(egui::vec2(w, 36.0), b)
}

fn title(ui: &mut egui::Ui, text: &str, under: &str) {
    ui.label(RichText::new(text).font(semibold(20.0)).color(pal().ink));
    if !under.is_empty() {
        ui.add(egui::Label::new(RichText::new(under).size(14.0).color(pal().soft)).wrap());
    }
    ui.add_space(12.0);
}

fn problem_line(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().danger)).wrap());
}

fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, hidden: bool) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).password(hidden).char_limit(300).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(12, 9)))
}

impl SettingsApp {
    /// Run `work` on a thread; its answer is dropped if the window has moved on in the meantime.
    fn link_job(&mut self, ctx: &egui::Context, text: &'static str, work: impl FnOnce() -> Finished + Send + 'static) {
        self.share_job += 1;
        self.share = Some(Share::Link(Step::Busy(text)));
        let (tx, ctx, job) = (self.share_tx.clone(), ctx.clone(), self.share_job);
        std::thread::spawn(move || {
            let _ = tx.send(ShareMsg::Finished(job, work()));
            ctx.request_repaint();
        });
    }

    /// A `.echoring` file: read and checked on the worker thread, then shown.
    pub(super) fn open_import(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.link_job(ctx, tr("Checking the sounds..."), move || Finished::File(file_name(&path), checked(echo_ring::board::read(&path), tr("Cannot open this file"))));
    }

    /// From a click in the browser, or pasted. Any website can start this: it only ever leads to
    /// the import window, and does nothing while another window is open.
    pub(super) fn open_link(&mut self, ctx: &egui::Context, text: &str) {
        if self.share.is_some() || self.wizard_step.is_some() || self.editor.is_some() || self.icon_picker.is_some() || self.confirm_delete.is_some() {
            self.status = tr("Close this window first, then open the link again.").to_string();
            return;
        }
        self.fetch_link(ctx, text);
    }

    fn fetch_link(&mut self, ctx: &egui::Context, text: &str) {
        let Some(server) = shareclient::server() else { return };
        if let Some(id) = publish::parse_link(text) {
            return self.fetch_public(ctx, id);
        }
        match share::Link::parse(text) {
            Ok(link) => {
                self.private_id = Some(link.id.clone());
                self.link_job(ctx, tr("Getting the sounds..."), move || match shareclient::download(&server, &link.id) {
                Ok(sealed) => open_sealed(Arc::new(sealed), link.key, None),
                Err(e) => Finished::Opened(Err(net_text(e))),
                })
            }
            Err(e) => self.share = Some(Share::Link(Step::Open { text: String::new(), problem: Some(share_text(e)) })),
        }
    }

    pub(super) fn fetch_public(&mut self, ctx: &egui::Context, id: String) {
        let Some(server) = shareclient::server() else { return };
        self.link_job(ctx, tr("Getting and checking the sounds..."), move || {
            let board = shareclient::download_public(&server, &id).map_err(net_text).and_then(|b| browse::read_public(&b));
            Finished::Public(id, board)
        });
    }

    fn publish_board(&mut self, ctx: &egui::Context, server: Server, board: BoardChoice, days: u32) {
        let (cfg, dir) = (self.cfg.clone(), self.config_dir());
        self.link_job(ctx, tr("Preparing and publishing..."), move || {
            let (name, sound_ids, pages) = board;
            let ids = echo_ring::board::sounds_in(&cfg, &echo_ring::board::ExportChoice { name: &name, sound_ids, pages });
            let posted = browse::make_public(&cfg, &name, &ids, |p| dir.join(p)).and_then(|b| shareclient::publish(&server, &b, days).map_err(net_text));
            Finished::Published { posted, name: publish::tidy(&name, 60), sounds: ids }
        });
    }

    /// Each sound on its own. Every one is noted as soon as it is online, so that nothing is
    /// published that can't be deleted, even if the window closes half-way.
    fn publish_apart(&mut self, ctx: &egui::Context, server: Server, ids: Vec<String>, days: u32) {
        let (cfg, dir) = (self.cfg.clone(), self.config_dir());
        let go_on = Arc::new(AtomicBool::new(true));
        self.publishing = Some((0, ids.len(), go_on.clone()));
        let (tx, repaint, job) = (self.share_tx.clone(), ctx.clone(), self.share_job + 1);
        self.link_job(ctx, tr("Preparing and publishing..."), move || {
            let base = server.url();
            let (mut online, mut left, mut problem) = (Vec::new(), Vec::new(), None);
            let mut stop = false;
            for id in ids {
                let Some(name) = cfg.sound(&id).map(|s| publish::tidy(s.label(), 60)) else { continue };
                if stop || !go_on.load(Ordering::Relaxed) {
                    left.push(id);
                    continue;
                }
                let posted = browse::make_public(&cfg, &name, std::slice::from_ref(&id), |p| dir.join(p)).and_then(|b| {
                    shareclient::publish(&server, &b, days).map_err(|e| {
                        // The others would fail as well.
                        stop = matches!(e, NetError::Offline | NetError::TimedOut | NetError::DailyLimit | NetError::Full);
                        net_text(e)
                    })
                });
                match posted {
                    Ok(p) => {
                        let link = publish::url(&base, &p.id);
                        let s = MyShare { id: p.id, delete_token: p.delete_token, name, public: true, locked: false, link, sounds: vec![id], expires: p.expires };
                        let _ = tx.send(ShareMsg::PublishedOne(job, s.clone()));
                        repaint.request_repaint();
                        online.push(s);
                    }
                    Err(e) => {
                        left.push(id);
                        problem.get_or_insert(e);
                    }
                }
            }
            Finished::Apart { online, left, problem }
        });
    }

    pub(super) fn published_one(&mut self, job: u64, s: MyShare) {
        self.note_share(Some(s), "");
        if let Some(p) = &mut self.publishing {
            p.0 += 1;
            if job != self.share_job || !matches!(self.share, Some(Share::Link(Step::Busy(_)))) {
                p.2.store(false, Ordering::Relaxed);
            }
        }
    }

    fn make_link(&mut self, ctx: &egui::Context, server: Server, board: BoardChoice, days: u32, password: Option<String>) {
        let (cfg, dir) = (self.cfg.clone(), self.config_dir());
        self.link_job(ctx, tr("Encrypting and sending..."), move || {
            let (name, sound_ids, pages) = board;
            let locked = password.is_some();
            let mut key = [0; 16];
            let choice = echo_ring::board::ExportChoice { name: &name, sound_ids, pages };
            let sounds = echo_ring::board::sounds_in(&cfg, &choice);
            let posted = (|| {
                let (_, bytes) = echo_ring::board::export_bytes(&cfg, &choice, |p| dir.join(p)).map_err(|e| format!("{}: {e}", tr("Cannot save")))?;
                key = share::new_link_key().map_err(share_text)?;
                let sealed = share::seal(&bytes, &key, password.as_deref()).map_err(share_text)?;
                shareclient::upload(&server, &sealed, days).map_err(net_text)
            })();
            Finished::Made { key, posted, name, locked, sounds }
        });
    }

    /// Remember a share, or forget one. False: it could not be written down.
    fn note_share(&mut self, add: Option<MyShare>, forget: &str) -> bool {
        let dir = self.config_dir();
        let mut all = load_shares(&dir);
        all.retain(|s| s.id != forget);
        all.extend(add);
        let ok = save_shares(&dir, &all).is_ok();
        self.shares = all;
        ok
    }

    pub(super) fn link_finished(&mut self, job: u64, done: Finished) {
        // Taken offline, even if the window was closed in the meantime.
        // Refused: the service no longer knows it, so it is gone as well.
        if let Finished::Deleted(id, Ok(()) | Err(NetError::Refused | NetError::Gone)) = &done {
            let name = self.shares.iter().find(|s| s.id == *id).map(|s| s.name.clone()).unwrap_or_default();
            self.note_share(None, id);
            if job == self.share_job && matches!(self.share, Some(Share::Link(Step::Busy(_)))) {
                self.share = None;
            }
            return self.note(tr("{} is no longer online. Your sounds are still on this PC.").replace("{}", &name));
        }
        if job != self.share_job || !matches!(self.share, Some(Share::Link(Step::Busy(_)))) {
            // Cancelled while it was being sent: take it off the service again.
            if let (Finished::Apart { online, .. }, Some(server)) = (&done, shareclient::server()) {
                let (tx, online) = (self.share_tx.clone(), online.clone());
                std::thread::spawn(move || {
                    for s in online {
                        let r = shareclient::delete(&server, &s.id, &s.delete_token);
                        let _ = tx.send(ShareMsg::Finished(0, Finished::Deleted(s.id, r)));
                    }
                });
                return;
            }
            if let (Finished::Made { posted: Ok(p), .. } | Finished::Published { posted: Ok(p), .. }, Some(server)) = (done, shareclient::server()) {
                std::thread::spawn(move || shareclient::delete(&server, &p.id, &p.delete_token));
            }
            return;
        }
        let base = shareclient::server().map(|s| s.url()).unwrap_or_default();
        self.share = Some(match done {
            Finished::Made { key, posted: Ok(p), name, locked, sounds } => {
                let link = share::Link { id: p.id.clone(), key }.url(&base);
                let share = MyShare { id: p.id, delete_token: p.delete_token, name, public: false, locked, link, sounds, expires: p.expires };
                self.ticks.clear();
                let saved = self.note_share(Some(share.clone()), "");
                Share::Link(Step::Made { share, copied: false, saved })
            }
            Finished::Published { posted: Ok(p), name, sounds } => {
                let link = publish::url(&base, &p.id);
                let share = MyShare { id: p.id, delete_token: p.delete_token, name, public: true, locked: false, link, sounds, expires: p.expires };
                self.ticks.clear();
                let saved = self.note_share(Some(share.clone()), "");
                Share::Link(Step::Made { share, copied: false, saved })
            }
            Finished::Apart { online, left, problem } => {
                self.publishing = None;
                // What did not make it stays ticked, to try again.
                self.ticks.clear();
                self.ticks.ids.extend(left.iter().cloned());
                let n = online.len();
                let mut text = match n {
                    0 => tr("Nothing was published.").to_string(),
                    1 => tr("1 sound is now public. It is in My public, where you can take it offline.").to_string(),
                    n => tr("{} sounds are now public. They are in My public, where you can take them offline.").replace("{}", &n.to_string()),
                };
                if !left.is_empty() {
                    let names: Vec<_> = left.iter().filter_map(|id| self.cfg.sound(id)).map(|s| s.label().to_string()).collect();
                    text += &format!("\n\n{}\n{}", tr("Not published, and still ticked: {}.").replace("{}", &names.join(", ")), problem.unwrap_or_default());
                }
                Share::Done(text, left.is_empty() && n > 0, None)
            }
            Finished::Public(id, Ok(board)) => {
                self.added_rows.clear();
                Share::Import { public: Some(id), private: None, from: tr("Published by someone who uses Echo Ring").to_string(), board, with_hotkeys: false }
            }
            Finished::Reported(Ok(())) => Share::Done(tr("Report sent, thank you.").to_string(), true, None),
            Finished::Reported(Err(e)) => Share::Done(net_text(e), false, None),
            Finished::Made { posted: Err(e), .. } | Finished::Published { posted: Err(e), .. } | Finished::Public(_, Err(e)) | Finished::Opened(Err(e)) | Finished::File(_, Err(e)) => Share::Done(e, false, None),
            Finished::Locked(sealed, key) => Share::Link(Step::Password { sealed, key, text: String::new(), wrong: false }),
            Finished::WrongPassword(sealed, key) => Share::Link(Step::Password { sealed, key, text: String::new(), wrong: true }),
            // Always the list first: nothing is added or played before the person says so.
            Finished::Opened(Ok(board)) => Share::Import { public: None, private: self.private_id.take(), from: tr("From a private link").to_string(), board, with_hotkeys: false },
            Finished::File(from, Ok(board)) => Share::Import { public: None, private: None, from, board, with_hotkeys: false },
            Finished::Deleted(_, Err(e)) => Share::Done(net_text(e), false, None),
            Finished::Deleted(_, Ok(())) => return,
        });
    }

    pub(super) fn delete_link(&mut self, ctx: &egui::Context, s: MyShare) {
        let Some(server) = shareclient::server() else { return };
        self.link_job(ctx, tr("Taking it offline..."), move || {
            let r = shareclient::delete(&server, &s.id, &s.delete_token);
            Finished::Deleted(s.id, r)
        });
    }

    pub(super) fn link_ui(&mut self, ctx: &egui::Context) {
        let Some(Share::Link(mut step)) = self.share.take() else { return };
        let (c, accent) = (pal(), self.accent());
        let mut close = false;
        // What to do once the window is drawn.
        enum Next {
            Go,
            Fetch(String),
            Unlock,
            Delete(MyShare),
            Report,
        }
        let mut next = None;
        let pages_before = if let Step::New { pages, .. } = &step { pages.clone() } else { Vec::new() };
        dialog("private-link").show(ctx, |ui| {
            ui.set_width(480.0);
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            match &mut step {
                Step::New { kind, name, ids, pages, total, days, locked, password, agreed, apart } => {
                    let alone = *kind == Kind::Public && ids.len() == 1;
                    let several = *kind == Kind::Public && ids.len() > 1;
                    let heading = match kind {
                        _ if !pages.is_empty() => tr("Share wheel pages"),
                        Kind::File => tr("Save as a file"),
                        Kind::Link => tr("Create a private link"),
                        Kind::Public if alone => tr("Publish a sound"),
                        Kind::Public => tr("Publish sounds"),
                    };
                    title(ui, heading, "");
                    let third = |ui: &egui::Ui| (ui.available_width() - 20.0) / 3.0;
                    // From the Wheel page: which pages, and where they go.
                    if !pages.is_empty() {
                        egui::ScrollArea::vertical().id_salt("pages").max_height(118.0).show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                for (i, on) in pages.iter_mut().enumerate() {
                                    let n = self.cfg.wheel.pages.get(i).map_or(0, |p| p.slots.iter().filter(|s| self.cfg.sound(s).is_some()).count());
                                    check_chip(ui, on, &self.page_name(i), n, c.ink, c.pick);
                                }
                            });
                        });
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let w = (ui.available_width() - 10.0) / 2.0;
                            for (k, label) in [(Kind::File, "File"), (Kind::Link, "Private link")] {
                                if choice_card(ui, w, tr(label), k.tag(), *kind == k, accent).clicked() {
                                    *kind = k;
                                }
                            }
                        });
                        ui.add_space(10.0);
                    }
                    // The two choices above say it already. Publishing several sounds is long: in a low
                    // window, the warning under it says the same.
                    if pages.is_empty() && !(several && ui.ctx().content_rect().height() < 690.0) {
                        kind_strip(ui, *kind, kind.who());
                        ui.add_space(12.0);
                    }
                    if several {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let w = (ui.available_width() - 10.0) / 2.0;
                            for (a, label, sub) in [(false, tr("One collection"), tr("Together, under one name")), (true, tr("Separate sounds"), tr("Each one on its own"))] {
                                if choice_card(ui, w, label, sub, *apart == a, accent).clicked() {
                                    *apart = a;
                                }
                            }
                        });
                        ui.add_space(10.0);
                    }
                    // A sound on its own has the name that it has in the library.
                    if !alone && !(several && *apart) { ui.horizontal(|ui| {
                        ui.label(RichText::new(if several { tr("Name of the collection") } else { tr("Name") }).font(semibold(14.5)).color(c.ink));
                        ui.add_space(4.0);
                        ui.add(egui::TextEdit::singleline(name).char_limit(60).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(12, 8)));
                    });
                    ui.add_space(10.0); }
                    let soft = |ui: &mut egui::Ui, t: &str| _ = ui.add(egui::Label::new(RichText::new(t).size(14.0).color(c.soft)).wrap());
                    if *kind == Kind::File {
                        soft(ui, tr("Echo Ring saves one file on this PC, with the sounds and their icons. Nothing is sent online."));
                    } else {
                        ui.label(RichText::new(if *kind == Kind::Public { tr("Take it down after") } else { tr("Delete the online copy after") }).font(semibold(14.5)).color(c.ink));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let w = third(ui);
                            let choices = if *kind == Kind::Public { [(30, tr("30 days")), (90, tr("90 days")), (365, tr("1 year"))] } else { [(1, tr("1 day")), (7, tr("7 days")), (30, tr("30 days"))] };
                            for (d, label) in choices {
                                if day_button(ui, w, label, *days == d).clicked() {
                                    *days = d;
                                }
                            }
                        });
                        ui.add_space(10.0);
                    }
                    let mut problem = None;
                    match kind {
                        Kind::File => {}
                        Kind::Link => {
                            pill_toggle(ui, locked, tr("Ask for a password"), accent);
                            if *locked {
                                ui.add_space(4.0);
                                field(ui, password, tr("Password"), false);
                                ui.add(egui::Label::new(RichText::new(tr("Send it apart from the link. Nobody can recover it, not even you.")).size(13.5).color(c.soft)).wrap());
                            }
                            // Room for the list of sounds and the encryption around the files.
                            if total.1 + 200_000 >= shareclient::MAX_SHARE as u64 {
                                problem = Some(net_text(NetError::TooLarge));
                            }
                        }
                        Kind::Public => {
                            ui.add(egui::Label::new(RichText::new(tr("Anyone can download these sounds and keep them, even after you take them offline. Keys, tags and wheel pages are not published. These names will be public:")).size(14.0).color(Kind::Public.colors().0)).wrap());
                            egui::Frame::new().fill(c.card).corner_radius(10).inner_margin(10).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::ScrollArea::vertical().id_salt("names").max_height((ui.ctx().content_rect().height() - 580.0).clamp(48.0, 170.0)).auto_shrink([false, true]).show_rows(ui, 24.0, ids.len(), |ui, rows| {
                                    for id in &ids[rows] {
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
                                        let label = self.cfg.sound(id).map(|s| publish::tidy(s.label(), 80)).unwrap_or_default();
                                        paint_text(ui.painter(), r, &label, egui::FontId::proportional(14.5), c.ink);
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.scope(|ui| {
                                ui.spacing_mut().icon_width = 20.0;
                                ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.5, c.soft);
                                ui.checkbox(agreed, RichText::new(tr("I have the right to share these sounds")).size(14.5));
                            });
                            soft(ui, tr("Replays can hold the voices of your friends: ask them first."));
                            if *apart && ids.len() > 20 {
                                problem = Some(tr("20 separate sounds at most at a time. Choose fewer, or make a collection.").to_string());
                            } else if ids.len() > publish::MAX_SOUNDS {
                                problem = Some(tr("200 sounds at most. Choose fewer sounds.").to_string());
                            }
                        }
                    }
                    if let Some(p) = &problem {
                        problem_line(ui, p);
                    }
                    let some = !ids.is_empty() || pages.contains(&true);
                    let ready = some && problem.is_none() && !name.trim().is_empty() && match kind {
                        Kind::File => true,
                        Kind::Link => !*locked || !password.trim().is_empty(),
                        Kind::Public => *agreed,
                    };
                    let action = match kind {
                        Kind::File => tr("Save the file..."),
                        Kind::Link => tr("Create the link"),
                        Kind::Public => tr("Publish for everyone"),
                    };
                    let (go, cancel) = buttons_with(ui, action, ready, tr("Cancel"), &if some { format!("{}, {}", sounds_text(total.0), mb_text(total.1)) } else { tr("Nothing chosen yet").to_string() });
                    close = cancel;
                    if go {
                        next = Some(Next::Go);
                    }
                }
                Step::Report { id, private, name, text } => {
                    title(ui, tr("Report these sounds"), tr("What is wrong? If a sound is yours, say which one, what you own and how to reach you."));
                    if *private {
                        ui.add(egui::Label::new(RichText::new(tr("Private sounds are encrypted: the owner of the service can't hear them and only reads your message.")).size(14.0).color(c.soft)).wrap());
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new(if name.trim().is_empty() { tr("Private link") } else { name.as_str() }).font(semibold(14.5)).color(c.ink));
                    ui.add_space(6.0);
                    ui.add(egui::TextEdit::multiline(text).desired_rows(4).char_limit(if id.contains('/') { 365 } else { 450 }).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(12, 9)));
                    let (go, cancel) = buttons(ui, tr("Send"), !text.trim().is_empty(), tr("Cancel"));
                    close = cancel;
                    if go {
                        next = Some(Next::Report);
                    }
                }
                Step::Busy(text) => {
                    let text = match &self.publishing {
                        Some((n, of, _)) => format!("{text} {n}/{of}"),
                        None => text.to_string(),
                    };
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(28.0).color(accent));
                        ui.add_space(8.0);
                        ui.label(RichText::new(text).size(15.0).color(c.ink));
                    });
                    ui.add_space(16.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        close = ui.add(egui::Button::new(RichText::new(tr("Cancel")).size(14.5)).min_size(egui::vec2(96.0, 38.0))).clicked();
                    });
                }
                Step::Made { share, copied, saved } => {
                    if share.public {
                        title(ui, tr("Your sounds are public"), "");
                        kind_strip(ui, Kind::Public, tr("Everyone can find them in Browse public. You can also send this link."));
                    } else {
                        title(ui, tr("Your private link is ready"), "");
                        kind_strip(ui, Kind::Link, tr("Send it to your friends. It opens Echo Ring and shows them the sounds."));
                    }
                    ui.add_space(12.0);
                    let mut shown = share.link.clone();
                    field(ui, &mut shown, "", false);
                    ui.add_space(4.0);
                    let mut info = format!("{}  \u{00B7}  {}", share.name, time_left(share.expires));
                    if share.locked {
                        info += &format!("  \u{00B7}  {}", tr("with a password"));
                    }
                    ui.add(egui::Label::new(RichText::new(info).size(14.0).color(c.soft)).wrap());
                    if !*saved {
                        problem_line(ui, tr("This link could not be noted on your PC: you can only delete it from this window."));
                    }
                    ui.add_space(18.0);
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 38.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let b = egui::Button::new(RichText::new(if *copied { tr("Copied") } else { tr("Copy the link") }).font(semibold(14.5)).color(Color32::WHITE)).fill(accent).stroke(egui::Stroke::NONE).min_size(egui::vec2(130.0, 38.0));
                        if ui.add(b).clicked() {
                            ui.ctx().copy_text(share.link.clone());
                            *copied = true;
                        }
                        close = ui.add(egui::Button::new(RichText::new(tr("Close")).size(14.5)).min_size(egui::vec2(96.0, 38.0))).clicked();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new(tr("Take offline")).size(14.5).color(c.danger)).min_size(egui::vec2(96.0, 38.0))).clicked() {
                                next = Some(Next::Delete(share.clone()));
                            }
                        });
                    });
                }
                Step::Open { text, problem } => {
                    title(ui, tr("Add from a private link"), "");
                    kind_strip(ui, Kind::Link, tr("Paste the link that you got. You see the sounds before anything is added."));
                    ui.add_space(12.0);
                    let r = field(ui, text, "https://...", false);
                    if ui.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                    if let Some(p) = problem {
                        problem_line(ui, p);
                    }
                    let ready = !text.trim().is_empty();
                    let (go, cancel) = buttons(ui, tr("Open"), ready, tr("Cancel"));
                    close = cancel;
                    if go || (enter && ready) {
                        next = Some(Next::Fetch(text.clone()));
                    }
                }
                Step::Password { text, wrong, .. } => {
                    title(ui, tr("This link has a password"), tr("Ask the person who sent it to you."));
                    let r = field(ui, text, tr("Password"), true);
                    if ui.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                    if *wrong {
                        problem_line(ui, tr("Wrong password, or the link is damaged."));
                    }
                    let ready = !text.trim().is_empty();
                    let (go, cancel) = buttons(ui, tr("Open"), ready, tr("Cancel"));
                    close = cancel;
                    if go || (enter && ready) {
                        next = Some(Next::Unlock);
                    }
                }
            }
        });
        if close {
            if let Some((_, _, go_on)) = self.publishing.take() {
                go_on.store(false, Ordering::Relaxed);
            }
            return;
        }
        if let Step::New { ids, pages, total, .. } = &mut step {
            if *pages != pages_before {
                *total = self.measure(ids, pages);
            }
        }
        if let (Some(Next::Go), Step::New { kind: Kind::File, name, .. }) = (&next, &step) {
            // The window stays until Windows gives the place for the file.
            let default = format!("{}.echoring", echo_ring::config::slugify(name));
            let tx = self.share_tx.clone();
            std::thread::spawn(move || {
                if let Some(p) = board_file_dialog(true, &default) {
                    let _ = tx.send(ShareMsg::ExportTo(p));
                }
            });
            next = None;
        }
        let Some(server) = shareclient::server() else {
            // Only files.
            self.share = Some(Share::Link(step));
            return;
        };
        match (next, step) {
            (Some(Next::Go), Step::New { kind: Kind::Link, name, ids, pages, days, locked, password, .. }) => self.make_link(ctx, server, (name, ids, ticked_pages(&pages)), days, locked.then(|| password.trim().to_string())),
            (Some(Next::Go), Step::New { kind: Kind::Public, ids, days, agreed: true, apart: true, .. }) => self.publish_apart(ctx, server, ids, days),
            (Some(Next::Go), Step::New { kind: Kind::Public, name, ids, days, agreed: true, .. }) => self.publish_board(ctx, server, (name, ids, Vec::new()), days),
            (Some(Next::Report), Step::Report { id, text, name, .. }) => {
                // One sound of a collection: the report is about the collection, and says which sound.
                let (id, text) = match id.split_once('/') {
                    Some((of, _)) => (of.to_string(), format!("{name}: {}", text.trim())),
                    None => (id, text),
                };
                self.link_job(ctx, tr("Sending..."), move || Finished::Reported(shareclient::report(&server, &id, &text)))
            }
            (Some(Next::Fetch(text)), _) => self.fetch_link(ctx, &text),
            (Some(Next::Unlock), Step::Password { sealed, key, text, .. }) => self.link_job(ctx, tr("Checking the password..."), move || open_sealed(sealed, key, Some(text.trim()))),
            (Some(Next::Delete(s)), _) => self.delete_link(ctx, s),
            (_, step) => self.share = Some(Share::Link(step)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_noted_by_older_versions_still_open() {
        let old = "[[shares]]\nid = \"a\"\ndelete_token = \"t\"\nname = \"x\"\nexpires = 1\n";
        let s = &toml::from_str::<MyShares>(old).unwrap().shares[0];
        assert!(!s.public && !s.locked && s.link.is_empty() && s.sounds.is_empty());
    }

    #[test]
    fn separate_sounds_are_noted_and_can_stop() {
        let dir = std::env::temp_dir().join(format!("echo-ring-apart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = SettingsApp::new(&eframe::CreationContext::_new_kittest(egui::Context::default()));
        app.path = dir.join("config.toml");
        app.cfg.sounds = ["a", "b"].map(|id| SoundEntry { id: id.into(), ..Default::default() }).to_vec();
        let one = MyShare { id: "1".into(), delete_token: "t".into(), name: "a".into(), public: true, locked: false, link: String::new(), sounds: vec!["a".into()], expires: now_ms() + 90_000_000 };
        let go_on = Arc::new(AtomicBool::new(true));
        app.publishing = Some((0, 2, go_on.clone()));
        app.share_job = 5;
        app.share = Some(Share::Link(Step::Busy("")));
        app.published_one(5, one.clone());
        assert!(go_on.load(Ordering::Relaxed) && load_shares(&dir).len() == 1);
        // One made it, one did not: that one stays ticked.
        app.link_finished(5, Finished::Apart { online: vec![one.clone()], left: vec!["b".into()], problem: Some("why".into()) });
        assert!(matches!(&app.share, Some(Share::Done(t, false, None)) if t.contains("why")));
        assert_eq!(app.ticked(), ["b"]);
        // Cancelled: the others are not sent, and what is online is still noted until it is deleted.
        app.publishing = Some((0, 2, go_on.clone()));
        app.share = None;
        app.published_one(6, MyShare { id: "2".into(), ..one });
        assert!(!go_on.load(Ordering::Relaxed) && load_shares(&dir).len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn own_shares_are_kept_until_they_expire() {
        let dir = std::env::temp_dir().join(format!("echo-ring-shares-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load_shares(&dir).is_empty());
        let s = |id: &str, expires| MyShare { id: id.into(), delete_token: "t".into(), name: "\"é\"".into(), public: false, locked: true, link: "https://x/s/1#k".into(), sounds: vec!["a".into(), "b".into()], expires };
        save_shares(&dir, &[s("a", now_ms() + 90_000_000), s("b", now_ms() - 1)]).unwrap();
        let left = load_shares(&dir);
        assert_eq!(left.len(), 1);
        assert!(left[0] == s("a", left[0].expires));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Against the real service code running on this PC:
    /// ECHO_RING_SHARE_SERVER=http://127.0.0.1:8787 cargo test --bin EchoRing real_service -- --ignored --nocapture
    #[test]
    #[ignore = "needs the sharing service running on this PC"]
    fn real_service() {
        let server = shareclient::server().expect("ECHO_RING_SHARE_SERVER");
        let board: Vec<u8> = (0..19_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        for (data, password) in [(&board[..], None), (&board[..70_000], Some("caf\u{e9} 1"))] {
            let key = share::new_link_key().unwrap();
            let sealed = share::seal(data, &key, password).unwrap();
            let t = Instant::now();
            let p = shareclient::upload(&server, &sealed, 1).ok().expect("upload");
            let up = t.elapsed();
            let left = p.expires.saturating_sub(now_ms());
            assert!((85_000_000..=86_500_000).contains(&left), "{left}");
            // The form that the button on the link page opens.
            let url = share::Link { id: p.id.clone(), key }.url(&server.url());
            let clicked = url.replace(&format!("{}/s/", server.url()), "echoring://s/").replace('#', "/");
            let link = share::Link::parse(&clicked).unwrap();
            let t = Instant::now();
            let got = shareclient::download(&server, &link.id).unwrap();
            println!("{} bytes: up {up:?}, down {:?}", got.len(), t.elapsed());
            assert_eq!(share::needs_password(&got).unwrap(), password.is_some());
            assert!(share::open(&got, &link.key, password).unwrap() == data);
            assert_eq!(shareclient::delete(&server, &p.id, &"0".repeat(72)), Err(NetError::Refused));
            assert_eq!(shareclient::delete(&server, &p.id, &p.delete_token), Ok(()));
            assert_eq!(shareclient::download(&server, &p.id), Err(NetError::Gone));
        }
    }

    /// Registers EXE for `echoring://` links, as the app does when it starts.
    #[test]
    #[ignore = "writes to the registry"]
    fn register_exe() {
        echo_ring::autostart::register_links(Path::new(&std::env::var("EXE").unwrap())).unwrap();
    }

    /// Deletes the links that `make_test_links` made.
    #[test]
    #[ignore = "uses the sharing service"]
    fn delete_test_links() {
        let server = shareclient::server().unwrap();
        for l in std::fs::read_to_string(std::env::var("LINKS").unwrap() + ".tokens").unwrap().lines() {
            let (id, token) = l.split_once(' ').unwrap();
            assert_eq!(shareclient::delete(&server, id, token), Ok(()));
            assert_eq!(shareclient::download(&server, id), Err(NetError::Gone));
        }
    }

    /// Puts a board with one made-up sound on the service twice (the second with the password
    /// "bcd") and writes the links to the file LINKS, to try the windows by hand.
    #[test]
    #[ignore = "uses the sharing service"]
    fn make_test_links() {
        let server = shareclient::server().unwrap();
        // One second of a quiet tone.
        let pcm: Vec<u8> = (0..48_000).flat_map(|i| (((i as f32 * 0.0576).sin() * 3000.0) as i16).to_le_bytes()).collect();
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data".to_vec();
        wav[4..8].copy_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(&pcm);
        let file = std::env::temp_dir().join(format!("echo-ring-test-tone-{}.wav", std::process::id()));
        std::fs::write(&file, wav).unwrap();
        let mut cfg = Config::default();
        cfg.sounds = vec![SoundEntry { id: "tone".into(), path: file.display().to_string(), name: Some("Test tone".into()), ..Default::default() }];
        let choice = echo_ring::board::ExportChoice { name: "Test board", sound_ids: vec!["tone".into()], pages: Vec::new() };
        let (_, board) = echo_ring::board::export_bytes(&cfg, &choice, |p| PathBuf::from(p)).unwrap();
        let _ = std::fs::remove_file(&file);
        let mut tokens = String::new();
        let links = [None, Some("bcd")].map(|password| {
            let key = share::new_link_key().unwrap();
            let p = shareclient::upload(&server, &share::seal(&board, &key, password).unwrap(), 1).ok().unwrap();
            tokens += &format!("{} {}\n", p.id, p.delete_token);
            share::Link { id: p.id, key }.url("echoring:").replace("echoring:/s/", "echoring://s/").replace('#', "/")
        });
        std::fs::write(std::env::var("LINKS").unwrap() + ".tokens", tokens).unwrap();
        std::fs::write(std::env::var("LINKS").unwrap(), links.join("\n")).unwrap();
    }

    #[test]
    fn boards_with_too_long_sounds_are_not_shown() {
        let board = |secs: usize| {
            let size = (secs * 8000) as u32; // 8 kHz, 8 bit, mono
            let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data".to_vec();
            wav[4..8].copy_from_slice(&(36 + size).to_le_bytes());
            wav.extend(size.to_le_bytes());
            wav.resize(44 + size as usize, 128);
            let file = std::env::temp_dir().join(format!("echo-ring-board-{}-{secs}.wav", std::process::id()));
            std::fs::write(&file, wav).unwrap();
            let mut cfg = Config::default();
            cfg.sounds = vec![SoundEntry { id: "a".into(), path: file.display().to_string(), name: Some("A".into()), ..Default::default() }];
            let choice = echo_ring::board::ExportChoice { name: "Test", sound_ids: vec!["a".into()], pages: Vec::new() };
            let b = echo_ring::board::export_bytes(&cfg, &choice, |p| PathBuf::from(p)).unwrap().1;
            let _ = std::fs::remove_file(&file);
            b
        };
        let key = share::new_link_key().unwrap();
        for (secs, fine) in [(2, true), (901, false)] {
            let b = board(secs);
            assert_eq!(checked(echo_ring::board::read_bytes(&b), "").is_ok(), fine);
            let Finished::Opened(got) = open_sealed(Arc::new(share::seal(&b, &key, None).unwrap()), key, None) else { panic!() };
            assert_eq!(got.is_ok(), fine);
        }
    }

    #[test]
    fn sealed_boards_open_or_say_why() {
        let key = share::new_link_key().unwrap();
        let junk = |p| Arc::new(share::seal(b"not a board", &key, p).unwrap());
        assert!(matches!(open_sealed(junk(None), key, None), Finished::Opened(Err(_))));
        assert!(matches!(open_sealed(junk(Some("a")), key, None), Finished::Locked(..)));
        assert!(matches!(open_sealed(junk(Some("a")), key, Some("b")), Finished::WrongPassword(..)));
        assert!(matches!(open_sealed(junk(Some("a")), key, Some("a")), Finished::Opened(Err(_))));
        assert!(matches!(open_sealed(junk(None), [0; 16], None), Finished::Opened(Err(_))));
    }
}
