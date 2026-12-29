//! Sharing from the library: tick sounds, then choose where they go. Everything that is shown
//! says whether it stays on this PC or is online, and for whom.

use super::links::{MyShare, Step};
use super::*;
use std::collections::HashSet;

/// Where sounds go to, or came from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Link,
    Public,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::File => tr("Stays on your PC"),
            Kind::Link => tr("Online, locked"),
            Kind::Public => tr("Online, open"),
        }
    }

    pub fn who(self) -> &'static str {
        match self {
            Kind::File => tr("You send the file yourself, by Discord or USB."),
            Kind::Link => tr("Only people who have the link."),
            Kind::Public => tr("Everyone who uses Echo Ring."),
        }
    }

    /// The colour of its text and icon, and the one behind them.
    pub fn colors(self) -> (Color32, Color32) {
        let c = Color32::from_rgb;
        match (self, dark()) {
            (Kind::File, true) => (c(195, 208, 220), c(42, 49, 59)),
            (Kind::Link, true) => (c(169, 182, 255), c(38, 45, 85)),
            (Kind::Public, true) => (c(255, 197, 103), c(70, 52, 26)),
            (Kind::File, false) => (c(56, 70, 86), c(228, 234, 241)),
            (Kind::Link, false) => (c(43, 63, 184), c(225, 230, 255)),
            (Kind::Public, false) => (c(116, 72, 0), c(255, 236, 203)),
        }
    }

    /// A screen, a padlock or a globe. `size`: about how wide.
    pub fn icon(self, p: &egui::Painter, at: egui::Pos2, size: f32, col: Color32) {
        let k = size / 18.0;
        let s = egui::Stroke::new((1.6 * k).max(1.2), col);
        let v = |x: f32, y: f32| at + egui::vec2(x, y) * k;
        match self {
            Kind::File => {
                p.rect_stroke(egui::Rect::from_min_max(v(-8.0, -7.0), v(8.0, 3.5)), 1.5 * k, s, egui::StrokeKind::Middle);
                p.line_segment([v(0.0, 3.5), v(0.0, 7.0)], s);
                p.line_segment([v(-4.0, 7.0), v(4.0, 7.0)], s);
            }
            Kind::Link => {
                p.rect_stroke(egui::Rect::from_min_max(v(-6.0, -1.0), v(6.0, 7.5)), 1.5 * k, s, egui::StrokeKind::Middle);
                let mut arc = vec![v(-3.5, -1.0)];
                arc.extend((0..=8).map(|i| {
                    let a = std::f32::consts::PI * (1.0 + i as f32 / 8.0);
                    v(3.5 * a.cos(), -4.5 + 3.5 * a.sin())
                }));
                arc.push(v(3.5, -1.0));
                p.line(arc, s);
            }
            Kind::Public => {
                p.circle_stroke(at, 7.5 * k, s);
                p.add(egui::epaint::EllipseShape::stroke(at, egui::vec2(3.4, 7.5) * k, s));
                p.line_segment([v(-7.5, 0.0), v(7.5, 0.0)], s);
            }
        }
    }
}

/// The first line of every sharing window: "Online, locked. Only people who have the link."
pub(super) fn kind_strip(ui: &mut egui::Ui, kind: Kind, text: &str) {
    let (ink, back) = kind.colors();
    egui::Frame::new().fill(back).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::hover());
            kind.icon(ui.painter(), egui::pos2(r.left() + 11.0, r.center().y), 20.0, ink);
            let mut job = egui::text::LayoutJob::default();
            job.append(&format!("{}. ", kind.tag()), 0.0, egui::TextFormat::simple(semibold(14.5), ink));
            job.append(text, 0.0, egui::TextFormat::simple(egui::FontId::proportional(14.5), pal().ink));
            ui.add(egui::Label::new(job).wrap());
        });
    });
}

pub(super) fn sounds_text(n: usize) -> String {
    if n == 1 { tr("1 sound").to_string() } else { tr("{} sounds").replace("{}", &n.to_string()) }
}

pub(super) fn mb_text(bytes: u64) -> String {
    tr("{} MB").replace("{}", &format!("{:.1}", (bytes as f32 / 1_048_576.0).max(if bytes > 0 { 0.1 } else { 0.0 })))
}

