//! Sounds that other people published: the Browse page, and what a published board becomes here.
//! Connects only while the page is used, on a worker thread. Whatever comes in is from a stranger.

use super::*;
use echo_ring::publish::{self, Listed, Page, Sort};
use echo_ring::shareclient::{self, NetError};
use echo_ring::{board, untrusted};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Browse {
    query: String,
    /// When the text last changed: the search starts after a short pause.
    typed_at: Option<Instant>,
    items: Vec<Listed>,
    next: Option<u64>,
    /// Number of the last request; older answers are dropped.
    job: u64,
    busy: bool,
    asked: bool,
    problem: Option<String>,
    /// Collections, or sounds on their own.
    collections: bool,
    sort: Sort,
    /// The service does not count votes and downloads.
    plain: bool,
    /// The sound being fetched, to listen to it or to add it.
    fetching: Option<(String, bool)>,
    /// The last sound that was fetched, so that Listen then Add gets it only once.
    got: Option<(String, Arc<board::Board>)>,
    added: HashSet<String>,
}

/// Tell the service that this item was added, without waiting for it.
pub(super) fn count_download(id: String) {
    if let Some(server) = shareclient::server() {
        std::thread::spawn(move || shareclient::downloaded(&server, &id));
    }
}

impl Browse {
    pub(super) fn set_votes(&mut self, id: &str, n: u32) {
        self.items.iter_mut().filter(|x| x.key() == id).for_each(|x| x.votes = Some(n));
    }
}

/// What was clicked in the list.
enum Click {
    Vote(String),
    Open(String),
    Listen(String),
    Add(String),
    Report(String, String),
}

fn sort_name(s: Sort) -> &'static str {
    match s {
        Sort::Downloads => tr("Most downloaded"),
        Sort::Votes => tr("Most upvoted"),
        Sort::New => tr("Newest"),
    }
}

fn downloads_text(n: u32) -> String {
    if n == 1 { tr("1 download").to_string() } else { tr("{} downloads").replace("{}", &n.to_string()) }
}

/// The published sound being listened to: its row in the window of a collection or its id in the
/// list, and when it ends.
pub(super) struct Listening {
    pub what: String,
    pub job: u64,
    pub until: Option<Instant>,
}

/// Open a published board: unpack and decode all of it, or refuse all of it.
pub(super) fn read_public(bytes: &[u8]) -> Result<board::Board, String> {
    let bad = || tr("These sounds are damaged or unsafe, so Echo Ring did not open them.").to_string();
    let pack = publish::unpack(bytes).ok_or_else(bad)?;
    untrusted::check_board(pack.sounds.iter().map(|(s, f)| (s.ext.as_str(), &f[..]))).map_err(|_| bad())?;
    let mut out = board::Board { manifest: board::Manifest { name: pack.name, ..Default::default() }, files: HashMap::new() };
    for (i, (s, file)) in pack.sounds.into_iter().enumerate() {
        // Our own file names; no keys, tags, pages or effects can come along.
        let path = format!("sounds/{}", s.file_name(i));
        out.manifest.sounds.push(SoundEntry {
            id: format!("s{i}"),
            path: path.clone(),
            volume: s.volume.unwrap_or(1.0),
            trim_start_ms: s.trim_start_ms.unwrap_or(0),
            trim_end_ms: s.trim_end_ms.unwrap_or(0),
            icon: s.icon,
            name: Some(s.name),
            ..Default::default()
        });
        out.files.insert(path, file);
    }
    Ok(out)
}

/// Make the file that is published: names, icons, volumes, and the audio as it is heard.
pub(super) fn make_public(cfg: &Config, name: &str, ids: &[String], resolve: impl Fn(&str) -> PathBuf) -> Result<Vec<u8>, String> {
    let mut sounds = Vec::new();
    let mut size = 0;
    for e in ids.iter().filter_map(|id| cfg.sound(id)) {
        let (ext, file) = untrusted::for_publishing(&resolve(&e.path), e).map_err(|err| format!("{}: {err}", e.label()))?;
        size += file.len();
        if size > publish::MAX_PACK {
            return Err(links::net_text(NetError::TooLarge));
        }
        let mut s = publish::Sound::new(&publish::tidy(e.label(), 80), ext);
        s.icon = e.icon.clone().filter(|i| publish::tidy(i, 40) == *i);
        s.volume = Some(e.volume.clamp(0.0, 2.0));
        sounds.push((s, file));
    }
    publish::pack(&publish::tidy(name, 60), sounds).ok_or_else(|| links::net_text(NetError::NotAccepted))
}