/// A tick box. `on`: None = some of them.
pub(super) fn paint_tick(p: &egui::Painter, at: egui::Pos2, on: Option<bool>, hot: bool) {
    let c = pal();
    let r = egui::Rect::from_center_size(at, egui::vec2(18.0, 18.0));
    if on == Some(false) {
        p.rect_stroke(r, 4.0, egui::Stroke::new(1.5, if hot { c.link } else { c.soft }), egui::StrokeKind::Inside);
        return;
    }
    p.rect_filled(r, 4.0, c.accent);
    let s = egui::Stroke::new(2.0, Color32::WHITE);
    if on.is_none() {
        p.line_segment([at + egui::vec2(-4.5, 0.0), at + egui::vec2(4.5, 0.0)], s);
    } else {
        p.line(vec![at + egui::vec2(-4.5, 0.2), at + egui::vec2(-1.2, 3.6), at + egui::vec2(4.8, -3.6)], s);
    }
}

/// The ticked sounds of the library.
#[derive(Default)]
pub(super) struct Ticks {
    pub ids: HashSet<String>,
    /// The last one that was clicked: with Shift, everything between the two.
    last: Option<String>,
    /// The bar is open even with nothing ticked, after a click on Share.
    pub open: bool,
}

impl Ticks {
    pub fn click(&mut self, id: &str, list: &[String], shift: bool) {
        let on = !self.ids.contains(id);
        let at = |x: &str| list.iter().position(|i| i == x);
        let range = match (shift, self.last.as_deref().and_then(at), at(id)) {
            (true, Some(a), Some(b)) => &list[a.min(b)..=a.max(b)],
            _ => std::slice::from_ref(at(id).map(|i| &list[i]).unwrap_or(&list[0])),
        };
        for x in range {
            if on {
                self.ids.insert(x.clone());
            } else {
                self.ids.remove(x);
            }
        }
        self.last = Some(id.to_string());
    }

    /// Of this list: all, none, or None for some.
    pub fn of(&self, list: &[String]) -> Option<bool> {
        match list.iter().filter(|i| self.ids.contains(*i)).count() {
            0 => Some(false),
            n if n == list.len() => Some(true),
            _ => None,
        }
    }