/// Never louder than a normal sound, whatever the file holds.
fn listen_gain(s: &Sound, volume: f32) -> f32 {
    let loud = (s.samples.iter().map(|v| (v * v) as f64).sum::<f64>() / s.samples.len().max(1) as f64).sqrt() as f32;
    volume.clamp(0.0, 1.0).min(0.12 / loud.max(0.001))
}

fn ago(at: u64) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    match now.saturating_sub(at) / 86_400_000 {
        0 => tr("today").to_string(),
        1 => tr("yesterday").to_string(),
        n => tr("{} days ago").replace("{}", &n.to_string()),
    }
}

impl SettingsApp {
    fn load_public(&mut self, ctx: &egui::Context, more: bool) {
        let Some(server) = shareclient::server() else { return };
        let b = &mut self.browse;
        b.job += 1;
        b.busy = true;
        b.asked = true;
        b.typed_at = None;
        b.problem = None;
        let path = publish::browse_path(&b.query, !b.collections, b.sort, if more { b.next } else { None });
        let (tx, ctx, job) = (self.share_tx.clone(), ctx.clone(), b.job);
        std::thread::spawn(move || {
            let page = shareclient::browse(&server, &path).and_then(|j| publish::read_page(&j).ok_or(NetError::Broken));
            let _ = tx.send(ShareMsg::Browsed(job, more, page));
            ctx.request_repaint();
        });
    }

    pub(super) fn browsed(&mut self, job: u64, more: bool, page: Result<Page, NetError>) {
        let b = &mut self.browse;
        if job != b.job {
            return;
        }
        b.busy = false;
        match page {
            Ok(p) => {
                if !more {
                    b.items.clear();
                }
                if !p.items.is_empty() {
                    b.plain = p.items.iter().all(|x| x.votes.is_none());
                }
                // Older services send both kinds.
                b.items.extend(p.items.into_iter().filter(|x| x.is_sound() != b.collections));
                b.next = p.next;
            }
            Err(e) => b.problem = Some(links::net_text(e)),
        }
    }