    pub fn all(&mut self, list: &[String]) {
        if self.of(list) == Some(true) {
            list.iter().for_each(|i| _ = self.ids.remove(i));
        } else {
            self.ids.extend(list.iter().cloned());
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl SettingsApp {
    /// Your own shares that still work.
    pub(super) fn online(&self, kind: Kind) -> impl Iterator<Item = &MyShare> {
        let now = links::now_ms();
        self.shares.iter().filter(move |s| s.public == (kind == Kind::Public) && s.expires > now)
    }

    pub(super) fn is_online(&self, id: &str, kind: Kind) -> bool {
        self.online(kind).any(|s| s.sounds.iter().any(|x| x == id))
    }

    /// The ticked sounds, in the order of the library.
    pub(super) fn ticked(&self) -> Vec<String> {
        self.cfg.sounds.iter().filter(|s| self.ticks.ids.contains(&s.id)).map(|s| s.id.clone()).collect()
    }

    /// How many sounds a choice holds, and the size of their files.
    pub(super) fn measure(&self, ids: &[String], pages: &[bool]) -> (usize, u64) {
        let choice = echo_ring::board::ExportChoice { name: "", sound_ids: ids.to_vec(), pages: links::ticked_pages(pages) };
        let all = echo_ring::board::sounds_in(&self.cfg, &choice);
        let bytes = all.iter().filter_map(|id| self.cfg.sound(id)).map(|s| std::fs::metadata(self.resolve(&s.path)).map_or(0, |m| m.len())).sum();
        (all.len(), bytes)
    }

    fn share_ticked(&mut self, kind: Kind) {
        let ids = self.ticked();
        let name = match &ids[..] {
            [] => return,
            [one] => self.cfg.sound(one).map(|s| s.label().to_string()).unwrap_or_default(),
            _ => match &self.sound_filter {
                SoundFilter::Tag(t) => t.clone(),
                _ => tr("My sounds").to_string(),
            },
        };
        self.share = Some(Share::Link(Step::new(kind, name, self.measure(&ids, &[]), ids, Vec::new())));
    }

    /// The Wheel page's own way: this page, and others if they are ticked in the window.
    pub(super) fn share_page(&mut self, p: usize) {
        let pages: Vec<bool> = (0..self.cfg.wheel.pages.len()).map(|i| i == p).collect();
        let kind = if echo_ring::shareclient::server().is_some() { Kind::Link } else { Kind::File };
        self.share = Some(Share::Link(Step::new(kind, self.page_name(p), self.measure(&[], &pages), Vec::new(), pages)));
    }

    /// Under the list: what is ticked, and the three places it can go.
    pub(super) fn share_bar(&mut self, ui: &mut egui::Ui) {
        let c = pal();
        let n = self.ticked().len();
        let online = echo_ring::shareclient::server().is_some();
        let mut go = None;
        egui::Frame::new().fill(c.side).stroke(egui::Stroke::new(1.0, c.link)).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let text = match n {
                    0 => tr("Tick the sounds to share").to_string(),
                    1 => tr("1 sound selected").to_string(),
                    n => tr("{} sounds selected").replace("{}", &n.to_string()),
                };
                ui.label(RichText::new(text).font(semibold(14.5)).color(c.ink));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(if n > 0 { tr("Clear") } else { tr("Close") }).size(13.5).color(c.link)).frame(false)).clicked() {
                        self.ticks.clear();
                    }
                });
            });
            ui.add_space(2.0);
            let kinds: &[(Kind, &str)] = &[(Kind::File, "Save as file"), (Kind::Link, "Private link"), (Kind::Public, "Publish")];
            let kinds = if online { kinds } else { &kinds[..1] };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let w = (ui.available_width() - 8.0 * (kinds.len() - 1) as f32) / kinds.len() as f32;
                for (kind, label) in kinds {
                    if place_button(ui, w, *kind, tr(label), n > 0).on_hover_text(kind.who()).clicked() {
                        go = Some(*kind);
                    }
                }
            });
        });
        if let Some(k) = go {
            self.share_ticked(k);
        }
    }

    /// My private links, or My public sounds: what is online, with Copy link and Take offline.
    pub(super) fn online_cards(&mut self, ui: &mut egui::Ui, kind: Kind) {
        let c = pal();
        let list: Vec<MyShare> = self.online(kind).cloned().collect();
        if list.is_empty() {
            ui.add_space(10.0);
            let text = if kind == Kind::Public { tr("You have published nothing. Tick sounds in All sounds, then click Publish.") } else { tr("You have no private links. Tick sounds in All sounds, then click Private link.") };
            ui.add(egui::Label::new(RichText::new(text).size(14.5).color(c.soft)).wrap());
            return;
        }
        ui.add_space(6.0);
        // Many shares: they scroll, and the sounds under them stay in view.
        egui::ScrollArea::vertical().id_salt("online-cards").max_height((ui.available_height() * 0.45).max(110.0)).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for s in &list {
                let w = ui.available_width() - 8.0;
                let low = w < 440.0;
                let (r, _) = ui.allocate_exact_size(egui::vec2(w, if low { 90.0 } else { 54.0 }), egui::Sense::hover());
                ui.painter().rect_filled(r, 10.0, c.card);
                let (ink, _) = kind.colors();
                kind.icon(ui.painter(), egui::pos2(r.left() + 24.0, r.top() + 27.0), 20.0, ink);
                // The buttons, from the right.
                let y = if low { r.top() + 68.0 } else { r.center().y };
                let width = |ui: &egui::Ui, t: &str| ui.painter().layout_no_wrap(t.to_string(), egui::FontId::proportional(13.5), c.ink).size().x + 32.0;
                let mut right = r.right() - 10.0;
                let mut button = |ui: &mut egui::Ui, text: &str, col: Color32| {
                    let b = egui::Rect::from_min_max(egui::pos2(right - width(ui, text), y - 15.0), egui::pos2(right, y + 15.0));
                    right = b.left() - 8.0;
                    ui.put(b, egui::Button::new(RichText::new(text).size(13.5).color(col)))
                };
                if button(ui, tr("Take offline"), c.danger).on_hover_text(tr("Your sounds stay on this PC")).clicked() {
                    self.offline = Some(s.clone());
                }
                if !s.link.is_empty() && button(ui, tr("Copy link"), c.ink).clicked() {
                    ui.ctx().copy_text(s.link.clone());
                    self.note(tr("Link to {} copied").replace("{}", &s.name));
                }
                let end = if low { r.right() - 10.0 } else { right };
                let line = |top: f32| egui::Rect::from_min_max(egui::pos2(r.left() + 46.0, r.top() + top), egui::pos2(end, r.top() + top + 20.0));
                paint_text(ui.painter(), line(8.0), &s.name, semibold(14.5), c.ink);
                let mut info = links::time_left(s.expires);
                if !s.sounds.is_empty() {
                    info = format!("{}, {info}", sounds_text(s.sounds.len()));
                }
                if s.locked {
                    info += &format!(", {}", tr("with a password"));
                }
                paint_text(ui.painter(), line(28.0), &info, egui::FontId::proportional(13.0), c.soft);
            }
        });
        ui.add_space(4.0);
    }

    /// Before something goes offline.
    pub(super) fn offline_ui(&mut self, ctx: &egui::Context) {
        let Some(s) = self.offline.clone() else { return };
        let title = tr("Take \"{}\" offline?").replace("{}", &ellipsize(&s.name, 40));
        let text = if s.public { tr("Nobody can find or open it any more. People who already added the sounds keep them. Your own sounds stay on this PC.") } else { tr("The link stops working at once. People who already added the sounds keep them. Your own sounds stay on this PC.") };
        let Some(yes) = confirm(ctx, "take-offline", &title, text, tr("Take offline"), true) else { return };
        self.offline = None;
        if yes {
            self.delete_link(ctx, s);
        }
    }

    /// Add sounds: from this PC, or from other people.
    pub(super) fn add_menu(&mut self, ui: &mut egui::Ui) {
        let mut rows = vec![(Kind::File, "Audio files", "MP3, WAV, OGG and more, or drop them on this window"), (Kind::File, "Echo Ring file", "A friend sent you an .echoring file")];
        if echo_ring::shareclient::server().is_some() {
            rows.push((Kind::Link, "Private link", "A friend sent you a link"));
            rows.push((Kind::Public, "Public sounds", "Published by people who use Echo Ring"));
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, (kind, name, sub)) in rows.into_iter().enumerate() {
            let c = pal();
            let (r, resp) = ui.allocate_exact_size(egui::vec2(390.0, 52.0), egui::Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr(name)));
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(r, 8.0, c.hover);
            }
            kind.icon(ui.painter(), egui::pos2(r.left() + 24.0, r.center().y), 20.0, kind.colors().0);
            let line = |top: f32| egui::Rect::from_min_max(egui::pos2(r.left() + 48.0, r.top() + top), egui::pos2(r.right() - 8.0, r.top() + top + 20.0));
            paint_text(ui.painter(), line(7.0), tr(name), semibold(14.5), c.ink);
            paint_text(ui.painter(), line(26.0), tr(sub), egui::FontId::proportional(13.0), c.soft);
            if !resp.clicked() {
                continue;
            }
            ui.close();
            match i {
                0 => self.pick_files(),
                1 => {
                    let tx = self.share_tx.clone();
                    std::thread::spawn(move || {
                        if let Some(p) = board_file_dialog(false, "") {
                            let _ = tx.send(ShareMsg::ImportFrom(p));
                        }
                    });
                }
                2 => self.share = Some(Share::Link(Step::Open { text: String::new(), problem: None })),
                _ => self.tab = Tab::Browse,
            }
        }
    }

    /// "Private link" and "Public" on a line of the library. Returns where the next thing goes,
    /// and the list to show after a click.
    pub(super) fn online_badges(&self, ui: &mut egui::Ui, id: &str, row: egui::Rect, mut right: f32, room: &mut f32) -> (f32, Option<Kind>) {
        let mut hit = None;
        for (kind, name) in [(Kind::Public, "Public"), (Kind::Link, "Private link")] {
            if !self.is_online(id, kind) {
                continue;
            }
            let (ink, back) = kind.colors();
            let g = ui.painter().layout_no_wrap(tr(name).to_string(), semibold(12.5), ink);
            // Short of room: the icon alone.
            let full = g.size().x + 34.0;
            let w = if full + 6.0 <= *room { full } else { 24.0 };
            *room -= w + 6.0;
            right -= w + 6.0;
            let r = egui::Rect::from_min_size(egui::pos2(right, row.center().y - 12.0), egui::vec2(w, 24.0));
            let resp = ui.interact(r, egui::Id::unique(("row-online", id, name)), egui::Sense::click());
            ui.painter().rect_filled(r, 5.0, back);
            if resp.hovered() {
                ui.painter().rect_stroke(r, 5.0, egui::Stroke::new(1.5, ink), egui::StrokeKind::Inside);
            }
            kind.icon(ui.painter(), egui::pos2(r.left() + 12.0, r.center().y), 13.0, ink);
            if w > 24.0 {
                ui.painter().galley(egui::pos2(r.left() + 24.0, r.center().y - g.size().y / 2.0), g, ink);
            }
            if resp.on_hover_text(format!("{}. {}", kind.tag(), kind.who())).clicked() {
                hit = Some(kind);
            }
        }
        (right, hit)
    }
}