    pub(super) fn browse_tab(&mut self, ui: &mut egui::Ui) {
        let c = pal();
        let ctx = ui.ctx().clone();
        if !self.browse.asked {
            self.load_public(&ctx, false);
        }
        Self::page_header(ui, "Browse public", "Published by other people who use Echo Ring. Every file is checked, but nobody checks what the sounds say.");
        let mut search = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (collections, label) in [(false, tr("Sounds")), (true, tr("Collections"))] {
                let on = self.browse.collections == collections;
                let text = RichText::new(label).font(semibold(15.0)).color(if on { Color32::WHITE } else { c.ink });
                if ui.add(egui::Button::selectable(on, text).fill(if on { c.accent } else { c.card }).corner_radius(10.0).min_size(egui::vec2(130.0, 38.0))).clicked() && !on {
                    self.browse.collections = collections;
                    self.browse.items.clear();
                    self.browse.next = None;
                    self.stop_listening();
                    search = true;
                }
            }
            if !self.browse.plain {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    let before = self.browse.sort;
                    egui::ComboBox::from_id_salt("browse-sort").width(180.0).selected_text(sort_name(before)).show_ui(ui, |ui| {
                        for s in [Sort::Downloads, Sort::Votes, Sort::New] {
                            ui.selectable_value(&mut self.browse.sort, s, sort_name(s));
                        }
                    });
                    search |= self.browse.sort != before;
                    ui.label(RichText::new(tr("Sort by")).size(13.0).color(c.soft));
                });
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let hint = if self.browse.collections { tr("Search collections, or the sounds in them") } else { tr("Search public sounds") };
            let r = ui.add(egui::TextEdit::singleline(&mut self.browse.query).hint_text(hint).char_limit(60).desired_width((ui.available_width() - 160.0).min(520.0)).margin(egui::Margin::symmetric(12, 9)));
            if r.changed() {
                self.browse.typed_at = Some(Instant::now());
            }
            search |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            search |= ui.add(egui::Button::new(RichText::new(tr("Refresh")).size(14.0)).min_size(egui::vec2(90.0, 36.0))).clicked();
            if self.browse.busy {
                ui.add(egui::Spinner::new().size(20.0).color(c.accent));
            }
        });
        if let Some(t) = self.browse.typed_at {
            match Duration::from_millis(600).checked_sub(t.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => search = true,
            }
        }
        if search {
            self.load_public(&ctx, false);
        }
        ui.add_space(10.0);
        if let Some(p) = &self.browse.problem {
            ui.add(egui::Label::new(RichText::new(p).size(14.5).color(c.danger)).wrap());
            ui.add_space(8.0);
        } else if self.browse.items.is_empty() && !self.browse.busy && self.browse.next.is_none() {
            let text = match (self.browse.query.trim().is_empty(), self.browse.collections) {
                (true, false) => tr("No public sounds yet. To be the first, tick a sound in All sounds, then click Publish."),
                (true, true) => tr("No collections yet. To be the first, tick several sounds in All sounds, then click Publish."),
                (false, false) => tr("No public sounds match this search."),
                (false, true) => tr("No collections match this search."),
            };
            ui.add(egui::Label::new(RichText::new(text).size(14.5).color(c.soft)).wrap());
        }
        if let Some(until) = self.listening.as_ref().and_then(|l| l.until) {
            match until.checked_duration_since(Instant::now()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.listening = None,
            }
        }
        let mut click = None;
        let mut more = false;
        egui::ScrollArea::vertical().id_salt(("browse", self.browse.collections)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let items = std::mem::take(&mut self.browse.items);
            for x in &items {
                let done = if x.is_sound() { self.sound_row(ui, x) } else { self.collection_row(ui, x) };
                click = click.take().or(done);
            }
            self.browse.items = items;
            if self.browse.next.is_some() && !self.browse.busy {
                more = ui.add(egui::Button::new(RichText::new(tr("Show more")).size(14.0)).min_size(egui::vec2(120.0, 36.0))).clicked();
            }
        });
        if more {
            self.load_public(&ctx, true);
        }
        match click {
            Some(Click::Vote(id)) => self.vote(&ctx, id),
            Some(Click::Open(id)) => {
                self.stop_listening();
                self.fetch_public(&ctx, id);
            }
            Some(Click::Listen(id)) => {
                if self.listening.as_ref().is_some_and(|l| l.what == id) {
                    self.stop_listening();
                } else {
                    self.fetch_sound(&ctx, id, false);
                }
            }
            Some(Click::Add(id)) => self.fetch_sound(&ctx, id, true),
            Some(Click::Report(id, name)) => {
                self.stop_listening();
                self.share = Some(Share::Link(links::Step::Report { id, private: false, name, text: String::new() }));
            }
            None => {}
        }
    }

    /// The picture of a sound from someone else, or a note if it has none that this version knows.
    pub(super) fn shared_picture(&mut self, ui: &egui::Ui, icon: Option<&str>, at: egui::Rect) {
        let known = icon.filter(|i| !i.trim().is_empty() && (!echo_ring::iconpack::is_pack_id(i) || echo_ring::iconpack::get(i).is_some()));
        if let Some(t) = known.and_then(|i| self.icon_texture(ui.ctx(), i)) {
            ui.painter().image(t, at, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            return;
        }
        let (c, p, r) = (pal(), ui.painter(), at.width() / 2.0);
        let v = |x: f32, y: f32| at.center() + egui::vec2(x, y) * r;
        p.circle_filled(at.center(), r * 0.92, c.ctl);
        let line = egui::Stroke::new(r * 0.13, c.soft);
        p.circle_filled(v(-0.14, 0.36), r * 0.2, c.soft);
        p.line_segment([v(0.03, 0.36), v(0.03, -0.5)], line);
        p.line_segment([v(0.03, -0.46), v(0.36, -0.14)], line);
    }

    fn sound_row(&mut self, ui: &mut egui::Ui, x: &Listed) -> Option<Click> {
        let c = pal();
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 6.0, 62.0), egui::Sense::hover());
        if !ui.is_rect_visible(r) {
            return None;
        }
        let key = x.key();
        let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(&key).max_rect(r));
        let mut click = None;
        ui.painter().rect(r, 12.0, if resp.contains_pointer() { c.hover } else { c.card }, egui::Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
        let mut left = r.left() + 14.0;
        if let Some(n) = x.votes {
            if self.vote_button(ui, egui::Rect::from_min_size(egui::pos2(r.left() + 8.0, r.top() + 8.0), egui::vec2(48.0, 46.0)), &key, n) {
                click = Some(Click::Vote(key.clone()));
            }
            left += 54.0;
        }
        self.shared_picture(ui, x.icon.as_deref(), egui::Rect::from_center_size(egui::pos2(left + 16.0, r.center().y), egui::vec2(32.0, 32.0)));
        // From the right: report, add, listen.
        let place = |right: f32, w: f32| egui::Rect::from_min_max(egui::pos2(r.right() - right - w, r.center().y - 17.0), egui::pos2(r.right() - right, r.center().y + 17.0));
        let flag = ui.put(place(8.0, 34.0), egui::Button::new("").frame(false)).on_hover_text(tr("Report or claim copyright..."));
        flag.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Report or claim copyright...")));
        let (at, s) = (flag.rect.center(), egui::Stroke::new(1.5, if flag.hovered() || flag.has_focus() { c.danger } else { c.soft }));
        ui.painter().line_segment([at + egui::vec2(-5.0, -7.0), at + egui::vec2(-5.0, 8.0)], s);
        ui.painter().rect_stroke(egui::Rect::from_min_max(at + egui::vec2(-5.0, -7.0), at + egui::vec2(6.0, 1.0)), 0.0, s, egui::StrokeKind::Middle);
        if flag.clicked() {
            click = Some(Click::Report(key.clone(), x.name.clone()));
        }
        let fetching = self.browse.fetching.as_ref().filter(|f| f.0 == key).map(|f| f.1);
        let add = place(48.0, 92.0);
        if self.browse.added.contains(&key) {
            ui.painter().text(add.center(), egui::Align2::CENTER_CENTER, tr("Added"), semibold(14.0), c.ok);
        } else if fetching == Some(true) {
            ui.put(add, egui::Spinner::new().size(18.0).color(c.accent));
        } else if ui.put(add, egui::Button::new(RichText::new(tr("Add")).font(semibold(14.0)).color(Color32::WHITE)).fill(c.accent).stroke(egui::Stroke::NONE)).on_hover_text(tr("Add it to the sounds on this PC")).clicked() {
            click = Some(Click::Add(key.clone()));
        }
        let play = place(148.0, 92.0);
        let on = self.listening.as_ref().is_some_and(|l| l.what == key);
        if fetching == Some(false) {
            ui.put(play, egui::Spinner::new().size(18.0).color(c.accent));
        } else if ui.put(play, egui::Button::new(RichText::new(if on { tr("Stop") } else { tr("Listen") }).size(14.0)).fill(c.bg)).on_hover_text(tr("You alone hear them when you listen here.")).clicked() {
            click = Some(Click::Listen(key.clone()));
        }
        let line = |top: f32| egui::Rect::from_min_max(egui::pos2(left + 46.0, r.top() + top), egui::pos2(play.left() - 10.0, r.top() + top + 20.0));
        paint_text(ui.painter(), line(11.0), &x.name, semibold(15.0), c.ink);
        let from = x.from.as_ref().map(|f| tr("From {}").replace("{}", f));
        let info = [x.downloads.map(downloads_text), Some(ago(x.at)), from].into_iter().flatten().collect::<Vec<_>>().join("  \u{00B7}  ");
        paint_text(ui.painter(), line(32.0), &info, egui::FontId::proportional(13.0), c.soft);
        click
    }

    fn collection_row(&mut self, ui: &mut egui::Ui, x: &Listed) -> Option<Click> {
        let c = pal();
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 6.0, 78.0), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {}", tr("Open"), x.name)));
        if !ui.is_rect_visible(r) {
            return None;
        }
        let on = resp.hovered() || resp.has_focus();
        ui.painter().rect(r, 12.0, if on { c.hover } else { c.card }, egui::Stroke::new(1.0, if on { c.edge } else { c.line }), egui::StrokeKind::Inside);
        let mut left = r.left() + 16.0;
        let mut vote = false;
        if let Some(n) = x.votes {
            vote = self.vote_button(ui, egui::Rect::from_min_size(egui::pos2(r.left() + 10.0, r.top() + 14.0), egui::vec2(48.0, 50.0)), &x.id, n);
            left += 56.0;
        }
        let line = |top: f32| egui::Rect::from_min_max(egui::pos2(left, r.top() + top), egui::pos2(r.right() - 124.0, r.top() + top + 20.0));
        paint_text(ui.painter(), line(9.0), &x.name, semibold(15.5), c.ink);
        // The first sounds, each with its picture, as far as there is room.
        let names = line(31.0);
        let mut at = names.left();
        for (i, name) in x.sounds.iter().enumerate() {
            let g = ui.painter().layout_no_wrap(name.clone(), egui::FontId::proportional(14.0), c.ink);
            let end = at + 24.0 + g.size().x;
            // The first one is always there, shortened if it has to be.
            if i > 0 && end > names.right() - 20.0 {
                paint_text(ui.painter(), names.with_min_x(at), "...", egui::FontId::proportional(14.0), c.soft);
                break;
            }
            self.shared_picture(ui, x.icons.get(i).and_then(|p| p.as_deref()), egui::Rect::from_center_size(egui::pos2(at + 9.0, names.center().y), egui::vec2(18.0, 18.0)));
            paint_text(ui.painter(), names.with_min_x(at + 24.0), name, egui::FontId::proportional(14.0), c.ink);
            at = end + 14.0;
            if i + 1 == x.sounds.len() && x.count as usize > x.sounds.len() && at < names.right() - 20.0 {
                paint_text(ui.painter(), names.with_min_x(at), "...", egui::FontId::proportional(14.0), c.soft);
            }
        }
        let info = [Some(sharing::sounds_text(x.count as usize)), x.downloads.map(downloads_text), Some(sharing::mb_text(x.size)), Some(ago(x.at))].into_iter().flatten().collect::<Vec<_>>().join("  \u{00B7}  ");
        paint_text(ui.painter(), line(52.0), &info, egui::FontId::proportional(13.0), c.soft);
        let b = egui::Rect::from_center_size(egui::pos2(r.right() - 62.0, r.center().y), egui::vec2(92.0, 36.0));
        ui.painter().rect(b, 9.0, if on { c.accent } else { c.bg }, egui::Stroke::new(1.0, if on { c.accent } else { c.edge }), egui::StrokeKind::Inside);
        ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, tr("Open"), semibold(14.0), if on { Color32::WHITE } else { c.ink });
        if vote {
            return Some(Click::Vote(x.id.clone()));
        }
        resp.clicked().then(|| Click::Open(x.id.clone()))
    }

    /// Get one sound of the list and check it, then play it here or add it.
    fn fetch_sound(&mut self, ctx: &egui::Context, id: String, add: bool) {
        if self.browse.got.as_ref().is_some_and(|g| g.0 == id) {
            return self.use_sound(ctx, &id, add);
        }
        let Some(server) = shareclient::server() else { return };
        self.stop_listening();
        self.browse.problem = None;
        self.browse.fetching = Some((id.clone(), add));
        let (tx, ctx) = (self.share_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let board = shareclient::download_public(&server, &id).map_err(links::net_text).and_then(|b| read_public(&b));
            let _ = tx.send(ShareMsg::Single(id, add, board));
            ctx.request_repaint();
        });
    }

    pub(super) fn single_ready(&mut self, ctx: &egui::Context, id: String, add: bool, board: Result<board::Board, String>) {
        // Something else was clicked since.
        if self.browse.fetching != Some((id.clone(), add)) {
            return;
        }
        self.browse.fetching = None;
        match board {
            // What was listed as one sound must be one sound.
            Ok(b) if b.manifest.sounds.len() == 1 => {
                self.browse.got = Some((id.clone(), Arc::new(b)));
                self.use_sound(ctx, &id, add);
            }
            Ok(_) => self.browse.problem = Some(links::net_text(NetError::Broken)),
            Err(e) => self.browse.problem = Some(e),
        }
    }

    fn use_sound(&mut self, ctx: &egui::Context, id: &str, add: bool) {
        let Some((_, board)) = self.browse.got.clone() else { return };
        let s = &board.manifest.sounds[0];
        if !add {
            if let (true, Some(f)) = (self.tab == Tab::Browse, board.files.get(&s.path)) {
                self.listen(ctx, id, s.path.rsplit('.').next().unwrap_or_default(), f, s.volume);
            }
            return;
        }
        match self.add_board(&board, false) {
            Ok(r) => {
                count_download(id.to_string());
                self.browse.added.insert(id.to_string());
                let text = if r.sounds_added > 0 { tr("{} is now in All sounds.") } else { tr("{} was already in All sounds.") };
                self.note(text.replace("{}", s.label()));
            }
            Err(e) => self.browse.problem = Some(format!("{}: {e}", tr("Cannot add"))),
        }
    }

    /// Play one sound of the open published board, in the headphones only; or stop it.
    pub(super) fn listen(&mut self, ctx: &egui::Context, what: &str, ext: &str, file: &[u8], volume: f32) {
        let again = self.listening.as_ref().is_some_and(|l| l.what == what);
        self.stop_listening();
        if again {
            return;
        }
        self.listen_job += 1;
        let job = self.listen_job;
        self.listening = Some(Listening { what: what.to_string(), job, until: None });
        let (tx, ctx, ext, file) = (self.share_tx.clone(), ctx.clone(), ext.to_string(), file.to_vec());
        std::thread::spawn(move || {
            let s = Sound::load_untrusted(&file, &ext, untrusted::MAX_SOUND_SECS).ok().map(|s| (listen_gain(&s, volume), Arc::new(s)));
            let _ = tx.send(ShareMsg::Listen(job, s));
            ctx.request_repaint();
        });
    }

    pub(super) fn listen_ready(&mut self, job: u64, sound: Option<(f32, Arc<Sound>)>) {
        let Some(l) = self.listening.as_mut().filter(|l| l.job == job) else { return };
        let Some((gain, s)) = sound else {
            self.listening = None;
            return;
        };
        l.until = Some(Instant::now() + Duration::from_secs_f32(s.duration_secs()));
        self.preview_sound(s, gain);
    }

    pub(super) fn stop_listening(&mut self) {
        if self.listening.take().is_some() {
            if let Some(e) = &self.preview {
                e.stop_all();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the server in use, with made-up tones that are deleted at the end (unless KEEP is set):
    /// `cargo test --bin EchoRing public_service -- --ignored`
    #[test]
    #[ignore]
    fn public_service() {
        let server = shareclient::server().unwrap();
        let dir = std::env::temp_dir().join(format!("echo-ring-pubsvc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let clip = echo_ring::replay::Clip { samples: (0..96_000).map(|i| (i as f32 * 0.04).sin() * 0.3 + ((i as u128 ^ now) % 97) as f32 * 1e-4).collect(), rate: 48_000 };
        std::fs::write(dir.join("t.mp3"), echo_ring::replay::encode_mp3(&clip, 192).unwrap()).unwrap();
        let mut cfg = Config::default();
        cfg.sounds = (0..3).map(|i| SoundEntry { id: format!("t{i}"), path: "t.mp3".into(), name: Some(format!("Test tone {}", i + 1)), volume: 0.5, trim_start_ms: i * 100, icon: (i < 2).then(|| "om:1F9EA".into()), ..Default::default() }).collect();
        let name = std::env::var("BOARD").unwrap_or("Echo Ring test tone".into());
        let ids: Vec<String> = cfg.sounds.iter().map(|s| s.id.clone()).collect();
        let pack = make_public(&cfg, &name, &ids, |p| dir.join(p)).unwrap();
        let posted = shareclient::publish(&server, &pack, 30).unwrap();
        // Everything until the delete returns instead of panicking, so the board never stays.
        let check = || -> Result<(), String> {
            let page = shareclient::browse(&server, &publish::browse_path(&name, false, Sort::New, None)).map_err(|e| format!("{e:?}"))?;
            let page = publish::read_page(&page).ok_or("list")?;
            page.items.iter().find(|x| x.id == posted.id && x.count == 3).ok_or("not in the list")?;
            // Votes and downloads, when the service has them.
            if page.items.iter().any(|x| x.votes.is_some()) {
                let code = echo_ring::share::vote_code(&echo_ring::share::new_vote_secret().map_err(|_| "secret")?, &posted.id).ok_or("code")?;
                let e = |e: NetError| format!("{e:?}");
                if shareclient::vote(&server, &posted.id, &code, true).map_err(e)? != 1 || shareclient::vote(&server, &posted.id, &code, true).map_err(e)? != 1 {
                    return Err("one vote".into());
                }
                let other = echo_ring::share::vote_code(&"ab".repeat(32), &posted.id).ok_or("code")?;
                if shareclient::vote(&server, &posted.id, &other, true) != Err(NetError::AlreadyVoted) {
                    return Err("two votes from one connection".into());
                }
                shareclient::downloaded(&server, &posted.id);
                let page = shareclient::browse(&server, &publish::browse_path(&name, false, Sort::Votes, None)).map_err(e)?;
                let page = publish::read_page(&page).ok_or("list")?;
                let x = page.items.iter().find(|x| x.id == posted.id).ok_or("not in the sorted list")?;
                if (x.votes, x.downloads, x.is_sound()) != (Some(1), Some(1), false) || shareclient::vote(&server, &posted.id, &code, false).map_err(e)? != 0 {
                    return Err("counts".into());
                }
            }
            // Its sounds one by one, when the service lists them.
            let page = shareclient::browse(&server, &publish::browse_path("Test tone", true, Sort::New, None)).map_err(|e| format!("{e:?}"))?;
            let page = publish::read_page(&page).ok_or("list")?;
            if let Some(x) = page.items.iter().find(|x| x.id == posted.id && x.n == Some(1)) {
                let e = |e: NetError| format!("{e:?}");
                if (x.name.as_str(), x.icon.as_deref(), x.from.as_deref()) != ("Test tone 2", Some("om:1F9EA"), Some(name.as_str())) {
                    return Err(format!("listed as {x:?}"));
                }
                let one = read_public(&shareclient::download_public(&server, &x.key()).map_err(e)?)?;
                if one.manifest.sounds.len() != 1 || one.manifest.sounds[0].label() != "Test tone 2" {
                    return Err("one sound".into());
                }
                let code = echo_ring::share::vote_code(&echo_ring::share::new_vote_secret().map_err(|_| "secret")?, &x.key()).ok_or("code")?;
                if shareclient::vote(&server, &x.key(), &code, true).map_err(e)? != 1 || shareclient::vote(&server, &x.key(), &code, false).map_err(e)? != 0 {
                    return Err("vote for one sound".into());
                }
            } else if std::env::var_os("EACH").is_some() {
                return Err("sounds of the collection are not listed".into());
            }
            let b = shareclient::download_public(&server, &posted.id).map_err(|e| format!("{e:?}"))?;
            (read_public(&b)?.manifest.sounds.len() == 3).then_some(()).ok_or("sounds".to_string())
        };
        let checked = check();
        let _ = std::fs::remove_dir_all(&dir);
        if std::env::var_os("KEEP").is_none() {
            shareclient::delete(&server, &posted.id, &posted.delete_token).unwrap();
            assert!(shareclient::download_public(&server, &posted.id).is_err());
        }
        checked.unwrap();
    }

    #[test]
    fn publish_and_open_again() {
        let dir = std::env::temp_dir().join(format!("echo-ring-public-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = echo_ring::replay::Clip { samples: (0..96_000).map(|i| (i as f32 * 0.03).sin() * 0.9).collect(), rate: 48_000 };
        let mut mp3 = b"ID3\x04\0\0\0\0\0\x06Secret".to_vec();
        mp3.extend(echo_ring::replay::encode_mp3(&clip, 192).unwrap());
        std::fs::write(dir.join("Private name.mp3"), mp3).unwrap();
        let mut cfg = Config::default();
        cfg.sounds = vec![SoundEntry {
            id: "a".into(),
            path: "Private name.mp3".into(),
            name: Some(" Été\u{202E} ".into()),
            icon: Some("📢".into()),
            hotkey: Some("Ctrl+Alt+Z".into()),
            tags: vec!["mytag".into()],
            volume: 1.5,
            ..Default::default()
        }];
        let b = make_public(&cfg, "My\nboard", &["a".into(), "gone".into()], |p| dir.join(p)).unwrap();
        for word in ["Secret", "Private name", "Ctrl+Alt", "mytag"] {
            assert!(!b.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
        }
        let got = read_public(&b).unwrap();
        assert_eq!(got.manifest.name, "Myboard");
        let s = &got.manifest.sounds[0];
        assert_eq!((s.label(), s.icon.as_deref(), s.volume, &s.hotkey, s.path.as_str()), ("Été", Some("📢"), 1.5, &None, "sounds/sound-001.mp3"));
        // Shaped like a pack, but the sound does not decode.
        let junk = publish::pack("x", vec![(publish::Sound::new("x", "mp3"), vec![0xFF; 5000])]).unwrap();
        assert!(read_public(&junk).is_err());
        assert!(read_public(b"ERBD").is_err());
        let loud = Sound::from_stereo("x", vec![1.0; 9600]);
        assert!(listen_gain(&loud, 2.0) <= 0.121);
        assert_eq!(listen_gain(&Sound::from_stereo("x", vec![0.01; 9600]), 2.0), 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