/// One of the three places, as a button with a line under its name.
fn place_button(ui: &mut egui::Ui, w: f32, kind: Kind, label: &str, on: bool) -> egui::Response {
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 50.0), if on { egui::Sense::click() } else { egui::Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, label));
    let (ink, back) = kind.colors();
    let fade = if on { 1.0 } else { 0.5 };
    ui.painter().rect_filled(r, 9.0, back.gamma_multiply(fade));
    if on && (resp.hovered() || resp.has_focus()) {
        ui.painter().rect_stroke(r, 9.0, egui::Stroke::new(1.5, ink), egui::StrokeKind::Inside);
    }
    let wide = w >= 136.0;
    if wide {
        kind.icon(ui.painter(), egui::pos2(r.left() + 20.0, r.center().y), 18.0, ink.gamma_multiply(fade));
    }
    let left = r.left() + if wide { 38.0 } else { 8.0 };
    let line = |top: f32| egui::Rect::from_min_max(egui::pos2(left, r.top() + top), egui::pos2(r.right() - 2.0, r.top() + top + 18.0));
    paint_text(ui.painter(), line(7.0), label, semibold(14.0), ink.gamma_multiply(fade));
    paint_text(ui.painter(), line(25.0), kind.tag(), egui::FontId::proportional(if wide { 12.0 } else { 11.0 }), c.ink.gamma_multiply(fade));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticked_sounds_and_wheel_pages_become_a_file() {
        let dir = std::env::temp_dir().join(format!("echo-ring-share-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = SettingsApp::new(&eframe::CreationContext::_new_kittest(egui::Context::default()));
        app.cfg = Config::default();
        app.cfg.sounds = ["a", "b", "c"]
            .map(|id| {
                let path = dir.join(format!("{id}.mp3"));
                std::fs::write(&path, id.repeat(50)).unwrap();
                SoundEntry { id: id.into(), path: path.display().to_string(), ..Default::default() }
            })
            .to_vec();
        app.cfg.wheel.pages = vec![WheelPage { name: "One".into(), slots: vec!["b".into()], hotkey: None }, WheelPage { name: "Two".into(), slots: vec!["c".into()], hotkey: None }];
        let out = dir.join("out.echoring");
        let save = |app: &mut SettingsApp| {
            app.do_export(out.clone());
            assert!(matches!(&app.share, Some(Share::Done(_, true, Some(_)))));
            let b = echo_ring::board::read(&out).unwrap();
            (b.manifest.sounds.len(), b.manifest.pages.len(), b.manifest.name)
        };
        app.ticks.ids = ["c", "a", "gone"].map(String::from).into();
        assert_eq!(app.ticked(), ["a", "c"]);
        app.share_ticked(Kind::File);
        assert_eq!(save(&mut app).0, 2);
        // Done: nothing stays ticked.
        assert!(app.ticks.ids.is_empty());
        app.share_page(1);
        if let Some(Share::Link(Step::New { kind, .. })) = &mut app.share {
            *kind = Kind::File;
        }
        assert_eq!(save(&mut app), (1, 1, "Two".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ticking_one_a_range_and_all() {
        let list: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let mut t = Ticks::default();
        assert_eq!(t.of(&list), Some(false));
        t.click("b", &list, false);
        assert_eq!(t.of(&list), None);
        t.click("d", &list, true);
        assert!(!t.ids.contains("a") && t.ids.len() == 3);
        // Only what is in the list: a sound ticked elsewhere stays.
        t.ids.insert("other".into());
        t.all(&list);
        assert_eq!(t.of(&list), Some(true));
        t.all(&list);
        assert_eq!(t.of(&list), Some(false));
        assert!(t.ids.contains("other"));
    }
}
